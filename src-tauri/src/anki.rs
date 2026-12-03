use rusqlite::{Connection, OpenFlags};
use ruzstd::StreamingDecoder;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Cursor, Read, Write};
use std::path::Path;
use tempfile::NamedTempFile;
use zip::ZipArchive;

const ZSTD_MAGIC: [u8; 4] = [0x28, 0xB5, 0x2F, 0xFD];
const MAX_DB_BYTES: u64 = 512 * 1024 * 1024;
const MAX_MEDIA_MANIFEST_BYTES: usize = 32 * 1024 * 1024;
const MAX_AUDIO_BYTES: usize = 2 * 1024 * 1024;
const MAX_CARDS: usize = 50_000;
const ANKI_STUB_MARKER: &str = "Please update to the latest Anki version";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldMapping {
    pub front: usize,
    pub phonetic: Option<usize>,
    pub back: usize,
    pub example: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VocabImportPreview {
    pub source_path: String,
    pub format: String,
    pub suggested_deck_name: String,
    pub total_notes: usize,
    pub field_names: Vec<String>,
    pub suggested_mapping: FieldMapping,
    pub sample_rows: Vec<Vec<String>>,
    pub audio_count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportedCard {
    pub id: String,
    pub front: String,
    pub phonetic: Option<String>,
    pub back: String,
    pub example: Option<String>,
    pub audio: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
}

struct ParsedNote {
    note_id: String,
    raw_fields: Vec<String>,
    tags: Vec<String>,
}

struct ParsedSource {
    format: &'static str,
    suggested_deck_name: String,
    field_names: Vec<String>,
    notes: Vec<ParsedNote>,
    audio_refs_in_notes: usize,
}

pub fn inspect_file(path: &Path) -> Result<VocabImportPreview, String> {
    let parsed = parse_source_file(path, None)?;
    if parsed.notes.is_empty() {
        return Err("文件中没有可导入的卡片内容。".into());
    }
    let sample_rows: Vec<Vec<String>> = parsed
        .notes
        .iter()
        .take(5)
        .map(|note| {
            let mut row = Vec::with_capacity(parsed.field_names.len());
            for idx in 0..parsed.field_names.len() {
                let raw = note.raw_fields.get(idx).map(String::as_str).unwrap_or("");
                row.push(clean_field(raw, false));
            }
            row
        })
        .collect();
    let suggested_mapping = guess_mapping(&parsed.field_names, &sample_rows);

    Ok(VocabImportPreview {
        source_path: path.display().to_string(),
        format: parsed.format.into(),
        suggested_deck_name: parsed.suggested_deck_name,
        total_notes: parsed.notes.len(),
        field_names: parsed.field_names,
        suggested_mapping,
        sample_rows,
        audio_count: parsed.audio_refs_in_notes,
    })
}

pub fn extract_cards(
    path: &Path,
    mapping: &FieldMapping,
    media_out_dir: Option<&Path>,
) -> Result<Vec<ImportedCard>, String> {
    let mut media_map: Option<HashMap<String, String>> = None;
    let parsed = parse_source_file(path, Some(&mut media_map))?;
    if parsed.notes.is_empty() {
        return Err("文件中没有可导入的卡片内容。".into());
    }
    if mapping.front >= parsed.field_names.len() || mapping.back >= parsed.field_names.len() {
        return Err("字段映射超出可用列数。".into());
    }

    let mut archive_opt = if parsed.format == "apkg" && media_out_dir.is_some() {
        let file = File::open(path).map_err(|e| format!("无法打开牌组文件：{e}"))?;
        ZipArchive::new(file).ok()
    } else {
        None
    };

    let mut extracted_audio_cache: HashMap<String, String> = HashMap::new();
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut cards = Vec::new();

    for (idx, note) in parsed.notes.iter().enumerate() {
        let raw_front = note
            .raw_fields
            .get(mapping.front)
            .map(String::as_str)
            .unwrap_or("");
        let raw_back = note
            .raw_fields
            .get(mapping.back)
            .map(String::as_str)
            .unwrap_or("");
        let is_cloze = raw_front.contains("{{c") && mapping.front == mapping.back;
        let front = clean_field(raw_front, is_cloze);
        let back = clean_field(raw_back, false);
        if front.is_empty() && back.is_empty() {
            continue;
        }
        let front = if front.is_empty() {
            back.clone()
        } else {
            front
        };
        let back = if back.is_empty() {
            front.clone()
        } else {
            back
        };

        let phonetic = mapping
            .phonetic
            .and_then(|i| note.raw_fields.get(i))
            .map(|s| clean_field(s, false))
            .filter(|s| !s.is_empty());

        let example = mapping
            .example
            .and_then(|i| note.raw_fields.get(i))
            .map(|s| clean_field(s, false))
            .filter(|s| !s.is_empty());

        // Prefer audio from front/phonetic fields, then any other field on the note.
        let mut sound_name = extract_sounds(raw_front).into_iter().next();
        if sound_name.is_none() {
            if let Some(p_idx) = mapping.phonetic {
                if let Some(raw_p) = note.raw_fields.get(p_idx) {
                    sound_name = extract_sounds(raw_p).into_iter().next();
                }
            }
        }
        if sound_name.is_none() {
            for raw_f in &note.raw_fields {
                if let Some(found) = extract_sounds(raw_f).into_iter().next() {
                    sound_name = Some(found);
                    break;
                }
            }
        }

        let audio = match (sound_name, archive_opt.as_mut(), media_map.as_ref(), media_out_dir) {
            (Some(name), Some(archive), Some(manifest), Some(out_dir)) => {
                extract_media_file(&name, archive, manifest, out_dir, &mut extracted_audio_cache)
            }
            _ => None,
        };

        let mut card_id = sanitize_card_id(&note.note_id, idx);
        if !seen_ids.insert(card_id.clone()) {
            card_id = format!("{card_id}-{idx}");
            seen_ids.insert(card_id.clone());
        }

        cards.push(ImportedCard {
            id: card_id,
            front,
            phonetic,
            back,
            example,
            audio,
            tags: note.tags.clone(),
        });
        if cards.len() >= MAX_CARDS {
            break;
        }
    }

    if cards.is_empty() {
        return Err("按当前字段映射未提取到有效卡片，请调整正面/背面列。".into());
    }
    Ok(cards)
}

fn parse_source_file(
    path: &Path,
    mut media_map_out: Option<&mut Option<HashMap<String, String>>>,
) -> Result<ParsedSource, String> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    if ext == "apkg" {
        parse_apkg(path, media_map_out)
    } else if matches!(ext.as_str(), "tsv" | "txt" | "csv") {
        if let Some(slot) = media_map_out.as_mut() {
            **slot = None;
        }
        parse_delimited(path, &ext)
    } else {
        // Fallback: sniff ZIP magic for renamed .apkg, otherwise treat as delimited text.
        let mut head = [0u8; 4];
        if let Ok(mut f) = File::open(path) {
            if f.read_exact(&mut head).is_ok() && head == [0x50, 0x4B, 0x03, 0x04] {
                return parse_apkg(path, media_map_out);
            }
        }
        parse_delimited(path, "txt")
    }
}

fn parse_apkg(
    path: &Path,
    media_map_out: Option<&mut Option<HashMap<String, String>>>,
) -> Result<ParsedSource, String> {
    let file = File::open(path).map_err(|e| format!("无法打开 .apkg 文件：{e}"))?;
    let mut archive = ZipArchive::new(file).map_err(|e| format!("无效的 .apkg 压缩包：{e}"))?;

    // Priority: collection.anki21b (modern zstd SQLite) > collection.anki21 > collection.anki2
    let db_name = ["collection.anki21b", "collection.anki21", "collection.anki2"]
        .into_iter()
        .find(|name| archive.index_for_name(name).is_some())
        .ok_or("压缩包中缺少 Anki 数据库（collection.anki21b / anki21 / anki2）。")?;
    let db_temp = {
        let entry = archive
            .by_name(db_name)
            .map_err(|e| format!("读取 Anki 数据库失败：{e}"))?;
        if db_name == "collection.anki21b" {
            decompress_zstd_to_temp(entry, MAX_DB_BYTES)?
        } else {
            copy_to_temp(entry, MAX_DB_BYTES)?
        }
    };

    let manifest = parse_media_manifest(&mut archive);
    let conn = Connection::open_with_flags(
        db_temp.path(),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("无法读取 Anki SQLite 数据库：{e}"))?;

    let tables = list_tables(&conn)?;
    let (models, mut deck_name) = if tables.contains("notetypes") && tables.contains("fields") {
        read_schema18_metadata(&conn)?
    } else if tables.contains("col") {
        read_schema11_metadata(&conn)?
    } else {
        return Err("无法识别该 Anki 数据库表结构。".into());
    };

    if deck_name.is_empty() {
        deck_name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Anki 词库")
            .to_owned();
    }

    let mut stmt = conn
        .prepare("SELECT id, mid, flds, tags FROM notes ORDER BY id")
        .map_err(|e| format!("读取 Anki 笔记失败：{e}"))?;
    let rows = stmt
        .query_map([], |row| {
            let id: i64 = row.get(0)?;
            let mid: i64 = row.get(1)?;
            let flds: String = row.get(2)?;
            let tags: String = row.get(3)?;
            Ok((id, mid, flds, tags))
        })
        .map_err(|e| format!("遍历 Anki 笔记失败：{e}"))?;

    let mut mid_counts: HashMap<i64, usize> = HashMap::new();
    let mut raw_notes: Vec<(i64, ParsedNote)> = Vec::new();
    let mut audio_refs_in_notes = 0usize;

    for row in rows {
        let Ok((id, mid, flds, tags_raw)) = row else {
            continue;
        };
        if flds.contains(ANKI_STUB_MARKER) {
            continue;
        }
        let raw_fields: Vec<String> = flds.split('\x1f').map(ToOwned::to_owned).collect();
        if raw_fields.iter().all(|f| clean_field(f, false).is_empty()) {
            continue;
        }
        let has_sound = raw_fields.iter().any(|f| !extract_sounds(f).is_empty());
        if has_sound {
            audio_refs_in_notes += 1;
        }
        let tags: Vec<String> = tags_raw
            .split_whitespace()
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .collect();
        *mid_counts.entry(mid).or_insert(0) += 1;
        raw_notes.push((
            mid,
            ParsedNote {
                note_id: id.to_string(),
                raw_fields,
                tags,
            },
        ));
        if raw_notes.len() >= MAX_CARDS {
            break;
        }
    }

    let primary_mid = mid_counts
        .into_iter()
        .max_by_key(|(_, count)| *count)
        .map(|(mid, _)| mid);

    let max_cols = raw_notes
        .iter()
        .map(|(_, n)| n.raw_fields.len())
        .max()
        .unwrap_or(0);

    let mut field_names = primary_mid
        .and_then(|mid| models.get(&mid).cloned())
        .unwrap_or_default();
    if field_names.len() < max_cols {
        for idx in field_names.len()..max_cols {
            field_names.push(format!("字段 {}", idx + 1));
        }
    }

    if let Some(slot) = media_map_out {
        *slot = if manifest.is_empty() {
            None
        } else {
            Some(manifest)
        };
    }

    Ok(ParsedSource {
        format: "apkg",
        suggested_deck_name: deck_name,
        field_names,
        notes: raw_notes.into_iter().map(|(_, n)| n).collect(),
        audio_refs_in_notes,
    })
}

fn list_tables(conn: &Connection) -> Result<HashSet<String>, String> {
    let mut stmt = conn
        .prepare("SELECT name FROM sqlite_master WHERE type='table'")
        .map_err(|e| format!("检查 Anki 表结构失败：{e}"))?;
    let rows = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .map_err(|e| format!("读取 Anki 表清单失败：{e}"))?;
    Ok(rows.flatten().collect())
}

fn read_schema18_metadata(conn: &Connection) -> Result<(HashMap<i64, Vec<String>>, String), String> {
    let mut models: HashMap<i64, Vec<String>> = HashMap::new();
    let mut stmt = conn
        .prepare("SELECT ntid, name FROM fields ORDER BY ntid, ord")
        .map_err(|e| format!("读取字段定义失败：{e}"))?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))
        .map_err(|e| format!("遍历字段定义失败：{e}"))?;
    for row in rows.flatten() {
        models.entry(row.0).or_default().push(row.1);
    }

    let mut deck_name = String::new();
    if let Ok(mut dstmt) = conn.prepare("SELECT name FROM decks ORDER BY id") {
        if let Ok(drows) = dstmt.query_map([], |r| r.get::<_, String>(0)) {
            let names: Vec<String> = drows
                .flatten()
                .map(|n| n.replace('\x1f', " / ").trim().to_owned())
                .filter(|n| !n.is_empty())
                .collect();
            deck_name = pick_best_deck_name(&names);
        }
    }
    Ok((models, deck_name))
}

