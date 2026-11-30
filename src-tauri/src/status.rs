use crate::storage::StatusHudConfig;
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const STATUS_DIR: &str = "status.d";
const MAX_ID_LEN: usize = 96;
const MAX_SUMMARY_CHARS: usize = 120;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentState {
    Running,
    Waiting,
    Done,
    Error,
}

impl AgentState {
    fn priority(self) -> u8 {
        match self {
            Self::Waiting => 0,
            Self::Error => 1,
            Self::Done => 2,
            Self::Running => 3,
        }
    }
}

#[derive(Deserialize)]
struct RawAgentStatus {
    id: String,
    agent: String,
    state: AgentState,
    summary: String,
    updated_at: i64,
    #[serde(default)]
    ttl_sec: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentStatusView {
    pub id: String,
    pub agent: String,
    pub state: AgentState,
    pub summary: String,
    pub updated_at: i64,
    pub ttl_sec: u64,
    pub expired: bool,
}

pub fn status_dir(data_dir: &Path) -> PathBuf {
    data_dir.join(STATUS_DIR)
}

pub fn is_valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_LEN
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

pub fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn truncate_summary(raw: &str) -> String {
    let single_line = raw.replace(['\r', '\n'], " ");
    let trimmed = single_line.trim();
    let mut chars = trimmed.chars();
    let collected: String = chars.by_ref().take(MAX_SUMMARY_CHARS).collect();
    if chars.next().is_some() {
        format!("{collected}…")
    } else {
        collected
    }
}

fn is_symlink(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|meta| meta.file_type().is_symlink())
        .unwrap_or(false)
}

pub fn dir_fingerprint(data_dir: &Path) -> Vec<(String, u64, u128)> {
    let dir = status_dir(data_dir);
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(_) => return Vec::new(),
    };
    let mut items = Vec::new();
    for entry in entries.flatten() {
        let name = match entry.file_name().into_string() {
            Ok(name) => name,
            Err(_) => continue,
        };
        if name.starts_with('.') || !name.ends_with(".json") {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        items.push((name, meta.len(), modified));
    }
    items.sort_unstable();
    items
}

pub fn read_statuses(
    data_dir: &Path,
    hud_cfg: &StatusHudConfig,
    now_unix: i64,
) -> Vec<AgentStatusView> {
    if !hud_cfg.enabled {
        return Vec::new();
    }
    let dir = status_dir(data_dir);
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(_) => return Vec::new(),
    };

    let mut result = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.starts_with('.') || !name.ends_with(".json") || is_symlink(&path) {
            continue;
        }
        let stem = &name[..name.len() - 5];
        if !is_valid_id(stem) {
            continue;
        }
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(err) => {
                eprintln!("[status.d] skip unreadable {}: {err}", path.display());
                continue;
            }
        };
        let raw = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes);
        let parsed: RawAgentStatus = match serde_json::from_slice(raw) {
            Ok(parsed) => parsed,
            Err(err) => {
                eprintln!("[status.d] skip invalid JSON {}: {err}", path.display());
                continue;
            }
        };
        let id = parsed.id.trim();
        let agent = parsed.agent.trim();
        if !is_valid_id(id) || id != stem || agent.is_empty() {
            eprintln!(
                "[status.d] skip malformed or mismatched-id entry {}",
                path.display()
            );
            continue;
        }
        let ttl_sec = parsed.ttl_sec.unwrap_or(hud_cfg.default_ttl_sec).max(1);
        let age = now_unix.saturating_sub(parsed.updated_at);
        let expired = age > ttl_sec as i64;
        if hud_cfg.hide_expired && expired {
            continue;
        }
        result.push(AgentStatusView {
            id: id.to_owned(),
            agent: agent.to_owned(),
            state: parsed.state,
            summary: truncate_summary(&parsed.summary),
            updated_at: parsed.updated_at,
            ttl_sec,
            expired,
        });
    }

    result.sort_by(|a, b| {
        a.state
            .priority()
            .cmp(&b.state.priority())
            .then_with(|| Reverse(a.updated_at).cmp(&Reverse(b.updated_at)))
            .then_with(|| a.id.cmp(&b.id))
    });
    result
}

pub fn clear_status(data_dir: &Path, id: &str) -> Result<(), String> {
    if !is_valid_id(id) {
        return Err("无效的状态 ID".into());
    }
    let path = status_dir(data_dir).join(format!("{id}.json"));
    if is_symlink(&path) {
        return Err("拒绝删除符号链接状态文件".into());
    }
    match fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(format!("清除状态失败（{}）：{err}", path.display())),
    }
}

