use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};
use tempfile::NamedTempFile;

pub const ATTACHMENTS_DIR: &str = "attachments";
pub const MAX_IMAGE_BYTES: usize = 10 * 1024 * 1024;
pub const CLEANUP_GRACE_SECS: u64 = 5 * 60;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedAttachment {
    pub rel_path: String,
    pub file_name: String,
    pub mime: String,
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentStats {
    pub total_files: usize,
    pub total_bytes: u64,
    pub referenced_files: usize,
    pub unreferenced_files: usize,
    pub unreferenced_bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupResult {
    pub removed_files: usize,
    pub freed_bytes: u64,
    pub stats: AttachmentStats,
}

pub fn detect_image_format(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some(("png", "image/png"));
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some(("jpg", "image/jpeg"));
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(("webp", "image/webp"));
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some(("gif", "image/gif"));
    }
    None
}

fn mime_for_ext(ext: &str) -> Option<&'static str> {
    match ext {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        _ => None,
    }
}

pub fn validate_attachment_filename(filename: &str) -> Option<(&str, &'static str)> {
    if filename.is_empty()
        || filename.contains('/')
        || filename.contains('\\')
        || filename.contains("..")
    {
        return None;
    }
    let (stem, ext) = filename.rsplit_once('.')?;
    if !(8..=64).contains(&stem.len())
        || !stem
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    {
        return None;
    }
    let mime = mime_for_ext(ext)?;
    Some((filename, mime))
}

pub fn validate_rel_path(rel_path: &str) -> Result<(&str, &'static str), String> {
    let trimmed = rel_path.trim();
    let filename = trimmed
        .strip_prefix("attachments/")
        .ok_or_else(|| "图片附件路径无效".to_string())?;
    validate_attachment_filename(filename).ok_or_else(|| "图片附件文件名不合法".into())
}

fn resolve_existing_file(data_dir: &Path, rel_path: &str) -> Result<(PathBuf, &'static str), String> {
    let (filename, mime) = validate_rel_path(rel_path)?;
    let path = data_dir.join(ATTACHMENTS_DIR).join(filename);
    let meta = fs::symlink_metadata(&path).map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            format!("找不到图片附件：{filename}")
        } else {
            format!("无法访问图片附件：{e}")
        }
    })?;
    if is_symlink_or_reparse(&meta) || !meta.is_file() {
        return Err("图片附件类型无效".into());
    }
    if meta.len() > MAX_IMAGE_BYTES as u64 {
        return Err("图片附件超过 10 MB 限制".into());
    }
    Ok((path, mime))
}

fn is_symlink_or_reparse(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & REPARSE_POINT != 0 {
            return true;
        }
    }
    meta.file_type().is_symlink()
}

pub fn save_image_bytes(data_dir: &Path, bytes: &[u8]) -> Result<SavedAttachment, String> {
    if bytes.is_empty() {
        return Err("图片数据为空".into());
    }
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err("图片超过 10 MB 上限，请先裁剪或压缩后再粘贴".into());
    }
    let (ext, mime) =
        detect_image_format(bytes).ok_or_else(|| "不支持的图片格式（仅支持 PNG/JPEG/WebP/GIF）")?;

    let digest = Sha256::digest(bytes);
    let mut hash_hex = String::with_capacity(16);
    for byte in &digest[..8] {
        hash_hex.push_str(&format!("{byte:02x}"));
    }

    let file_name = format!("{hash_hex}.{ext}");
    let rel_path = format!("{ATTACHMENTS_DIR}/{file_name}");
    let dir = data_dir.join(ATTACHMENTS_DIR);
    fs::create_dir_all(&dir).map_err(|e| format!("创建附件目录失败：{e}"))?;
    let target = dir.join(&file_name);

    match fs::symlink_metadata(&target) {
        Ok(meta) if !is_symlink_or_reparse(&meta) && meta.is_file() => {
            return Ok(SavedAttachment {
                rel_path,
                file_name,
                mime: mime.to_string(),
                size: meta.len(),
            });
        }
        Ok(_) => return Err("目标附件路径已存在且不可写入".into()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(format!("检查目标附件失败：{err}")),
    }

    let mut tmp = NamedTempFile::new_in(&dir).map_err(|e| format!("创建临时图片文件失败：{e}"))?;
    tmp.write_all(bytes)
        .and_then(|()| tmp.as_file().sync_all())
        .map_err(|e| format!("写入图片文件失败：{e}"))?;
    tmp.persist(&target)
        .map_err(|e| format!("保存图片文件失败：{}", e.error))?;

    Ok(SavedAttachment {
        rel_path,
        file_name,
        mime: mime.to_string(),
        size: bytes.len() as u64,
    })
}