fn read_schema11_metadata(conn: &Connection) -> Result<(HashMap<i64, Vec<String>>, String), String> {
    let (models_raw, decks_raw): (String, String) = conn
        .query_row("SELECT models, decks FROM col LIMIT 1", [], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .map_err(|e| format!("读取 Anki col 元数据失败：{e}"))?;

    let mut models: HashMap<i64, Vec<String>> = HashMap::new();
    if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&models_raw) {
        for (mid_str, model) in map {
            let Ok(mid) = mid_str.parse::<i64>() else {
                continue;
            };
            let mut flds: Vec<(i64, String)> = model["flds"]
                .as_array()
                .map(|arr| {
                    arr.iter()
                        .enumerate()
                        .map(|(i, f)| {
                            let ord = f["ord"].as_i64().unwrap_or(i as i64);
                            let name = f["name"]
                                .as_str()
                                .map(ToOwned::to_owned)
                                .unwrap_or_else(|| format!("字段 {}", i + 1));
                            (ord, name)
                        })
                        .collect()
                })
                .unwrap_or_default();
            flds.sort_by_key(|(ord, _)| *ord);
            models.insert(mid, flds.into_iter().map(|(_, n)| n).collect());
        }
    }

    let mut deck_names = Vec::new();
    if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&decks_raw) {
        for (_, deck) in map {
            if let Some(name) = deck["name"].as_str() {
                let clean = name.replace("::", " / ").trim().to_owned();
                if !clean.is_empty() {
                    deck_names.push(clean);
                }
            }
        }
    }
    Ok((models, pick_best_deck_name(&deck_names)))
}