pub fn clear_finished_statuses(data_dir: &Path, hud_cfg: &StatusHudConfig) -> Result<(), String> {
    let items = read_statuses(data_dir, hud_cfg, now_unix_secs());
    for item in items {
        if matches!(item.state, AgentState::Done | AgentState::Error) {
            clear_status(data_dir, &item.id)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn empty_or_missing_dir_returns_empty() {
        let dir = tempdir().unwrap();
        let items = read_statuses(dir.path(), &StatusHudConfig::default(), 1_764_520_000);
        assert!(items.is_empty());
    }

    #[test]
    fn sorts_by_priority_and_skips_corrupt_or_temp_files() {
        let dir = tempdir().unwrap();
        let sdir = status_dir(dir.path());
        fs::create_dir_all(&sdir).unwrap();

        fs::write(
            sdir.join("run-1.json"),
            r#"{"id":"run-1","agent":"codex","state":"running","summary":"running tests","updated_at":1000}"#,
        )
        .unwrap();
        fs::write(
            sdir.join("wait-1.json"),
            r#"{"id":"wait-1","agent":"claude","state":"waiting","summary":"need review","updated_at":900}"#,
        )
        .unwrap();
        fs::write(
            sdir.join("err-1.json"),
            r#"{"id":"err-1","agent":"pi","state":"error","summary":"build failed","updated_at":950}"#,
        )
        .unwrap();
        fs::write(
            sdir.join("done-1.json"),
            r#"{"id":"done-1","agent":"claude","state":"done","summary":"all green","updated_at":990}"#,
        )
        .unwrap();
        fs::write(sdir.join("broken.json"), "{not-valid-json").unwrap();
        fs::write(
            sdir.join(".tmp-write.json.tmp"),
            r#"{"id":"tmp","agent":"x","state":"done","summary":"ignore","updated_at":1000}"#,
        )
        .unwrap();

        let items = read_statuses(dir.path(), &StatusHudConfig::default(), 1100);
        let ids: Vec<&str> = items.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, vec!["wait-1", "err-1", "done-1", "run-1"]);
    }

    #[test]
    fn ttl_hides_or_marks_expired() {
        let dir = tempdir().unwrap();
        let sdir = status_dir(dir.path());
        fs::create_dir_all(&sdir).unwrap();
        fs::write(
            sdir.join("old-1.json"),
            r#"{"id":"old-1","agent":"claude","state":"done","summary":"old","updated_at":100,"ttl_sec":60}"#,
        )
        .unwrap();

        let hidden = read_statuses(dir.path(), &StatusHudConfig::default(), 500);
        assert!(hidden.is_empty());

        let cfg = StatusHudConfig {
            hide_expired: false,
            ..StatusHudConfig::default()
        };
        let shown = read_statuses(dir.path(), &cfg, 500);
        assert_eq!(shown.len(), 1);
        assert!(shown[0].expired);
    }

    #[test]
    fn clear_status_deletes_valid_and_rejects_traversal() {
        let dir = tempdir().unwrap();
        let sdir = status_dir(dir.path());
        fs::create_dir_all(&sdir).unwrap();
        let target = sdir.join("claude-order.json");
        fs::write(&target, "{}").unwrap();

        assert!(clear_status(dir.path(), "../notes").is_err());
        clear_status(dir.path(), "claude-order").unwrap();
        assert!(!target.exists());
    }

    #[test]
    fn skips_mismatched_filename_id_and_batch_clears_finished() {
        let dir = tempdir().unwrap();
        let sdir = status_dir(dir.path());
        fs::create_dir_all(&sdir).unwrap();
        fs::write(
            sdir.join("wrong-name.json"),
            r#"{"id":"other-id","agent":"claude","state":"done","summary":"mismatch","updated_at":1000}"#,
        )
        .unwrap();
        fs::write(
            sdir.join("done-a.json"),
            r#"{"id":"done-a","agent":"claude","state":"done","summary":"ok","updated_at":1000}"#,
        )
        .unwrap();
        fs::write(
            sdir.join("err-b.json"),
            r#"{"id":"err-b","agent":"pi","state":"error","summary":"boom","updated_at":1000}"#,
        )
        .unwrap();
        fs::write(
            sdir.join("wait-c.json"),
            r#"{"id":"wait-c","agent":"codex","state":"waiting","summary":"hold","updated_at":1000}"#,
        )
        .unwrap();

        let cfg = StatusHudConfig {
            hide_expired: false,
            ..StatusHudConfig::default()
        };
        let before = read_statuses(dir.path(), &cfg, 1050);
        let ids: Vec<&str> = before.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, vec!["wait-c", "err-b", "done-a"]);

        clear_finished_statuses(dir.path(), &cfg).unwrap();
        let after = read_statuses(dir.path(), &cfg, 1050);
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].id, "wait-c");
    }
}
