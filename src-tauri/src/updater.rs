use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const RELEASES_LATEST_API: &str =
    "https://api.github.com/repos/gosleeper/floating-note/releases/latest";
pub const RELEASES_PAGE_URL: &str = "https://github.com/gosleeper/floating-note/releases";
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const AUTO_CHECK_INITIAL_DELAY_SECS: u64 = 8;
pub const AUTO_CHECK_INTERVAL_SECS: u64 = 4 * 60 * 60;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub tag_name: String,
    pub has_update: bool,
    pub release_name: String,
    pub release_notes: String,
    pub release_url: String,
    pub published_at: Option<String>,
    pub asset_name: Option<String>,
    pub asset_url: Option<String>,
    pub asset_size: Option<u64>,
    pub asset_sha256: Option<String>,
    pub install_kind: String,
    pub can_online_update: bool,
    pub checked_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProgress {
    pub stage: String,
    pub downloaded: u64,
    pub total: Option<u64>,
    pub percent: Option<u8>,
    pub message: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct GitHubAsset {
    pub name: String,
    pub browser_download_url: String,
    pub size: u64,
    #[serde(default)]
    pub digest: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GitHubRelease {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    body: Option<String>,
    html_url: String,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GitHubAsset>,
}

pub fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn parse_version(raw: &str) -> Option<(u64, u64, u64)> {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    let core = stripped
        .split(['-', '+'])
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next()?.parse::<u64>().ok()?;
    let patch = match parts.next() {
        Some(p) => p.parse::<u64>().ok()?,
        None => 0,
    };
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

pub fn is_newer_version(current: &str, latest: &str) -> bool {
    match (parse_version(current), parse_version(latest)) {
        (Some(cur), Some(new)) => new > cur,
        _ => false,
    }
}

pub fn normalize_version_label(raw: &str) -> String {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    stripped.to_string()
}

pub fn detect_install_kind(exe_path: &Path) -> &'static str {
    if cfg!(target_os = "windows") {
        if exe_path
            .parent()
            .is_some_and(|dir| dir.join("uninstall.exe").is_file())
        {
            "windows-nsis"
        } else {
            "windows-portable"
        }
    } else if cfg!(target_os = "macos") {
        "macos-dmg"
    } else {
        "unsupported"
    }
}

pub fn parse_sha256_digest(digest: Option<&str>) -> Option<String> {
    let raw = digest?.trim();
    let hex_part = raw
        .strip_prefix("sha256:")
        .or_else(|| raw.strip_prefix("SHA256:"))?
        .trim();
    if hex_part.len() == 64 && hex_part.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(hex_part.to_ascii_lowercase())
    } else {
        None
    }
}

pub fn is_allowed_download_url(url: &str) -> bool {
    url.starts_with("https://github.com/gosleeper/floating-note/")
        || url.starts_with("https://objects.githubusercontent.com/")
        || url.starts_with("https://release-assets.githubusercontent.com/")
}

pub fn select_release_asset<'a>(
    assets: &'a [GitHubAsset],
    install_kind: &str,
    arch: &str,
) -> Option<&'a GitHubAsset> {
    let find_suffix = |suffix: &str| {
        assets
            .iter()
            .find(|asset| asset.name.to_ascii_lowercase().ends_with(suffix))
    };

    match install_kind {
        "windows-nsis" => find_suffix("-setup.exe").or_else(|| find_suffix("-portable.exe")),
        "windows-portable" => find_suffix("-portable.exe").or_else(|| find_suffix("-setup.exe")),
        "macos-dmg" => {
            if arch == "aarch64" {
                find_suffix("aarch64.dmg")
                    .or_else(|| find_suffix("arm64.dmg"))
                    .or_else(|| find_suffix(".dmg"))
            } else if arch == "x86_64" {
                find_suffix("x64.dmg")
                    .or_else(|| find_suffix("x86_64.dmg"))
                    .or_else(|| find_suffix(".dmg"))
            } else {
                find_suffix(".dmg")
            }
        }
        _ => None,
    }
}