fn pick_best_deck_name(names: &[String]) -> String {
    names
        .iter()
        .find(|n| !matches!(n.as_str(), "Default" | "default" | "默认"))
        .cloned()
        .unwrap_or_default()
}

fn parse_media_manifest(archive: &mut ZipArchive<File>) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let Ok(mut entry) = archive.by_name("media") else {
        return out;
    };
    let mut raw = Vec::new();
    if entry
        .by_ref()
        .take(MAX_MEDIA_MANIFEST_BYTES as u64)
        .read_to_end(&mut raw)
        .is_err()
        || raw.is_empty()
    {
        return out;
    }

    let bytes = if raw.starts_with(&ZSTD_MAGIC) {
        match decompress_zstd_to_vec(&raw, MAX_MEDIA_MANIFEST_BYTES) {
            Ok(decoded) => decoded,
            Err(_) => return out,
        }
    } else {
        raw
    };

    let trimmed = bytes
        .iter()
        .copied()
        .skip_while(|b| b.is_ascii_whitespace())
        .collect::<Vec<u8>>();
    if trimmed.first() == Some(&b'{') {
        if let Ok(map) = serde_json::from_slice::<HashMap<String, String>>(&trimmed) {
            for (zip_key, filename) in map {
                out.insert(filename.clone(), zip_key.clone());
                out.insert(filename.to_ascii_lowercase(), zip_key);
            }
        }
        return out;
    }

    // Anki 2.1.50+ protobuf MediaEntries { repeated MediaEntry entries = 1; }
    for (idx, filename) in decode_anki_media_protobuf(&bytes).into_iter().enumerate() {
        let zip_key = idx.to_string();
        out.insert(filename.clone(), zip_key.clone());
        out.insert(filename.to_ascii_lowercase(), zip_key);
    }
    out
}