pub fn save_image_file(data_dir: &Path, source: &Path) -> Result<SavedAttachment, String> {
    let meta = fs::symlink_metadata(source).map_err(|e| format!("无法读取所选图片：{e}"))?;
    if is_symlink_or_reparse(&meta) || !meta.is_file() {
        return Err("所选图片不是常规文件".into());
    }
    if meta.len() > MAX_IMAGE_BYTES as u64 {
        return Err("所选图片超过 10 MB 上限".into());
    }
    let mut file = File::open(source).map_err(|e| format!("打开图片失败：{e}"))?;
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.read_to_end(&mut bytes)
        .map_err(|e| format!("读取图片内容失败：{e}"))?;
    save_image_bytes(data_dir, &bytes)
}

fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as usize;
        let b1 = chunk.get(1).copied().unwrap_or(0) as usize;
        let b2 = chunk.get(2).copied().unwrap_or(0) as usize;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[(n >> 18) & 0x3F] as char);
        out.push(TABLE[(n >> 12) & 0x3F] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(n >> 6) & 0x3F] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[n & 0x3F] as char
        } else {
            '='
        });
    }
    out
}

pub fn read_image_data_url(data_dir: &Path, rel_path: &str) -> Result<String, String> {
    let (path, mime) = resolve_existing_file(data_dir, rel_path)?;
    let bytes = fs::read(&path).map_err(|e| format!("读取图片附件失败：{e}"))?;
    Ok(format!("data:{mime};base64,{}", encode_base64(&bytes)))
}

pub fn open_image_external(data_dir: &Path, rel_path: &str) -> Result<(), String> {
    let (path, _) = resolve_existing_file(data_dir, rel_path)?;

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        Command::new("cmd")
            .args(["/C", "start", ""])
            .arg(&path)
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("使用系统查看器打开失败：{e}"))?;
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg(&path)
            .spawn()
            .map_err(|e| format!("使用预览打开失败：{e}"))?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        Command::new("xdg-open")
            .arg(&path)
            .spawn()
            .map_err(|e| format!("打开图片失败：{e}"))?;
    }
    Ok(())
}

pub fn extract_referenced_filenames(note_text: &str) -> HashSet<String> {
    let mut refs = HashSet::new();
    let needle = "](attachments/";
    let mut cursor = 0;
    while let Some(pos) = note_text[cursor..].find(needle) {
        let start = cursor + pos + 2; // points to "attachments/..."
        let after_prefix = start + "attachments/".len();
        if let Some(end_rel) = note_text[after_prefix..].find(')') {
            let filename = note_text[after_prefix..after_prefix + end_rel].trim();
            if validate_attachment_filename(filename).is_some() {
                refs.insert(filename.to_string());
            }
            cursor = after_prefix + end_rel + 1;
        } else {
            break;
        }
    }
    refs
}