fn build_http_client(timeout_secs: u64) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .map_err(|e| format!("初始化网络客户端失败：{e}"))
}

pub async fn check_for_update() -> Result<UpdateInfo, String> {
    let client = build_http_client(15)?;
    let response = client
        .get(RELEASES_LATEST_API)
        .header("User-Agent", format!("FloatNote/{CURRENT_VERSION}"))
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| format!("连接 GitHub 失败：{e}"))?;

    if !response.status().is_success() {
        let status = response.status();
        let hint = if status.as_u16() == 403 || status.as_u16() == 429 {
            "GitHub API 请求受限，请稍后再试"
        } else {
            "无法获取最新版本信息"
        };
        return Err(format!("{hint}（HTTP {status}）"));
    }

    let release = response
        .json::<GitHubRelease>()
        .await
        .map_err(|e| format!("解析更新信息失败：{e}"))?;

    if release.draft || release.prerelease {
        return Err("最新 Release 为草稿或预发布版本，暂不自动推送".into());
    }

    let latest_version = normalize_version_label(&release.tag_name);
    let has_update = is_newer_version(CURRENT_VERSION, &release.tag_name);
    let exe_path = env::current_exe().unwrap_or_default();
    let install_kind = detect_install_kind(&exe_path).to_string();
    let asset = select_release_asset(&release.assets, &install_kind, env::consts::ARCH);
    let asset_url = asset
        .map(|a| a.browser_download_url.clone())
        .filter(|u| is_allowed_download_url(u));
    let asset_sha256 = asset.and_then(|a| parse_sha256_digest(a.digest.as_deref()));
    let can_online_update = has_update && asset_url.is_some() && install_kind != "unsupported";

    Ok(UpdateInfo {
        current_version: CURRENT_VERSION.to_string(),
        latest_version: if latest_version.is_empty() {
            release.tag_name.clone()
        } else {
            latest_version
        },
        tag_name: release.tag_name,
        has_update,
        release_name: release.name.unwrap_or_default(),
        release_notes: release.body.unwrap_or_default(),
        release_url: if release.html_url.starts_with(RELEASES_PAGE_URL) {
            release.html_url
        } else {
            RELEASES_PAGE_URL.to_string()
        },
        published_at: release.published_at,
        asset_name: asset.map(|a| a.name.clone()),
        asset_url,
        asset_size: asset.map(|a| a.size),
        asset_sha256,
        install_kind,
        can_online_update,
        checked_at: now_unix_secs(),
    })
}

fn sanitize_asset_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('.');
    if trimmed.is_empty() {
        "floatnote-update.bin".into()
    } else {
        trimmed.to_string()
    }
}