fn decode_anki_media_protobuf(buf: &[u8]) -> Vec<String> {
    let mut names = Vec::new();
    let mut pos = 0usize;
    while pos < buf.len() {
        let Some(tag) = read_varint(buf, &mut pos) else {
            break;
        };
        let field = tag >> 3;
        let wire = tag & 7;
        match wire {
            0 => {
                if read_varint(buf, &mut pos).is_none() {
                    break;
                }
            }
            1 => {
                pos = pos.saturating_add(8);
            }
            2 => {
                let Some(len) = read_varint(buf, &mut pos).and_then(|v| usize::try_from(v).ok())
                else {
                    break;
                };
                if pos.saturating_add(len) > buf.len() {
                    break;
                }
                let slice = &buf[pos..pos + len];
                pos += len;
                if field == 1 {
                    if let Some(name) = decode_media_entry_name(slice) {
                        names.push(name);
                    }
                }
            }
            5 => {
                pos = pos.saturating_add(4);
            }
            _ => break,
        }
    }
    names
}

fn decode_media_entry_name(buf: &[u8]) -> Option<String> {
    let mut pos = 0usize;
    while pos < buf.len() {
        let tag = read_varint(buf, &mut pos)?;
        let field = tag >> 3;
        let wire = tag & 7;
        match wire {
            0 => {
                read_varint(buf, &mut pos)?;
            }
            1 => {
                pos = pos.checked_add(8)?;
            }
            2 => {
                let len = usize::try_from(read_varint(buf, &mut pos)?).ok()?;
                let end = pos.checked_add(len)?;
                if end > buf.len() {
                    return None;
                }
                let slice = &buf[pos..end];
                pos = end;
                if field == 1 {
                    return String::from_utf8(slice.to_vec()).ok();
                }
            }
            5 => {
                pos = pos.checked_add(4)?;
            }
            _ => return None,
        }
    }
    None
}

fn read_varint(buf: &[u8], pos: &mut usize) -> Option<u64> {
    let mut result = 0u64;
    let mut shift = 0u32;
    while *pos < buf.len() && shift < 64 {
        let byte = buf[*pos];
        *pos += 1;
        result |= u64::from(byte & 0x7F) << shift;
        if byte & 0x80 == 0 {
            return Some(result);
        }
        shift += 7;
    }
    None
}

fn extract_media_file(
    original_name: &str,
    archive: &mut ZipArchive<File>,
    manifest: &HashMap<String, String>,
    out_dir: &Path,
    cache: &mut HashMap<String, String>,
) -> Option<String> {
    if let Some(cached) = cache.get(original_name) {
        return Some(cached.clone());
    }
    let ext = Path::new(original_name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())?;
    if !matches!(ext.as_str(), "mp3" | "ogg" | "wav" | "m4a" | "webm" | "aac") {
        return None;
    }
    let zip_key = manifest
        .get(original_name)
        .or_else(|| manifest.get(&original_name.to_ascii_lowercase()))?;

    let mut entry = archive.by_name(zip_key).ok()?;
    let mut raw = Vec::new();
    entry
        .by_ref()
        .take(MAX_AUDIO_BYTES as u64 + 1)
        .read_to_end(&mut raw)
        .ok()?;
    if raw.is_empty() || raw.len() > MAX_AUDIO_BYTES {
        return None;
    }
    let bytes = if raw.starts_with(&ZSTD_MAGIC) {
        decompress_zstd_to_vec(&raw, MAX_AUDIO_BYTES).ok()?
    } else {
        raw
    };
    if bytes.is_empty() || bytes.len() > MAX_AUDIO_BYTES {
        return None;
    }

    fs::create_dir_all(out_dir).ok()?;
    let stem = Path::new(original_name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("audio");
    let clean_stem: String = stem
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(40)
        .collect();
    let safe_name = format!(
        "{}_{}.{}",
        zip_key.replace(|c: char| !c.is_ascii_alphanumeric(), ""),
        if clean_stem.is_empty() {
            "clip"
        } else {
            &clean_stem
        },
        ext
    );
    let dest = out_dir.join(&safe_name);
    if !dest.exists() {
        fs::write(&dest, &bytes).ok()?;
    }
    cache.insert(original_name.to_owned(), safe_name.clone());
    Some(safe_name)
}

fn parse_delimited(path: &Path, ext: &str) -> Result<ParsedSource, String> {
    let bytes = fs::read(path).map_err(|e| format!("无法读取词库文件：{e}"))?;
    let raw = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    let text = String::from_utf8_lossy(raw);

    let mut explicit_sep: Option<char> = None;
    let mut data_lines: Vec<&str> = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("#separator:") {
            let val = rest.trim().to_ascii_lowercase();
            explicit_sep = match val.as_str() {
                "tab" => Some('\t'),
                "comma" => Some(','),
                "semicolon" => Some(';'),
                _ => explicit_sep,
            };
            continue;
        }
        if trimmed.starts_with('#') {
            continue;
        }
        data_lines.push(line);
    }
    if data_lines.is_empty() {
        return Err("词库文件中没有有效数据行。".into());
    }

    let delimiter = explicit_sep.unwrap_or_else(|| {
        if ext == "csv" {
            ','
        } else if ext == "tsv" || data_lines[0].contains('\t') {
            '\t'
        } else if data_lines[0].contains(',') {
            ','
        } else {
            '\t'
        }
    });

    let mut rows: Vec<Vec<String>> = data_lines
        .iter()
        .take(MAX_CARDS + 1)
        .map(|line| parse_delimited_line(line, delimiter))
        .filter(|cols| cols.iter().any(|c| !c.trim().is_empty()))
        .collect();
    if rows.is_empty() {
        return Err("词库文件中没有可解析的字段列。".into());
    }

    let has_header = rows.len() > 1 && looks_like_header(&rows[0]);
    let mut field_names = if has_header {
        rows.remove(0)
            .into_iter()
            .enumerate()
            .map(|(i, s)| {
                let t = s.trim();
                if t.is_empty() {
                    format!("字段 {}", i + 1)
                } else {
                    t.to_owned()
                }
            })
            .collect()
    } else {
        Vec::new()
    };

    let max_cols = rows.iter().map(Vec::len).max().unwrap_or(0).max(field_names.len());
    if field_names.len() < max_cols {
        for i in field_names.len()..max_cols {
            field_names.push(format!("字段 {}", i + 1));
        }
    }

    let mut audio_refs_in_notes = 0usize;
    let notes = rows
        .into_iter()
        .enumerate()
        .map(|(i, raw_fields)| {
            if raw_fields.iter().any(|f| !extract_sounds(f).is_empty()) {
                audio_refs_in_notes += 1;
            }
            ParsedNote {
                note_id: format!("row-{}", i + 1),
                raw_fields,
                tags: Vec::new(),
            }
        })
        .collect();

    let deck_name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("导入词库")
        .to_owned();

    Ok(ParsedSource {
        format: if delimiter == ',' { "csv" } else { "tsv" },
        suggested_deck_name: deck_name,
        field_names,
        notes,
        audio_refs_in_notes,
    })
}

