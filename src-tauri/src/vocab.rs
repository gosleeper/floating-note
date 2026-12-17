use crate::anki::{self, FieldMapping, ImportedCard};
use crate::storage::VocabWidgetConfig;
use chrono::{Local, TimeZone};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};
use tempfile::NamedTempFile;

const WIDGETS_DIR: &str = "widgets";
const VOCAB_DIR: &str = "vocab";
const SOON_DUE_WINDOW_SECS: i64 = 15 * 60;

fn default_deck_mode() -> String {
    "flashcard".into()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeckMeta {
    id: String,
    name: String,
    source_format: String,
    #[serde(default = "default_deck_mode")]
    mode: String,
    created_at: i64,
    total_cards: usize,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeckIndex {
    active_deck_id: Option<String>,
    decks: Vec<DeckMeta>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CardProgress {
    pub reps: u32,
    pub lapses: u32,
    pub ease: f64,
    pub interval_days: f64,
    pub due_at: i64,
    pub last_reviewed_at: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeckProgress {
    #[serde(default)]
    cards: HashMap<String, CardProgress>,
    #[serde(default)]
    day: String,
    #[serde(default)]
    new_introduced: u32,
    #[serde(default)]
    reviewed_count: u32,
    #[serde(default)]
    extra_new_quota: u32,
    #[serde(default)]
    skipped_ids: Vec<String>,
    #[serde(default)]
    browse_index: usize,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IntervalHints {
    pub again: String,
    pub hard: String,
    pub good: String,
    pub easy: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VocabCardView {
    pub id: String,
    pub deck_id: String,
    pub front: String,
    pub phonetic: Option<String>,
    pub back: String,
    pub example: Option<String>,
    pub has_audio: bool,
    pub is_new: bool,
    pub interval_hints: IntervalHints,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VocabDeckSummary {
    pub id: String,
    pub name: String,
    pub source_format: String,
    pub mode: String,
    pub total_cards: usize,
    pub due_count: usize,
    pub new_count: usize,
    pub mastered_count: usize,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VocabSnapshot {
    pub decks: Vec<VocabDeckSummary>,
    pub active_deck_id: Option<String>,
    pub active_deck_name: Option<String>,
    pub active_mode: String,
    pub current_index: usize,
    pub current_card: Option<VocabCardView>,
    pub due_count: usize,
    pub new_remaining: usize,
    pub reviewed_today: u32,
    pub total_cards: usize,
    pub next_due_in_sec: Option<i64>,
}

pub fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn day_key(epoch: i64) -> String {
    Local
        .timestamp_opt(epoch, 0)
        .single()
        .unwrap_or_else(Local::now)
        .format("%Y-%m-%d")
        .to_string()
}

fn vocab_root(data_dir: &Path) -> PathBuf {
    data_dir.join(WIDGETS_DIR).join(VOCAB_DIR)
}

fn index_path(data_dir: &Path) -> PathBuf {
    vocab_root(data_dir).join("index.json")
}

fn deck_path(data_dir: &Path, deck_id: &str) -> PathBuf {
    vocab_root(data_dir).join("decks").join(format!("{deck_id}.json"))
}

fn progress_path(data_dir: &Path, deck_id: &str) -> PathBuf {
    vocab_root(data_dir)
        .join("progress")
        .join(format!("{deck_id}.json"))
}

fn media_dir(data_dir: &Path, deck_id: &str) -> PathBuf {
    vocab_root(data_dir).join("media").join(deck_id)
}

fn is_valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn is_safe_filename(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.contains("..")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn atomic_write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    let dir = path.parent().ok_or("缺少保存目录")?;
    fs::create_dir_all(dir).map_err(|e| format!("创建目录失败（{}）：{e}", dir.display()))?;
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
    let mut tmp = NamedTempFile::new_in(dir)
        .map_err(|e| format!("创建临时文件失败（{}）：{e}", dir.display()))?;
    tmp.write_all(&bytes)
        .and_then(|()| tmp.as_file().sync_all())
        .map_err(|e| format!("写入临时文件失败（{}）：{e}", dir.display()))?;
    tmp.persist(path)
        .map_err(|e| format!("保存文件失败（{}）：{}", path.display(), e.error))?;
    Ok(())
}

fn read_index(data_dir: &Path) -> DeckIndex {
    let path = index_path(data_dir);
    let Ok(bytes) = fs::read(&path) else {
        return DeckIndex::default();
    };
    let raw = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    serde_json::from_slice(raw).unwrap_or_default()
}

type DeckCacheEntry = (u64, u128, Vec<ImportedCard>);

fn deck_cache() -> &'static Mutex<HashMap<PathBuf, DeckCacheEntry>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, DeckCacheEntry>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn read_deck_cards(data_dir: &Path, deck_id: &str) -> Vec<ImportedCard> {
    if !is_valid_id(deck_id) {
        return Vec::new();
    }
    let path = deck_path(data_dir, deck_id);
    let Ok(meta) = fs::metadata(&path) else {
        return Vec::new();
    };
    let len = meta.len();
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());

    if let Ok(cache) = deck_cache().lock() {
        if let Some((c_len, c_mtime, cards)) = cache.get(&path) {
            if *c_len == len && *c_mtime == mtime {
                return cards.clone();
            }
        }
    }

    let Ok(bytes) = fs::read(&path) else {
        return Vec::new();
    };
    let raw = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    let cards: Vec<ImportedCard> = serde_json::from_slice(raw).unwrap_or_default();
    if let Ok(mut cache) = deck_cache().lock() {
        cache.insert(path, (len, mtime, cards.clone()));
    }
    cards
}

fn read_progress(data_dir: &Path, deck_id: &str) -> DeckProgress {
    if !is_valid_id(deck_id) {
        return DeckProgress::default();
    }
    let Ok(bytes) = fs::read(progress_path(data_dir, deck_id)) else {
        return DeckProgress::default();
    };
    let raw = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
    serde_json::from_slice(raw).unwrap_or_default()
}

fn sync_progress_day(progress: &mut DeckProgress, now: i64) {
    let today = day_key(now);
    if progress.day != today {
        progress.day = today;
        progress.new_introduced = 0;
        progress.reviewed_count = 0;
        progress.extra_new_quota = 0;
        progress.skipped_ids.clear();
    }
}

fn generate_deck_id(name: &str, existing: &[DeckMeta], now: i64) -> String {
    let slug: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>()
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let base = if slug.is_empty() {
        "deck".to_owned()
    } else {
        slug.chars().take(28).collect()
    };
    let mut candidate = format!("{base}-{}", now % 100_000);
    let mut n = 1u32;
    while existing.iter().any(|d| d.id == candidate) {
        candidate = format!("{base}-{}-{n}", now % 100_000);
        n += 1;
    }
    candidate
}

pub fn schedule_next(prev: Option<&CardProgress>, rating: u8, now: i64) -> CardProgress {
    let base_reps = prev.map_or(0, |p| p.reps);
    let base_lapses = prev.map_or(0, |p| p.lapses);
    let base_ease = prev.map_or(2.5, |p| p.ease).clamp(1.3, 3.0);
    let base_interval = prev.map_or(0.0, |p| p.interval_days).max(0.0);

    match rating {
        // 1: Again (relearn in 1 min)
        1 => CardProgress {
            reps: 0,
            lapses: base_lapses.saturating_add(1),
            ease: (base_ease - 0.20).max(1.3),
            interval_days: 0.0,
            due_at: now + 60,
            last_reviewed_at: now,
        },
        // 2: Hard (10 min for new/learning, 1.2x interval for mature)
        2 => {
            if base_reps == 0 {
                CardProgress {
                    reps: 0,
                    lapses: base_lapses,
                    ease: (base_ease - 0.15).max(1.3),
                    interval_days: 0.0,
                    due_at: now + 600,
                    last_reviewed_at: now,
                }
            } else {
                let next_days = (base_interval * 1.2).max(1.0);
                CardProgress {
                    reps: base_reps.saturating_add(1),
                    lapses: base_lapses,
                    ease: (base_ease - 0.15).max(1.3),
                    interval_days: next_days,
                    due_at: now + (next_days * 86_400.0).round() as i64,
                    last_reviewed_at: now,
                }
            }
        }
        // 4: Easy (4 days for new, 1.3x * ease for mature)
        4 => {
            let next_ease = (base_ease + 0.15).min(3.0);
            let next_days = if base_reps == 0 {
                4.0
            } else {
                (base_interval.max(1.0) * next_ease * 1.3)
                    .round()
                    .max(base_interval + 1.0)
            };
            CardProgress {
                reps: base_reps.saturating_add(1),
                lapses: base_lapses,
                ease: next_ease,
                interval_days: next_days,
                due_at: now + (next_days * 86_400.0).round() as i64,
                last_reviewed_at: now,
            }
        }
        // 3 (default): Good (1d -> 6d -> interval * ease)
        _ => {
            let next_days = match base_reps {
                0 => 1.0,
                1 => 6.0,
                _ => (base_interval.max(1.0) * base_ease)
                    .round()
                    .max(base_interval + 1.0),
            };
            CardProgress {
                reps: base_reps.saturating_add(1),
                lapses: base_lapses,
                ease: base_ease,
                interval_days: next_days,
                due_at: now + (next_days * 86_400.0).round() as i64,
                last_reviewed_at: now,
            }
        }
    }
}

fn format_duration_hint(secs: i64) -> String {
    let secs = secs.max(60);
    if secs < 3_600 {
        format!("{}m", (secs + 30) / 60)
    } else if secs < 86_400 {
        format!("{}h", (secs + 1_800) / 3_600)
    } else if secs < 30 * 86_400 {
        format!("{}天", (secs + 43_200) / 86_400)
    } else if secs < 365 * 86_400 {
        format!("{}月", (secs + 15 * 86_400) / (30 * 86_400))
    } else {
        format!("{}年", (secs + 182 * 86_400) / (365 * 86_400))
    }
}

fn compute_hints(prev: Option<&CardProgress>, now: i64) -> IntervalHints {
    IntervalHints {
        again: format_duration_hint(schedule_next(prev, 1, now).due_at - now),
        hard: format_duration_hint(schedule_next(prev, 2, now).due_at - now),
        good: format_duration_hint(schedule_next(prev, 3, now).due_at - now),
        easy: format_duration_hint(schedule_next(prev, 4, now).due_at - now),
    }
}

fn summarize_deck(
    meta: &DeckMeta,
    cards: &[ImportedCard],
    progress: &DeckProgress,
    now: i64,
) -> VocabDeckSummary {
    let mut due_count = 0usize;
    let mut new_count = 0usize;
    let mut mastered_count = 0usize;
    for card in cards {
        match progress.cards.get(&card.id) {
            None => new_count += 1,
            Some(p) => {
                if p.due_at <= now {
                    due_count += 1;
                }
                if p.reps >= 2 && p.interval_days >= 6.0 {
                    mastered_count += 1;
                }
            }
        }
    }
    VocabDeckSummary {
        id: meta.id.clone(),
        name: meta.name.clone(),
        source_format: meta.source_format.clone(),
        mode: meta.mode.clone(),
        total_cards: cards.len(),
        due_count,
        new_count,
        mastered_count,
    }
}

pub fn load_snapshot(
    data_dir: &Path,
    cfg: &VocabWidgetConfig,
    now: i64,
) -> VocabSnapshot {
    let index = read_index(data_dir);
    if index.decks.is_empty() {
        return VocabSnapshot {
            decks: Vec::new(),
            active_deck_id: None,
            active_deck_name: None,
            active_mode: "flashcard".into(),
            current_index: 0,
            current_card: None,
            due_count: 0,
            new_remaining: 0,
            reviewed_today: 0,
            total_cards: 0,
            next_due_in_sec: None,
        };
    }

    let active_id = index
        .active_deck_id
        .as_ref()
        .filter(|id| index.decks.iter().any(|d| &d.id == *id))
        .cloned()
        .or_else(|| index.decks.first().map(|d| d.id.clone()));

    let mut summaries = Vec::with_capacity(index.decks.len());
    let mut active_cards: Vec<ImportedCard> = Vec::new();
    let mut active_progress = DeckProgress::default();
    let mut active_name: Option<String> = None;
    let mut active_mode = "flashcard".to_owned();

    for meta in &index.decks {
        let cards = read_deck_cards(data_dir, &meta.id);
        let mut prog = read_progress(data_dir, &meta.id);
        sync_progress_day(&mut prog, now);
        summaries.push(summarize_deck(meta, &cards, &prog, now));
        if active_id.as_deref() == Some(meta.id.as_str()) {
            active_name = Some(meta.name.clone());
            active_mode = meta.mode.clone();
            active_cards = cards;
            active_progress = prog;
        }
    }

    let Some(deck_id) = active_id else {
        return VocabSnapshot {
            decks: summaries,
            active_deck_id: None,
            active_deck_name: None,
            active_mode: "flashcard".into(),
            current_index: 0,
            current_card: None,
            due_count: 0,
            new_remaining: 0,
            reviewed_today: 0,
            total_cards: 0,
            next_due_in_sec: None,
        };
    };

    if active_mode == "browse" {
        let total = active_cards.len();
        let (current_index, current_card) = if total == 0 {
            (0, None)
        } else {
            let idx = active_progress.browse_index % total;
            let card = &active_cards[idx];
            (
                idx + 1,
                Some(VocabCardView {
                    id: card.id.clone(),
                    deck_id: deck_id.clone(),
                    front: card.front.clone(),
                    phonetic: card.phonetic.clone(),
                    back: card.back.clone(),
                    example: card.example.clone(),
                    has_audio: card.audio.is_some(),
                    is_new: false,
                    interval_hints: IntervalHints {
                        again: String::new(),
                        hard: String::new(),
                        good: String::new(),
                        easy: String::new(),
                    },
                }),
            )
        };
        return VocabSnapshot {
            decks: summaries,
            active_deck_id: Some(deck_id),
            active_deck_name: active_name,
            active_mode,
            current_index,
            current_card,
            due_count: 0,
            new_remaining: total,
            reviewed_today: active_progress.reviewed_count,
            total_cards: total,
            next_due_in_sec: None,
        };
    }

    let daily_quota = cfg.daily_new_limit.saturating_add(active_progress.extra_new_quota);
    let quota_left = daily_quota.saturating_sub(active_progress.new_introduced) as usize;
    let skip_order: HashMap<&str, usize> = active_progress
        .skipped_ids
        .iter()
        .enumerate()
        .map(|(order, id)| (id.as_str(), order + 1))
        .collect();

    let mut due_candidates: Vec<(usize, i64, usize)> = Vec::new();
    let mut new_candidates: Vec<(usize, usize)> = Vec::new();
    let mut soon_candidates: Vec<(usize, i64, usize)> = Vec::new();
    let mut earliest_future_due: Option<i64> = None;

    for (idx, card) in active_cards.iter().enumerate() {
        let skip_rank = skip_order.get(card.id.as_str()).copied().unwrap_or(0);
        match active_progress.cards.get(&card.id) {
            None => new_candidates.push((skip_rank, idx)),
            Some(p) => {
                if p.due_at <= now {
                    due_candidates.push((skip_rank, p.due_at, idx));
                } else {
                    let delta = p.due_at - now;
                    earliest_future_due = Some(match earliest_future_due {
                        Some(cur) => cur.min(delta),
                        None => delta,
                    });
                    if delta <= SOON_DUE_WINDOW_SECS {
                        soon_candidates.push((skip_rank, p.due_at, idx));
                    }
                }
            }
        }
    }

    due_candidates.sort_by_key(|&(s, due, i)| (s, due, i));
    new_candidates.sort_by_key(|&(s, i)| (s, i));
    soon_candidates.sort_by_key(|&(s, due, i)| (s, due, i));

    let due_count = due_candidates.len();
    let new_remaining = new_candidates.len().min(quota_left);

    let chosen_idx = due_candidates
        .first()
        .map(|&(_, _, i)| i)
        .or_else(|| (new_remaining > 0).then(|| new_candidates[0].1))
        .or_else(|| soon_candidates.first().map(|&(_, _, i)| i));

    let current_card = chosen_idx.map(|idx| {
        let card = &active_cards[idx];
        let prev = active_progress.cards.get(&card.id);
        VocabCardView {
            id: card.id.clone(),
            deck_id: deck_id.clone(),
            front: card.front.clone(),
            phonetic: card.phonetic.clone(),
            back: card.back.clone(),
            example: card.example.clone(),
            has_audio: card.audio.is_some(),
            is_new: prev.is_none(),
            interval_hints: compute_hints(prev, now),
        }
    });

    VocabSnapshot {
        decks: summaries,
        active_deck_id: Some(deck_id),
        active_deck_name: active_name,
        active_mode,
        current_index: chosen_idx.map_or(0, |i| i + 1),
        current_card,
        due_count,
        new_remaining,
        reviewed_today: active_progress.reviewed_count,
        total_cards: active_cards.len(),
        next_due_in_sec: earliest_future_due,
    }
}

pub fn import_deck_file(
    data_dir: &Path,
    source: &Path,
    deck_name: &str,
    mapping: &FieldMapping,
    now: i64,
) -> Result<String, String> {
    let preview = anki::inspect_file(source)?;
    let trimmed_name = deck_name.trim();
    let final_name = if trimmed_name.is_empty() {
        preview.suggested_deck_name
    } else {
        trimmed_name.to_owned()
    };

    let mut index = read_index(data_dir);
    let deck_id = generate_deck_id(&final_name, &index.decks, now);
    let out_media = media_dir(data_dir, &deck_id);
    let cards = anki::extract_cards(source, mapping, Some(&out_media))?;

    let meta = DeckMeta {
        id: deck_id.clone(),
        name: final_name,
        source_format: preview.format,
        mode: default_deck_mode(),
        created_at: now,
        total_cards: cards.len(),
    };
    atomic_write_json(&deck_path(data_dir, &deck_id), &cards)?;
    let init_progress = DeckProgress {
        day: day_key(now),
        ..DeckProgress::default()
    };
    atomic_write_json(&progress_path(data_dir, &deck_id), &init_progress)?;

    index.decks.push(meta);
    index.active_deck_id = Some(deck_id.clone());
    atomic_write_json(&index_path(data_dir), &index)?;
    Ok(deck_id)
}

pub fn import_sample_deck(data_dir: &Path, now: i64) -> Result<String, String> {
    let mut index = read_index(data_dir);
    let name = "开发者高频词汇（示例）";
    let deck_id = generate_deck_id("starter-dev-vocab", &index.decks, now);
    let samples = [
        ("ephemeral", "/ɪˈfem.ər.əl/", "adj. 短暂的；瞬息的；临时性的", "Ephemeral containers are destroyed once the task finishes."),
        ("idempotent", "/ˌaɪ.demˈpoʊ.tənt/", "adj. 幂等的（多次执行结果一致）", "Make retryable webhook handlers idempotent."),
        ("resilient", "/rɪˈzɪl.jənt/", "adj. 有韧性的；能快速恢复的", "A resilient watcher skips malformed files without crashing."),
        ("deterministic", "/dɪˌtɜːr.mɪˈnɪs.tɪk/", "adj. 确定性的；可复现的", "Keep lockfiles committed for deterministic builds."),
        ("ubiquitous", "/juːˈbɪk.wɪ.təs/", "adj. 无处不在的；普遍存在的", "JSON has become ubiquitous for local tool protocols."),
        ("concise", "/kənˈsaɪs/", "adj. 简明扼要的", "Write concise summaries that fit on a single HUD line."),
        ("coalesce", "/ˌkoʊ.əˈles/", "v. 合并；归并（如防抖合并事件）", "Debounce timers coalesce bursts of file-system writes."),
        ("transient", "/ˈtræn.zi.ənt/", "adj. 瞬态的；短暂出现的", "Retry transient lock errors during atomic rename on Windows."),
        ("pragmatic", "/præɡˈmæt.ɪk/", "adj. 务实的；讲究实效的", "Choose a pragmatic MVP before building heavy abstractions."),
        ("decouple", "/diːˈkʌp.əl/", "v. 解耦；分离依赖", "Decouple storage from rendering so widgets stay pluggable."),
        ("ambiguous", "/æmˈbɪɡ.ju.əs/", "adj. 含糊不清的；有歧义的", "Clarify ambiguous requirements before writing code."),
        ("mitigate", "/ˈmɪt.ɪ.ɡeɪt/", "v. 缓解；减轻（风险或问题）", "Validate file paths to mitigate traversal risks."),
    ];
    let cards: Vec<ImportedCard> = samples
        .iter()
        .enumerate()
        .map(|(i, (front, phonetic, back, example))| ImportedCard {
            id: format!("sample-{}", i + 1),
            front: (*front).into(),
            phonetic: Some((*phonetic).into()),
            back: (*back).into(),
            example: Some((*example).into()),
            audio: None,
            tags: vec!["sample".into()],
        })
        .collect();

    let meta = DeckMeta {
        id: deck_id.clone(),
        name: name.into(),
        source_format: "sample".into(),
        mode: default_deck_mode(),
        created_at: now,
        total_cards: cards.len(),
    };
    atomic_write_json(&deck_path(data_dir, &deck_id), &cards)?;
    let init_progress = DeckProgress {
        day: day_key(now),
        ..DeckProgress::default()
    };
    atomic_write_json(&progress_path(data_dir, &deck_id), &init_progress)?;

    index.decks.push(meta);
    index.active_deck_id = Some(deck_id.clone());
    atomic_write_json(&index_path(data_dir), &index)?;
    Ok(deck_id)
}

pub fn review_card(
    data_dir: &Path,
    card_id: &str,
    rating: u8,
    cfg: &VocabWidgetConfig,
    now: i64,
) -> Result<VocabSnapshot, String> {
    if !(1..=4).contains(&rating) {
        return Err("无效评分，应为 1~4。".into());
    }
    let index = read_index(data_dir);
    let deck_id = index
        .active_deck_id
        .filter(|id| index.decks.iter().any(|d| &d.id == id))
        .or_else(|| index.decks.first().map(|d| d.id.clone()))
        .ok_or("当前没有激活的词库。")?;

    let cards = read_deck_cards(data_dir, &deck_id);
    if !cards.iter().any(|c| c.id == card_id) {
        return Err("找不到该单词卡片。".into());
    }

    let mut progress = read_progress(data_dir, &deck_id);
    sync_progress_day(&mut progress, now);

    let prev = progress.cards.get(card_id).cloned();
    if prev.is_none() {
        progress.new_introduced = progress.new_introduced.saturating_add(1);
    }
    let next = schedule_next(prev.as_ref(), rating, now);
    progress.cards.insert(card_id.to_owned(), next);
    progress.reviewed_count = progress.reviewed_count.saturating_add(1);
    progress.skipped_ids.retain(|id| id != card_id);

    atomic_write_json(&progress_path(data_dir, &deck_id), &progress)?;
    Ok(load_snapshot(data_dir, cfg, now))
}

pub fn skip_card(
    data_dir: &Path,
    card_id: &str,
    cfg: &VocabWidgetConfig,
    now: i64,
) -> Result<VocabSnapshot, String> {
    let index = read_index(data_dir);
    let deck = index
        .active_deck_id
        .as_ref()
        .and_then(|id| index.decks.iter().find(|d| &d.id == id))
        .or_else(|| index.decks.first())
        .ok_or("当前没有激活的词库。")?;
    if deck.mode == "browse" {
        return step_card(data_dir, 1, cfg, now);
    }

    let deck_id = deck.id.clone();
    let mut progress = read_progress(data_dir, &deck_id);
    sync_progress_day(&mut progress, now);
    progress.skipped_ids.retain(|id| id != card_id);
    progress.skipped_ids.push(card_id.to_owned());
    atomic_write_json(&progress_path(data_dir, &deck_id), &progress)?;
    Ok(load_snapshot(data_dir, cfg, now))
}

pub fn step_card(
    data_dir: &Path,
    delta: i32,
    cfg: &VocabWidgetConfig,
    now: i64,
) -> Result<VocabSnapshot, String> {
    let index = read_index(data_dir);
    let deck = index
        .active_deck_id
        .as_ref()
        .and_then(|id| index.decks.iter().find(|d| &d.id == id))
        .or_else(|| index.decks.first())
        .ok_or("当前没有激活的词库。")?;
    let deck_id = deck.id.clone();
    let cards = read_deck_cards(data_dir, &deck_id);
    let total = cards.len();
    if total == 0 {
        return Ok(load_snapshot(data_dir, cfg, now));
    }

    let mut progress = read_progress(data_dir, &deck_id);
    sync_progress_day(&mut progress, now);

    if deck.mode == "browse" {
        let cur = (progress.browse_index % total) as isize;
        let next = (cur + delta as isize).rem_euclid(total as isize) as usize;
        progress.browse_index = next;
    } else if delta >= 0 {
        if let Some(cur) = load_snapshot(data_dir, cfg, now).current_card {
            progress.skipped_ids.retain(|id| id != &cur.id);
            progress.skipped_ids.push(cur.id);
        }
    } else {
        progress.skipped_ids.pop();
    }

    atomic_write_json(&progress_path(data_dir, &deck_id), &progress)?;
    Ok(load_snapshot(data_dir, cfg, now))
}

pub fn study_more(
    data_dir: &Path,
    extra: u32,
    cfg: &VocabWidgetConfig,
    now: i64,
) -> Result<VocabSnapshot, String> {
    let index = read_index(data_dir);
    let deck_id = index
        .active_deck_id
        .filter(|id| index.decks.iter().any(|d| &d.id == id))
        .or_else(|| index.decks.first().map(|d| d.id.clone()))
        .ok_or("当前没有激活的词库。")?;

    let mut progress = read_progress(data_dir, &deck_id);
    sync_progress_day(&mut progress, now);
    progress.extra_new_quota = progress.extra_new_quota.saturating_add(extra.clamp(1, 100));
    atomic_write_json(&progress_path(data_dir, &deck_id), &progress)?;
    Ok(load_snapshot(data_dir, cfg, now))
}

pub fn select_deck(
    data_dir: &Path,
    deck_id: &str,
    cfg: &VocabWidgetConfig,
    now: i64,
) -> Result<VocabSnapshot, String> {
    if !is_valid_id(deck_id) {
        return Err("无效词库 ID。".into());
    }
    let mut index = read_index(data_dir);
    if !index.decks.iter().any(|d| d.id == deck_id) {
        return Err("词库不存在。".into());
    }
    index.active_deck_id = Some(deck_id.to_owned());
    atomic_write_json(&index_path(data_dir), &index)?;
    Ok(load_snapshot(data_dir, cfg, now))
}

pub fn delete_deck(
    data_dir: &Path,
    deck_id: &str,
    cfg: &VocabWidgetConfig,
    now: i64,
) -> Result<VocabSnapshot, String> {
    if !is_valid_id(deck_id) {
        return Err("无效词库 ID。".into());
    }
    let mut index = read_index(data_dir);
    let before = index.decks.len();
    index.decks.retain(|d| d.id != deck_id);
    if index.decks.len() == before {
        return Err("词库不存在。".into());
    }
    if index.active_deck_id.as_deref() == Some(deck_id) {
        index.active_deck_id = index.decks.first().map(|d| d.id.clone());
    }
    let dpath = deck_path(data_dir, deck_id);
    if let Ok(mut cache) = deck_cache().lock() {
        cache.remove(&dpath);
    }
    let _ = fs::remove_file(dpath);
    let _ = fs::remove_file(progress_path(data_dir, deck_id));
    let mdir = media_dir(data_dir, deck_id);
    if mdir.is_dir() {
        let _ = fs::remove_dir_all(&mdir);
    }
    atomic_write_json(&index_path(data_dir), &index)?;
    Ok(load_snapshot(data_dir, cfg, now))
}

pub fn read_audio_data_url(
    data_dir: &Path,
    deck_id: &str,
    card_id: &str,
) -> Result<Option<String>, String> {
    if !is_valid_id(deck_id) {
        return Err("无效词库 ID。".into());
    }
    let cards = read_deck_cards(data_dir, deck_id);
    let Some(filename) = cards
        .into_iter()
        .find(|c| c.id == card_id)
        .and_then(|c| c.audio)
    else {
        return Ok(None);
    };
    if !is_safe_filename(&filename) {
        return Err("音频文件名无效。".into());
    }
    let path = media_dir(data_dir, deck_id).join(&filename);
    let Ok(bytes) = fs::read(&path) else {
        return Ok(None);
    };
    let mime = match Path::new(&filename)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("mp3") => "audio/mpeg",
        Some("ogg") => "audio/ogg",
        Some("wav") => "audio/wav",
        Some("m4a") => "audio/mp4",
        Some("webm") => "audio/webm",
        Some("aac") => "audio/aac",
        _ => "application/octet-stream",
    };
    Ok(Some(format!("data:{mime};base64,{}", encode_base64(&bytes))))
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = *chunk.get(1).unwrap_or(&0);
        let b2 = *chunk.get(2).unwrap_or(&0);
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(((b1 & 0x0F) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(b2 & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn sm2_scheduling_progresses_and_respects_ease_floor() {
        let t0 = 1_765_000_000;
        let first = schedule_next(None, 3, t0);
        assert_eq!(first.reps, 1);
        assert_eq!(first.interval_days, 1.0);
        assert_eq!(first.due_at, t0 + 86_400);

        let second = schedule_next(Some(&first), 3, t0 + 86_400);
        assert_eq!(second.reps, 2);
        assert_eq!(second.interval_days, 6.0);

        let third = schedule_next(Some(&second), 3, second.due_at);
        assert_eq!(third.reps, 3);
        assert_eq!(third.interval_days, 15.0);

        let mut lapsed = third;
        for _ in 0..10 {
            lapsed = schedule_next(Some(&lapsed), 1, t0 + 100);
        }
        assert_eq!(lapsed.reps, 0);
        assert!(lapsed.ease >= 1.3);
        assert_eq!(lapsed.due_at, t0 + 160);
    }

    #[test]
    fn sample_deck_review_quota_study_more_and_isolation() {
        let dir = tempdir().unwrap();
        let now = 1_765_000_000;
        let cfg = VocabWidgetConfig {
            daily_new_limit: 2,
            ..VocabWidgetConfig::default()
        };

        let deck_id = import_sample_deck(dir.path(), now).unwrap();
        let snap1 = load_snapshot(dir.path(), &cfg, now);
        assert_eq!(snap1.total_cards, 12);
        assert_eq!(snap1.new_remaining, 2);
        let c1 = snap1.current_card.unwrap();
        assert_eq!(c1.front, "ephemeral");

        // Rate Good -> moves to next new card
        let snap2 = review_card(dir.path(), &c1.id, 3, &cfg, now + 5).unwrap();
        assert_eq!(snap2.reviewed_today, 1);
        assert_eq!(snap2.new_remaining, 1);
        let c2 = snap2.current_card.unwrap();
        assert_ne!(c2.id, c1.id);

        // Rate Good on second card -> daily new quota exhausted
        let snap3 = review_card(dir.path(), &c2.id, 3, &cfg, now + 10).unwrap();
        assert_eq!(snap3.reviewed_today, 2);
        assert_eq!(snap3.new_remaining, 0);
        assert!(snap3.current_card.is_none());

        // Study more +3 unlocks 3 more new cards today
        let snap4 = study_more(dir.path(), 3, &cfg, now + 15).unwrap();
        assert_eq!(snap4.new_remaining, 3);
        assert!(snap4.current_card.is_some());

        // Delete deck cleans up files
        let snap5 = delete_deck(dir.path(), &deck_id, &cfg, now + 20).unwrap();
        assert!(snap5.decks.is_empty());
        assert!(!deck_path(dir.path(), &deck_id).exists());

        // Ensure notes.txt and notes-history/ were never touched
        assert!(!dir.path().join("notes.txt").exists());
        assert!(!dir.path().join("notes-history").exists());
    }

    #[test]
    fn skip_card_advances_to_next_words() {
        let dir = tempdir().unwrap();
        let now = 1_765_000_000;
        let cfg = VocabWidgetConfig::default();
        import_sample_deck(dir.path(), now).unwrap();

        let s1 = load_snapshot(dir.path(), &cfg, now);
        let c1 = s1.current_card.unwrap();
        assert_eq!(c1.front, "ephemeral");

        let s2 = skip_card(dir.path(), &c1.id, &cfg, now + 1).unwrap();
        let c2 = s2.current_card.unwrap();
        assert_eq!(c2.front, "idempotent");

        let s3 = skip_card(dir.path(), &c2.id, &cfg, now + 2).unwrap();
        let c3 = s3.current_card.unwrap();
        assert_eq!(c3.front, "resilient");
    }

    #[test]
    fn browse_mode_steps_forward_backward_and_switches_without_losing_vocab() {
        let dir = tempdir().unwrap();
        let now = 1_765_000_000;
        let cfg = VocabWidgetConfig::default();
        let vocab_id = import_sample_deck(dir.path(), now).unwrap();

        let browse_id = "leetcode-hot-100".to_owned();
        let browse_cards = vec![
            ImportedCard {
                id: "lc-1".into(),
                front: "1. 两数之和".into(),
                phonetic: Some("简单 · 哈希".into()),
                back: "给定数组 nums 和 target".into(),
                example: None,
                audio: None,
                tags: vec!["leetcode".into()],
            },
            ImportedCard {
                id: "lc-49".into(),
                front: "49. 字母异位词分组".into(),
                phonetic: Some("中等 · 哈希".into()),
                back: "给你一个字符串数组".into(),
                example: None,
                audio: None,
                tags: vec!["leetcode".into()],
            },
        ];
        atomic_write_json(&deck_path(dir.path(), &browse_id), &browse_cards).unwrap();
        atomic_write_json(&progress_path(dir.path(), &browse_id), &DeckProgress::default()).unwrap();

        let mut index = read_index(dir.path());
        index.decks.push(DeckMeta {
            id: browse_id.clone(),
            name: "力扣热题 100".into(),
            source_format: "leetcode".into(),
            mode: "browse".into(),
            created_at: now,
            total_cards: browse_cards.len(),
        });
        index.active_deck_id = Some(browse_id.clone());
        atomic_write_json(&index_path(dir.path()), &index).unwrap();

        let s1 = load_snapshot(dir.path(), &cfg, now);
        assert_eq!(s1.active_mode, "browse");
        assert_eq!(s1.current_index, 1);
        assert_eq!(s1.current_card.as_ref().unwrap().front, "1. 两数之和");

        let s2 = step_card(dir.path(), 1, &cfg, now + 1).unwrap();
        assert_eq!(s2.current_index, 2);
        assert_eq!(s2.current_card.as_ref().unwrap().front, "49. 字母异位词分组");

        // Wrap around backward from 1 -> 2
        let s3 = step_card(dir.path(), -1, &cfg, now + 2).unwrap();
        assert_eq!(s3.current_index, 1);
        let s4 = step_card(dir.path(), -1, &cfg, now + 3).unwrap();
        assert_eq!(s4.current_index, 2);

        // Switch back to flashcard deck without losing browse deck
        let sv = select_deck(dir.path(), &vocab_id, &cfg, now + 4).unwrap();
        assert_eq!(sv.active_mode, "flashcard");
        assert_eq!(sv.decks.len(), 2);
    }
}