pub async fn download_update_asset<F>(
    info: &UpdateInfo,
    mut on_progress: F,
) -> Result<PathBuf, String>
where
    F: FnMut(UpdateProgress),
{
    let asset_url = info
        .asset_url
        .as_deref()
        .ok_or("当前版本没有可用的在线更新安装包")?;
    if !is_allowed_download_url(asset_url) {
        return Err("更新下载地址不在受信任域名范围内".into());
    }

    let safe_name = sanitize_asset_filename(
        info.asset_name
            .as_deref()
            .unwrap_or("floatnote-update.bin"),
    );
    let update_dir = env::temp_dir().join("floatnote-updates");
    fs::create_dir_all(&update_dir).map_err(|e| format!("创建临时更新目录失败：{e}"))?;
    let part_path = update_dir.join(format!("{safe_name}.part"));
    let final_path = update_dir.join(&safe_name);
    let _ = fs::remove_file(&part_path);
    let _ = fs::remove_file(&final_path);

    let client = build_http_client(300)?;
    let mut response = client
        .get(asset_url)
        .header("User-Agent", format!("FloatNote/{CURRENT_VERSION}"))
        .send()
        .await
        .map_err(|e| format!("下载更新失败：{e}"))?;

    if !response.status().is_success() {
        return Err(format!("下载更新失败（HTTP {}）", response.status()));
    }
    if !is_allowed_download_url(response.url().as_str()) {
        return Err("更新重定向地址不在受信任域名范围内".into());
    }

    let total = response.content_length().or(info.asset_size);
    on_progress(UpdateProgress {
        stage: "downloading".into(),
        downloaded: 0,
        total,
        percent: total.map(|_| 0),
        message: format!("正在下载 {safe_name}…"),
    });

    let mut file = fs::File::create(&part_path).map_err(|e| format!("创建更新文件失败：{e}"))?;
    let mut hasher = Sha256::new();
    let mut downloaded: u64 = 0;
    let mut last_emit = Instant::now();
    let mut last_percent: Option<u8> = Some(0);

    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                if let Err(e) = file.write_all(&chunk) {
                    drop(file);
                    let _ = fs::remove_file(&part_path);
                    return Err(format!("写入更新文件失败：{e}"));
                }
                hasher.update(&chunk);
                downloaded = downloaded.saturating_add(chunk.len() as u64);

                let percent = total.filter(|&t| t > 0).map(|t| {
                    let pct = ((downloaded as u128 * 100) / (t as u128)).min(100);
                    pct as u8
                });
                if percent != last_percent || last_emit.elapsed() >= Duration::from_millis(150) {
                    last_percent = percent;
                    last_emit = Instant::now();
                    on_progress(UpdateProgress {
                        stage: "downloading".into(),
                        downloaded,
                        total,
                        percent,
                        message: match percent {
                            Some(p) => format!("正在下载 {safe_name} ({p}%)…"),
                            None => format!(
                                "正在下载 {safe_name} ({:.1} MB)…",
                                downloaded as f64 / (1024.0 * 1024.0)
                            ),
                        },
                    });
                }
            }
            Ok(None) => break,
            Err(e) => {
                drop(file);
                let _ = fs::remove_file(&part_path);
                return Err(format!("读取更新数据失败：{e}"));
            }
        }
    }

    if let Err(e) = file.sync_all() {
        drop(file);
        let _ = fs::remove_file(&part_path);
        return Err(format!("落盘更新文件失败：{e}"));
    }
    drop(file);

    on_progress(UpdateProgress {
        stage: "verifying".into(),
        downloaded,
        total,
        percent: Some(100),
        message: "正在校验安装包完整性…".into(),
    });

    if let Some(expected_sha) = info.asset_sha256.as_deref() {
        let actual_sha = format!("{:x}", hasher.finalize());
        if actual_sha != expected_sha {
            let _ = fs::remove_file(&part_path);
            return Err("更新包 SHA-256 校验失败，已自动丢弃".into());
        }
    }

    if fs::rename(&part_path, &final_path).is_err() {
        fs::copy(&part_path, &final_path).map_err(|e| {
            let _ = fs::remove_file(&part_path);
            format!("保存更新包失败：{e}")
        })?;
        let _ = fs::remove_file(&part_path);
    }

    Ok(final_path)
}