fn parse_delimited_line(line: &str, delimiter: char) -> Vec<String> {
    if delimiter != ',' {
        return line.split(delimiter).map(ToOwned::to_owned).collect();
    }
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = line.chars().peekable();
    let mut in_quotes = false;
    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cur.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                cur.push(c);
            }
        } else if c == '"' && cur.is_empty() {
            in_quotes = true;
        } else if c == delimiter {
            out.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    out.push(cur);
    out
}

fn looks_like_header(row: &[String]) -> bool {
    let hits = row
        .iter()
        .filter(|cell| {
            let low = cell.trim().to_ascii_lowercase();
            matches!(
                low.as_str(),
                "word"
                    | "front"
                    | "term"
                    | "expression"
                    | "vocab"
                    | "spelling"
                    | "english"
                    | "back"
                    | "meaning"
                    | "definition"
                    | "translation"
                    | "chinese"
                    | "phonetic"
                    | "ipa"
                    | "pronunciation"
                    | "example"
                    | "sentence"
                    | "单词"
                    | "正面"
                    | "词条"
                    | "音标"
                    | "释义"
                    | "中文"
                    | "翻译"
                    | "背面"
                    | "例句"
            )
        })
        .count();
    hits >= 2 || (row.len() == 2 && hits >= 1)
}

fn guess_mapping(field_names: &[String], sample_rows: &[Vec<String>]) -> FieldMapping {
    let count = field_names.len();
    if count <= 1 {
        return FieldMapping {
            front: 0,
            phonetic: None,
            back: 0,
            example: None,
        };
    }

    let find_by_keywords = |keywords: &[&str], exclude: &[usize]| -> Option<usize> {
        field_names.iter().enumerate().find_map(|(i, name)| {
            if exclude.contains(&i) {
                return None;
            }
            let low = name.to_ascii_lowercase();
            keywords.iter().any(|kw| low.contains(kw)).then_some(i)
        })
    };

    let front = find_by_keywords(
        &[
            "word",
            "front",
            "term",
            "expression",
            "vocab",
            "spelling",
            "english",
            "headword",
            "单词",
            "正面",
            "词条",
            "词汇",
            "英文",
        ],
        &[],
    )
    .unwrap_or(0);

    let mut phonetic = find_by_keywords(
        &[
            "phonetic",
            "ipa",
            "pronun",
            "us_phonetic",
            "uk_phonetic",
            "音标",
            "读音",
            "发音",
        ],
        &[front],
    );
    if phonetic.is_none() && count >= 3 {
        // Content-based heuristic: look for a column whose samples look like /.../ or [...]
        phonetic = (0..count).find(|&i| {
            if i == front {
                return false;
            }
            let non_empty: Vec<&str> = sample_rows
                .iter()
                .filter_map(|r| r.get(i).map(String::as_str))
                .filter(|s| !s.is_empty())
                .collect();
            !non_empty.is_empty()
                && non_empty.iter().all(|s| {
                    s.chars().count() <= 40
                        && ((s.starts_with('/') && s.ends_with('/'))
                            || (s.starts_with('[') && s.ends_with(']')))
                })
        });
    }

    let mut exclude_back = vec![front];
    if let Some(p) = phonetic {
        exclude_back.push(p);
    }

    let back = find_by_keywords(
        &[
            "back",
            "meaning",
            "def",
            "trans",
            "chinese",
            "cn",
            "gloss",
            "释义",
            "中文",
            "翻译",
            "解释",
            "背面",
            "意思",
        ],
        &exclude_back,
    )
    .or_else(|| (0..count).find(|i| !exclude_back.contains(i)))
    .unwrap_or(if front == 0 { 1 } else { 0 });

    let mut exclude_example = vec![front, back];
    if let Some(p) = phonetic {
        exclude_example.push(p);
    }
    let example = find_by_keywords(
        &["example", "sentence", "context", "sample", "例句", "语境", "造句"],
        &exclude_example,
    );

    FieldMapping {
        front,
        phonetic,
        back,
        example,
    }
}