pub fn inspect_attachments(data_dir: &Path, note_text: &str) -> Result<AttachmentStats, String> {
    let dir = data_dir.join(ATTACHMENTS_DIR);
    if !dir.is_dir() {
        return Ok(AttachmentStats {
            total_files: 0,
            total_bytes: 0,
            referenced_files: 0,
            unreferenced_files: 0,
            unreferenced_bytes: 0,
        });
    }

    let referenced = extract_referenced_filenames(note_text);
    let mut stats = AttachmentStats {
        total_files: 0,
        total_bytes: 0,
        referenced_files: 0,
        unreferenced_files: 0,
        unreferenced_bytes: 0,
    };

    for entry in fs::read_dir(&dir).map_err(|e| format!("扫描附件目录失败：{e}"))? {
        let entry = entry.map_err(|e| format!("读取附件条目失败：{e}"))?;
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if validate_attachment_filename(name_str).is_none() {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if is_symlink_or_reparse(&meta) || !meta.is_file() {
            continue;
        }
        let size = meta.len();
        stats.total_files += 1;
        stats.total_bytes = stats.total_bytes.saturating_add(size);
        if referenced.contains(name_str) {
            stats.referenced_files += 1;
        } else {
            stats.unreferenced_files += 1;
            stats.unreferenced_bytes = stats.unreferenced_bytes.saturating_add(size);
        }
    }

    Ok(stats)
}

pub fn cleanup_unused_attachments(
    data_dir: &Path,
    note_text: &str,
    grace_secs: u64,
) -> Result<CleanupResult, String> {
    let dir = data_dir.join(ATTACHMENTS_DIR);
    if dir.is_dir() {
        let referenced = extract_referenced_filenames(note_text);
        let now = SystemTime::now();
        let mut removed_files = 0usize;
        let mut freed_bytes = 0u64;

        for entry in fs::read_dir(&dir).map_err(|e| format!("扫描附件目录失败：{e}"))? {
            let entry = entry.map_err(|e| format!("读取附件条目失败：{e}"))?;
            let name = entry.file_name();
            let Some(name_str) = name.to_str() else {
                continue;
            };
            if validate_attachment_filename(name_str).is_none() || referenced.contains(name_str) {
                continue;
            }
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if is_symlink_or_reparse(&meta) || !meta.is_file() {
                continue;
            }
            if grace_secs > 0 {
                let age = meta
                    .modified()
                    .ok()
                    .and_then(|mtime| now.duration_since(mtime).ok())
                    .unwrap_or(Duration::ZERO);
                if age < Duration::from_secs(grace_secs) {
                    continue;
                }
            }
            let size = meta.len();
            if fs::remove_file(&path).is_ok() {
                removed_files += 1;
                freed_bytes = freed_bytes.saturating_add(size);
            }
        }

        let stats = inspect_attachments(data_dir, note_text)?;
        return Ok(CleanupResult {
            removed_files,
            freed_bytes,
            stats,
        });
    }

    let stats = inspect_attachments(data_dir, note_text)?;
    Ok(CleanupResult {
        removed_files: 0,
        freed_bytes: 0,
        stats,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn tiny_png() -> Vec<u8> {
        // Minimal valid PNG header + 1x1 IHDR payload bytes for format verification
        vec![
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89,
        ]
    }

    #[test]
    fn detects_supported_formats_and_rejects_invalid_or_oversized_bytes() {
        assert_eq!(detect_image_format(&tiny_png()), Some(("png", "image/png")));
        assert_eq!(
            detect_image_format(&[0xFF, 0xD8, 0xFF, 0xE0, 0x00]),
            Some(("jpg", "image/jpeg"))
        );
        assert_eq!(
            detect_image_format(b"RIFF\x00\x00\x00\x00WEBPVP8 "),
            Some(("webp", "image/webp"))
        );
        assert_eq!(
            detect_image_format(b"GIF89a\x01\x00"),
            Some(("gif", "image/gif"))
        );
        assert_eq!(detect_image_format(b"not an image"), None);

        let tmp = tempdir().unwrap();
        assert!(save_image_bytes(tmp.path(), b"plain text").is_err());
        let oversized = vec![0x89; MAX_IMAGE_BYTES + 1];
        assert!(save_image_bytes(tmp.path(), &oversized).is_err());
    }

    #[test]
    fn deduplicates_saved_images_and_roundtrips_data_url() {
        let tmp = tempdir().unwrap();
        let png = tiny_png();
        let first = save_image_bytes(tmp.path(), &png).unwrap();
        let second = save_image_bytes(tmp.path(), &png).unwrap();
        assert_eq!(first, second);
        assert!(first.rel_path.starts_with("attachments/"));
        assert!(first.rel_path.ends_with(".png"));

        let data_url = read_image_data_url(tmp.path(), &first.rel_path).unwrap();
        assert!(data_url.starts_with("data:image/png;base64,iVBORw0KGgo"));
    }

    #[test]
    fn rejects_invalid_and_traversal_attachment_paths() {
        assert!(validate_rel_path("../notes.txt").is_err());
        assert!(validate_rel_path("attachments/../notes.txt").is_err());
        assert!(validate_rel_path("attachments/abcdef01.exe").is_err());
        assert!(validate_rel_path("attachments/short.png").is_err());
        assert!(validate_rel_path("attachments/0123456789abcdef.png").is_ok());
    }

    #[test]
    fn extracts_references_and_cleans_unreferenced_respecting_grace() {
        let tmp = tempdir().unwrap();
        let png_a = tiny_png();
        let mut png_b = tiny_png();
        png_b.push(0x01);

        let a = save_image_bytes(tmp.path(), &png_a).unwrap();
        let b = save_image_bytes(tmp.path(), &png_b).unwrap();
        let note = format!("记录：\n![截图 11:00]({})\n文字结束", a.rel_path);

        let refs = extract_referenced_filenames(&note);
        assert!(refs.contains(&a.file_name));
        assert!(!refs.contains(&b.file_name));

        let stats = inspect_attachments(tmp.path(), &note).unwrap();
        assert_eq!(stats.total_files, 2);
        assert_eq!(stats.referenced_files, 1);
        assert_eq!(stats.unreferenced_files, 1);
        assert_eq!(stats.unreferenced_bytes, b.size);

        // Inside grace window, newly pasted unreferenced image stays intact.
        let kept = cleanup_unused_attachments(tmp.path(), &note, 300).unwrap();
        assert_eq!(kept.removed_files, 0);
        assert!(tmp.path().join(&b.rel_path).is_file());

        // With 0s grace window, unreferenced image is removed while referenced stays.
        let cleaned = cleanup_unused_attachments(tmp.path(), &note, 0).unwrap();
        assert_eq!(cleaned.removed_files, 1);
        assert_eq!(cleaned.freed_bytes, b.size);
        assert!(tmp.path().join(&a.rel_path).is_file());
        assert!(!tmp.path().join(&b.rel_path).exists());
    }
}