#[cfg(windows)]
pub fn spawn_windows_update(downloaded: &Path, install_kind: &str) -> Result<(), String> {
    use std::os::windows::process::CommandExt;

    const CREATE_NO_WINDOW: u32 = 0x08000000;
    const DETACHED_PROCESS: u32 = 0x00000008;

    let target_exe = env::current_exe().map_err(|e| format!("无法获取当前程序路径：{e}"))?;
    let update_dir = env::temp_dir().join("floatnote-updates");
    fs::create_dir_all(&update_dir).map_err(|e| format!("无法创建更新脚本目录：{e}"))?;
    let script_path = update_dir.join("apply-update.ps1");

    let script = r#"param(
  [int]$OldPid,
  [string]$DownloadedPath,
  [string]$TargetPath,
  [string]$Mode
)
$ErrorActionPreference = 'Stop'
for ($i = 0; $i -lt 120; $i++) {
  if (-not (Get-Process -Id $OldPid -ErrorAction SilentlyContinue)) { break }
  Start-Sleep -Milliseconds 250
}
Start-Sleep -Milliseconds 300
if ($Mode -eq 'windows-portable') {
  $backup = "$TargetPath.old"
  if (Test-Path -LiteralPath $backup) {
    Remove-Item -LiteralPath $backup -Force -ErrorAction SilentlyContinue
  }
  $replaced = $false
  for ($i = 0; $i -lt 20; $i++) {
    try {
      if (Test-Path -LiteralPath $TargetPath) {
        Move-Item -LiteralPath $TargetPath -Destination $backup -Force
      }
      Move-Item -LiteralPath $DownloadedPath -Destination $TargetPath -Force
      $replaced = $true
      break
    } catch {
      if (-not (Test-Path -LiteralPath $TargetPath) -and (Test-Path -LiteralPath $backup)) {
        Move-Item -LiteralPath $backup -Destination $TargetPath -Force -ErrorAction SilentlyContinue
      }
      Start-Sleep -Milliseconds 250
    }
  }
  if (-not $replaced) {
    throw "Failed to replace $TargetPath"
  }
  Start-Process -FilePath $TargetPath
  Start-Sleep -Milliseconds 800
  if (Test-Path -LiteralPath $backup) {
    Remove-Item -LiteralPath $backup -Force -ErrorAction SilentlyContinue
  }
} else {
  Start-Process -FilePath $DownloadedPath
}
"#;
    fs::write(&script_path, script).map_err(|e| format!("写入更新脚本失败：{e}"))?;

    Command::new("powershell.exe")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-WindowStyle", "Hidden", "-File"])
        .arg(&script_path)
        .args(["-OldPid", &std::process::id().to_string(), "-DownloadedPath"])
        .arg(downloaded)
        .arg("-TargetPath")
        .arg(&target_exe)
        .args(["-Mode", install_kind])
        .creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS)
        .spawn()
        .map_err(|e| format!("启动更新助手失败：{e}"))?;

    Ok(())
}

#[cfg(target_os = "macos")]
pub fn open_macos_dmg(downloaded: &Path) -> Result<(), String> {
    Command::new("open")
        .arg(downloaded)
        .spawn()
        .map_err(|e| format!("无法打开更新磁盘映像：{e}"))?;
    Ok(())
}