pub fn extract_sounds(raw: &str) -> Vec<String> {
    let mut sounds = Vec::new();
    let mut rest = raw;
    while let Some(start) = rest.find("[sound:") {
        let after = &rest[start + 7..];
        let Some(end) = after.find(']') else {
            break;
        };
        let name = after[..end].trim();
        if !name.is_empty() {
            sounds.push(name.to_owned());
        }
        rest = &after[end + 1..];
    }
    sounds
}

pub fn clean_field(raw: &str, cloze_mask: bool) -> String {
    let without_sound = strip_sound_tags(raw);
    let without_blocks = strip_tag_block(&strip_tag_block(&without_sound, "style"), "script");
    let with_breaks = replace_block_tags(&without_blocks);
    let without_html = strip_html_tags(&with_breaks);
    let decoded = decode_html_entities(&without_html);
    let resolved = resolve_cloze(&decoded, cloze_mask);
    collapse_whitespace(&resolved)
}

fn strip_sound_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find("[sound:") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 7..];
        if let Some(end) = after.find(']') {
            rest = &after[end + 1..];
        } else {
            rest = "";
            break;
        }
    }
    out.push_str(rest);
    out
}

fn strip_tag_block(input: &str, tag: &str) -> String {
    let open_pat = format!("<{tag}");
    let close_pat = format!("</{tag}>");
    let mut out = String::with_capacity(input.len());
    let lower = input.to_ascii_lowercase();
    let mut cursor = 0usize;
    while cursor < input.len() {
        let Some(rel_start) = lower[cursor..].find(&open_pat) else {
            out.push_str(&input[cursor..]);
            break;
        };
        let start = cursor + rel_start;
        out.push_str(&input[cursor..start]);
        if let Some(rel_end) = lower[start..].find(&close_pat) {
            cursor = start + rel_end + close_pat.len();
        } else {
            break;
        }
    }
    out
}