pub fn open_release_page(url: Option<&str>) -> Result<(), String> {
    let target = url
        .map(str::trim)
        .filter(|u| u.starts_with(RELEASES_PAGE_URL))
        .unwrap_or(RELEASES_PAGE_URL);

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        Command::new("cmd")
            .args(["/C", "start", "", target])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("打开浏览器失败：{e}"))?;
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg(target)
            .spawn()
            .map_err(|e| format!("打开浏览器失败：{e}"))?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        Command::new("xdg-open")
            .arg(target)
            .spawn()
            .map_err(|e| format!("打开浏览器失败：{e}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn sample_assets() -> Vec<GitHubAsset> {
        vec![
            GitHubAsset {
                name: "FloatNote_0.5.0_x64-setup.exe".into(),
                browser_download_url:
                    "https://github.com/gosleeper/floating-note/releases/download/v0.5.0/FloatNote_0.5.0_x64-setup.exe"
                        .into(),
                size: 3_000_000,
                digest: Some(
                    "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
                        .into(),
                ),
            },
            GitHubAsset {
                name: "FloatNote_0.5.0_x64-portable.exe".into(),
                browser_download_url:
                    "https://github.com/gosleeper/floating-note/releases/download/v0.5.0/FloatNote_0.5.0_x64-portable.exe"
                        .into(),
                size: 9_600_000,
                digest: None,
            },
            GitHubAsset {
                name: "FloatNote_0.5.0_aarch64.dmg".into(),
                browser_download_url:
                    "https://github.com/gosleeper/floating-note/releases/download/v0.5.0/FloatNote_0.5.0_aarch64.dmg"
                        .into(),
                size: 3_600_000,
                digest: None,
            },
            GitHubAsset {
                name: "FloatNote_0.5.0_x64.dmg".into(),
                browser_download_url:
                    "https://github.com/gosleeper/floating-note/releases/download/v0.5.0/FloatNote_0.5.0_x64.dmg"
                        .into(),
                size: 3_800_000,
                digest: None,
            },
        ]
    }

    #[test]
    fn parses_and_compares_semver_strings() {
        assert_eq!(parse_version("v0.4.0"), Some((0, 4, 0)));
        assert_eq!(parse_version("0.5.1-beta.1+build"), Some((0, 5, 1)));
        assert_eq!(parse_version("V1.2"), Some((1, 2, 0)));
        assert_eq!(parse_version("invalid"), None);

        assert!(is_newer_version("0.4.0", "v0.4.1"));
        assert!(is_newer_version("0.4.0", "0.5.0"));
        assert!(is_newer_version("0.9.9", "1.0.0"));
        assert!(!is_newer_version("0.4.0", "v0.4.0"));
        assert!(!is_newer_version("0.4.1", "v0.4.0"));
        assert!(!is_newer_version("0.4.0", "invalid"));
    }

    #[test]
    fn selects_platform_and_install_kind_assets() {
        let assets = sample_assets();
        assert_eq!(
            select_release_asset(&assets, "windows-nsis", "x86_64").map(|a| a.name.as_str()),
            Some("FloatNote_0.5.0_x64-setup.exe")
        );
        assert_eq!(
            select_release_asset(&assets, "windows-portable", "x86_64").map(|a| a.name.as_str()),
            Some("FloatNote_0.5.0_x64-portable.exe")
        );
        assert_eq!(
            select_release_asset(&assets, "macos-dmg", "aarch64").map(|a| a.name.as_str()),
            Some("FloatNote_0.5.0_aarch64.dmg")
        );
        assert_eq!(
            select_release_asset(&assets, "macos-dmg", "x86_64").map(|a| a.name.as_str()),
            Some("FloatNote_0.5.0_x64.dmg")
        );
        assert_eq!(
            select_release_asset(&assets, "unsupported", "x86_64").map(|a| a.name.as_str()),
            None
        );
    }

    #[test]
    fn detects_install_kind_and_validates_digests_and_urls() {
        let dir = tempdir().unwrap();
        let portable_exe = dir.path().join("floatnote.exe");
        fs::write(&portable_exe, b"exe").unwrap();
        if cfg!(target_os = "windows") {
            assert_eq!(detect_install_kind(&portable_exe), "windows-portable");
            fs::write(dir.path().join("uninstall.exe"), b"uninst").unwrap();
            assert_eq!(detect_install_kind(&portable_exe), "windows-nsis");
        } else if cfg!(target_os = "macos") {
            assert_eq!(detect_install_kind(&portable_exe), "macos-dmg");
        }

        assert_eq!(
            parse_sha256_digest(Some(
                "SHA256:0123456789ABCDEF0123456789abcdef0123456789abcdef0123456789abcdef"
            )),
            Some("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".into())
        );
        assert_eq!(parse_sha256_digest(Some("sha256:short")), None);
        assert_eq!(parse_sha256_digest(Some("md5:1234")), None);

        assert!(is_allowed_download_url(
            "https://github.com/gosleeper/floating-note/releases/download/v0.4.0/FloatNote_0.4.0_x64-setup.exe"
        ));
        assert!(is_allowed_download_url(
            "https://objects.githubusercontent.com/github-production-release-asset-2e65be/test.exe"
        ));
        assert!(is_allowed_download_url(
            "https://release-assets.githubusercontent.com/github-production-release-asset/test.exe"
        ));
        assert!(!is_allowed_download_url("https://evil.example.com/payload.exe"));
        assert!(!is_allowed_download_url("http://github.com/gosleeper/floating-note/test.exe"));
    }
}