fn replace_block_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            if let Some(end_rel) = input[i..].find('>') {
                let tag = &input[i + 1..i + end_rel];
                let name = tag
                    .trim()
                    .trim_start_matches('/')
                    .split(|c: char| c.is_ascii_whitespace() || c == '/')
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if matches!(name.as_str(), "br" | "p" | "div" | "li" | "tr" | "h1" | "h2" | "h3") {
                    out.push('\n');
                    i += end_rel + 1;
                    continue;
                }
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn strip_html_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_tag = false;
    for ch in input.chars() {
        match ch {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

fn decode_html_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        if let Some(semi) = after.find(';').filter(|&idx| idx <= 12) {
            let entity = &after[..semi];
            let replacement = match entity {
                "nbsp" => Some(' '),
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" | "#39" => Some('\''),
                _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                    u32::from_str_radix(&entity[2..], 16)
                        .ok()
                        .and_then(char::from_u32)
                }
                _ if entity.starts_with('#') => entity[1..]
                    .parse::<u32>()
                    .ok()
                    .and_then(char::from_u32),
                _ => None,
            };
            if let Some(ch) = replacement {
                out.push(ch);
                rest = &after[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = after;
    }
    out.push_str(rest);
    out
}

fn resolve_cloze(input: &str, mask: bool) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find("{{c") {
        out.push_str(&rest[..start]);
        let after_prefix = &rest[start + 3..];
        let Some(colon_pos) = after_prefix.find("::") else {
            out.push_str("{{c");
            rest = after_prefix;
            continue;
        };
        if colon_pos == 0 || !after_prefix[..colon_pos].bytes().all(|b| b.is_ascii_digit()) {
            out.push_str("{{c");
            rest = after_prefix;
            continue;
        }
        let body_start = &after_prefix[colon_pos + 2..];
        let Some(end_pos) = body_start.find("}}") else {
            out.push_str("{{c");
            rest = after_prefix;
            continue;
        };
        let body = &body_start[..end_pos];
        let (answer, hint) = match body.split_once("::") {
            Some((a, h)) => (a, Some(h.trim())),
            None => (body, None),
        };
        if mask {
            match hint.filter(|h| !h.is_empty()) {
                Some(h) => {
                    out.push('[');
                    out.push_str(h);
                    out.push(']');
                }
                None => out.push_str("[…]"),
            }
        } else {
            out.push_str(answer);
        }
        rest = &body_start[end_pos + 2..];
    }
    out.push_str(rest);
    out
}

fn collapse_whitespace(input: &str) -> String {
    input
        .lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn sanitize_card_id(raw: &str, index: usize) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(48)
        .collect();
    if cleaned.is_empty() {
        format!("card-{}", index + 1)
    } else {
        format!("c-{cleaned}")
    }
}

fn decompress_zstd_to_vec(bytes: &[u8], max_bytes: usize) -> Result<Vec<u8>, String> {
    let mut cursor = Cursor::new(bytes);
    let mut decoder = StreamingDecoder::new(&mut cursor)
        .map_err(|e| format!("Zstd 解压初始化失败：{e}"))?;
    let mut out = Vec::new();
    decoder
        .by_ref()
        .take(max_bytes as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|e| format!("Zstd 解压失败：{e}"))?;
    if out.len() > max_bytes {
        return Err("解压数据超出大小限制。".into());
    }
    Ok(out)
}

fn decompress_zstd_to_temp(mut reader: impl Read, max_bytes: u64) -> Result<NamedTempFile, String> {
    let mut raw = Vec::new();
    reader
        .by_ref()
        .take(max_bytes + 1)
        .read_to_end(&mut raw)
        .map_err(|e| format!("读取压缩数据库失败：{e}"))?;
    let mut cursor = Cursor::new(&raw);
    let decoder = StreamingDecoder::new(&mut cursor)
        .map_err(|e| format!("Zstd 解压 Anki 数据库失败：{e}"))?;
    let mut temp = NamedTempFile::new().map_err(|e| format!("创建临时数据库失败：{e}"))?;
    let mut limited = decoder.take(max_bytes + 1);
    let copied = io::copy(&mut limited, temp.as_file_mut())
        .map_err(|e| format!("写出解压数据库失败：{e}"))?;
    if copied > max_bytes {
        return Err("Anki 数据库体积过大。".into());
    }
    temp.as_file_mut()
        .flush()
        .map_err(|e| format!("刷新临时数据库失败：{e}"))?;
    Ok(temp)
}

fn copy_to_temp(reader: impl Read, max_bytes: u64) -> Result<NamedTempFile, String> {
    let mut temp = NamedTempFile::new().map_err(|e| format!("创建临时数据库失败：{e}"))?;
    let mut limited = reader.take(max_bytes + 1);
    let copied = io::copy(&mut limited, temp.as_file_mut())
        .map_err(|e| format!("写出临时数据库失败：{e}"))?;
    if copied > max_bytes {
        return Err("Anki 数据库体积过大。".into());
    }
    temp.as_file_mut()
        .flush()
        .map_err(|e| format!("刷新临时数据库失败：{e}"))?;
    Ok(temp)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;
    use zip::write::SimpleFileOptions;
    use zip::ZipWriter;

    fn build_legacy_apkg(path: &Path) {
        let db_file = NamedTempFile::new().unwrap();
        {
            let conn = Connection::open(db_file.path()).unwrap();
            conn.execute_batch(
                "CREATE TABLE col (id INTEGER PRIMARY KEY, models TEXT, decks TEXT);
                 CREATE TABLE notes (id INTEGER PRIMARY KEY, mid INTEGER, flds TEXT, tags TEXT);",
            )
            .unwrap();
            let models = serde_json::json!({
                "1001": {
                    "name": "Vocab",
                    "flds": [
                        { "name": "Word", "ord": 0 },
                        { "name": "Phonetic", "ord": 1 },
                        { "name": "Meaning", "ord": 2 },
                        { "name": "Example", "ord": 3 }
                    ]
                }
            })
            .to_string();
            let decks = serde_json::json!({
                "1": { "name": "Default" },
                "2": { "name": "TOEFL::Core" }
            })
            .to_string();
            conn.execute(
                "INSERT INTO col (id, models, decks) VALUES (1, ?1, ?2)",
                (&models, &decks),
            )
            .unwrap();
            conn.execute(
                "INSERT INTO notes (id, mid, flds, tags) VALUES (10, 1001, ?1, 'high-freq core')",
                [
                    "<b>ephemeral</b>[sound:ephemeral.mp3]\x1f/ɪˈfem.ər.əl/\x1f<style>.x{color:red}</style>adj. 短暂的&amp;瞬息的\x1fFashion trends are {{c1::ephemeral}}.",
                ],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO notes (id, mid, flds, tags) VALUES (11, 1001, ?1, '')",
                ["ubiquitous\x1f/juːˈbɪk.wɪ.təs/\x1fadj. 无处不在的\x1fSmartphones are ubiquitous.<br>Everywhere."],
            )
            .unwrap();
        }
        let db_bytes = fs::read(db_file.path()).unwrap();
        let file = File::create(path).unwrap();
        let mut zip = ZipWriter::new(file);
        let opts = SimpleFileOptions::default();
        zip.start_file("collection.anki2", opts).unwrap();
        zip.write_all(&db_bytes).unwrap();
        zip.start_file("media", opts).unwrap();
        zip.write_all(br#"{"0":"ephemeral.mp3"}"#).unwrap();
        zip.start_file("0", opts).unwrap();
        zip.write_all(b"ID3fake-mp3-data").unwrap();
        zip.finish().unwrap();
    }

    #[test]
    fn cleans_html_entities_cloze_and_sound() {
        let raw = "<style>body{background:#fff}</style><div>Hello&nbsp;<b>{{c1::world::planet}}</b></div>[sound:hi.mp3]<script>alert(1)</script>";
        assert_eq!(extract_sounds(raw), vec!["hi.mp3"]);
        assert_eq!(clean_field(raw, false), "Hello world");
        assert_eq!(clean_field(raw, true), "Hello [planet]");
    }

    #[test]
    fn parses_legacy_apkg_preview_and_extracts_audio() {
        let dir = tempdir().unwrap();
        let apkg = dir.path().join("toefl.apkg");
        build_legacy_apkg(&apkg);

        let preview = inspect_file(&apkg).unwrap();
        assert_eq!(preview.format, "apkg");
        assert_eq!(preview.suggested_deck_name, "TOEFL / Core");
        assert_eq!(preview.total_notes, 2);
        assert_eq!(preview.audio_count, 1);
        assert_eq!(
            preview.suggested_mapping,
            FieldMapping {
                front: 0,
                phonetic: Some(1),
                back: 2,
                example: Some(3),
            }
        );

        let media_dir = dir.path().join("media");
        let cards = extract_cards(&apkg, &preview.suggested_mapping, Some(&media_dir)).unwrap();
        assert_eq!(cards.len(), 2);
        assert_eq!(cards[0].front, "ephemeral");
        assert_eq!(cards[0].phonetic.as_deref(), Some("/ɪˈfem.ər.əl/"));
        assert_eq!(cards[0].back, "adj. 短暂的&瞬息的");
        assert_eq!(cards[0].example.as_deref(), Some("Fashion trends are ephemeral."));
        assert!(cards[0].audio.is_some());
        let audio_path = media_dir.join(cards[0].audio.as_ref().unwrap());
        assert_eq!(fs::read(audio_path).unwrap(), b"ID3fake-mp3-data");
    }

    #[test]
    fn decodes_anki21b_protobuf_media_manifest() {
        // MediaEntries { entries: [ MediaEntry { name: "hello.mp3" }, MediaEntry { name: "world.ogg" } ] }
        let mut buf = Vec::new();
        for name in ["hello.mp3", "world.ogg"] {
            let mut entry = Vec::new();
            entry.push((1 << 3) | 2); // field 1, string
            entry.push(name.len() as u8);
            entry.extend_from_slice(name.as_bytes());
            buf.push((1 << 3) | 2); // field 1, embedded message
            buf.push(entry.len() as u8);
            buf.extend_from_slice(&entry);
        }
        assert_eq!(
            decode_anki_media_protobuf(&buf),
            vec!["hello.mp3".to_owned(), "world.ogg".to_owned()]
        );
    }

    #[test]
    fn parses_tsv_and_csv_vocab_files() {
        let dir = tempdir().unwrap();
        let tsv = dir.path().join("gre.tsv");
        fs::write(
            &tsv,
            "\u{feff}#separator:tab\nWord\tPhonetic\tMeaning\tExample\nresilient\t/rɪˈzɪl.jənt/\tadj. 有韧性的\tSystems should be resilient.\n",
        )
        .unwrap();
        let preview = inspect_file(&tsv).unwrap();
        assert_eq!(preview.format, "tsv");
        assert_eq!(preview.total_notes, 1);
        assert_eq!(preview.suggested_mapping.phonetic, Some(1));
        let cards = extract_cards(&tsv, &preview.suggested_mapping, None).unwrap();
        assert_eq!(cards[0].front, "resilient");
        assert_eq!(cards[0].back, "adj. 有韧性的");

        let csv = dir.path().join("basic.csv");
        fs::write(&csv, "\"hello, world\",\"你好，世界\"\n").unwrap();
        let p2 = inspect_file(&csv).unwrap();
        assert_eq!(p2.format, "csv");
        let c2 = extract_cards(&csv, &p2.suggested_mapping, None).unwrap();
        assert_eq!(c2[0].front, "hello, world");
        assert_eq!(c2[0].back, "你好，世界");
    }

    #[test]
    #[ignore]
    fn real_apkg_smoke_inspect_and_optional_import() {
        let apkg_path = std::env::var("FLOATNOTE_TEST_APKG")
            .expect("set FLOATNOTE_TEST_APKG to a local .apkg path");
        let path = Path::new(&apkg_path);
        let preview = inspect_file(path).unwrap();
        eprintln!(
            "FORMAT={} DECK={} TOTAL={} AUDIO_REFS={}",
            preview.format, preview.suggested_deck_name, preview.total_notes, preview.audio_count
        );
        eprintln!("FIELDS={:?}", preview.field_names);
        eprintln!("SUGGESTED={:?}", preview.suggested_mapping);
        for (i, row) in preview.sample_rows.iter().take(3).enumerate() {
            eprintln!("SAMPLE[{i}]={:?}", row);
        }

        let tmp = tempdir().unwrap();
        let media_dir = tmp.path().join("media");
        let cards = extract_cards(path, &preview.suggested_mapping, Some(&media_dir)).unwrap();
        assert!(!cards.is_empty());
        eprintln!("EXTRACTED_CARDS={} FIRST={:?}", cards.len(), cards[0]);

        if let Ok(data_dir) = std::env::var("FLOATNOTE_IMPORT_TARGET_DIR") {
            let target = Path::new(&data_dir);
            let deck_name = std::env::var("FLOATNOTE_IMPORT_DECK_NAME")
                .unwrap_or_else(|_| preview.suggested_deck_name.clone());
            let now = crate::vocab::now_unix_secs();
            let deck_id = crate::vocab::import_deck_file(
                target,
                path,
                &deck_name,
                &preview.suggested_mapping,
                now,
            )
            .unwrap();
            eprintln!("IMPORTED_DECK_ID={deck_id}");
        }
    }
}
