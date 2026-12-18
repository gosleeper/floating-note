use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const RELEASES_LATEST_API: &str =
    "https://api.github.com/repos/gosleeper/floating-note/releases/latest";
pub const RELEASES_LATEST_WEB: &str =
    "https://github.com/gosleeper/floating-note/releases/latest";
pub const RELEASES_EXPANDED_ASSETS_BASE: &str =
    "https://github.com/gosleeper/floating-note/releases/expanded_assets";
pub const RELEASES_PAGE_URL: &str = "https://github.com/gosleeper/floating-note/releases";
pub const DOWNLOAD_HREF_PREFIX: &str = "/gosleeper/floating-note/releases/download/";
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

#[derive(Debug, Deserialize)]
struct GitHubWebLatestRelease {
    tag_name: String,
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

fn is_valid_release_tag(tag: &str) -> bool {
    !tag.is_empty()
        && !tag.contains('/')
        && !tag.contains('\\')
        && !tag.contains("..")
        && !tag.chars().any(char::is_whitespace)
}

fn extract_download_href(block: &str) -> Option<&str> {
    let mut rest = block;
    while let Some(pos) = rest.find(DOWNLOAD_HREF_PREFIX) {
        let before = &rest[..pos];
        let quote = if before.ends_with("href=\"") {
            Some('"')
        } else if before.ends_with("href='") {
            Some('\'')
        } else {
            None
        };
        let candidate = &rest[pos..];
        if let Some(q) = quote {
            if let Some(end) = candidate.find(q) {
                return Some(&candidate[..end]);
            }
        }
        rest = &rest[pos + DOWNLOAD_HREF_PREFIX.len()..];
    }
    None
}

fn extract_sha256_digest_from_block(block: &str) -> Option<String> {
    let lower = block.to_ascii_lowercase();
    let mut rest = lower.as_str();
    while let Some(pos) = rest.find("sha256:") {
        let after = &rest[pos + "sha256:".len()..];
        let bytes = after.as_bytes();
        if bytes.len() >= 64
            && bytes[..64].iter().all(|b| b.is_ascii_hexdigit())
            && !bytes.get(64).is_some_and(|b| b.is_ascii_hexdigit())
        {
            return Some(format!("sha256:{}", &after[..64]));
        }
        rest = after;
    }
    None
}

pub fn parse_expanded_assets_html(html: &str) -> Vec<GitHubAsset> {
    let mut assets = Vec::new();
    let mut seen_names = HashSet::new();

    for chunk in html.split("<li").skip(1) {
        let block = chunk.split("</li>").next().unwrap_or(chunk);
        let Some(raw_href) = extract_download_href(block) else {
            continue;
        };
        let clean_href = raw_href.split(['?', '#']).next().unwrap_or("");
        let Some(name) = clean_href
            .rsplit('/')
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        if !seen_names.insert(name.to_string()) {
            continue;
        }
        let digest = extract_sha256_digest_from_block(block);
        assets.push(GitHubAsset {
            name: name.to_string(),
            browser_download_url: format!("https://github.com{clean_href}"),
            size: 0,
            digest,
        });
    }

    assets
}

fn decode_basic_html_entities(input: &str) -> String {
    input
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

pub fn parse_release_notes_html(html: &str) -> String {
    let Some(marker_pos) = html.find(r#"data-test-selector="body-content""#) else {
        return String::new();
    };
    let Some(open_end_rel) = html[marker_pos..].find('>') else {
        return String::new();
    };
    let inner_start = marker_pos + open_end_rel + 1;

    let bytes = html.as_bytes();
    let mut i = inner_start;
    let mut depth: usize = 1;
    let mut inner_end: Option<usize> = None;

    while i < bytes.len() {
        let Some(lt_rel) = html[i..].find('<') else {
            break;
        };
        let lt = i + lt_rel;
        let rest = &html[lt..];
        let Some(gt_rel) = rest.find('>') else {
            break;
        };
        let tag_str = &rest[1..gt_rel];
        let trimmed = tag_str.trim();
        let lower = trimmed.to_ascii_lowercase();

        if lower.starts_with("div")
            && (lower.len() == 3 || lower.as_bytes()[3].is_ascii_whitespace())
            && !lower.ends_with('/')
        {
            depth += 1;
        } else if lower.starts_with("/div")
            && (lower.len() == 4 || lower.as_bytes()[4].is_ascii_whitespace())
        {
            depth -= 1;
            if depth == 0 {
                inner_end = Some(lt);
                break;
            }
        }
        i = lt + gt_rel + 1;
    }

    let Some(inner_end) = inner_end else {
        return String::new();
    };
    let inner = &html[inner_start..inner_end];

    let mut raw = String::with_capacity(inner.len());
    let mut pos = 0;
    while pos < inner.len() {
        if let Some(lt_rel) = inner[pos..].find('<') {
            let text_chunk = &inner[pos..pos + lt_rel];
            append_collapsed_html_text(&mut raw, text_chunk);
            let lt = pos + lt_rel;
            let Some(gt_rel) = inner[lt..].find('>') else {
                break;
            };
            let tag_inner = inner[lt + 1..lt + gt_rel].trim();
            let tag_name = tag_inner
                .split(|c: char| c.is_ascii_whitespace() || c == '/')
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            let is_closing = tag_inner.starts_with('/');
            let closing_name = if is_closing {
                tag_inner[1..]
                    .trim_start()
                    .split(|c: char| c.is_ascii_whitespace() || c == '/')
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase()
            } else {
                String::new()
            };

            if !is_closing && tag_name == "li" {
                if !raw.is_empty() && !raw.ends_with('\n') {
                    raw.push('\n');
                }
                if !raw.ends_with("• ") {
                    raw.push_str("• ");
                }
            } else if (!is_closing && tag_name == "br")
                || (is_closing
                    && matches!(
                        closing_name.as_str(),
                        "li" | "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "tr"
                    ))
            {
                raw.push('\n');
            }
            pos = lt + gt_rel + 1;
        } else {
            append_collapsed_html_text(&mut raw, &inner[pos..]);
            break;
        }
    }

    let decoded = decode_basic_html_entities(&raw);
    let mut lines: Vec<String> = Vec::new();
    let mut prev_blank = false;
    for line in decoded.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            if !lines.is_empty() && !prev_blank {
                lines.push(String::new());
                prev_blank = true;
            }
        } else {
            lines.push(trimmed.to_string());
            prev_blank = false;
        }
    }
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    lines.join("\n")
}

fn append_collapsed_html_text(out: &mut String, text: &str) {
    let mut in_ws = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !in_ws {
                if !out.is_empty() && !out.ends_with('\n') && !out.ends_with(' ') {
                    out.push(' ');
                }
                in_ws = true;
            }
        } else {
            out.push(ch);
            in_ws = false;
        }
    }
}

fn build_update_info(
    tag_name: String,
    release_name: String,
    release_notes: String,
    release_url: String,
    published_at: Option<String>,
    assets: &[GitHubAsset],
) -> UpdateInfo {
    let latest_version = normalize_version_label(&tag_name);
    let has_update = is_newer_version(CURRENT_VERSION, &tag_name);
    let exe_path = env::current_exe().unwrap_or_default();
    let install_kind = detect_install_kind(&exe_path).to_string();
    let asset = select_release_asset(assets, &install_kind, env::consts::ARCH);
    let asset_url = asset
        .map(|a| a.browser_download_url.clone())
        .filter(|u| is_allowed_download_url(u));
    let asset_sha256 = asset.and_then(|a| parse_sha256_digest(a.digest.as_deref()));
    let can_online_update = has_update && asset_url.is_some() && install_kind != "unsupported";

    UpdateInfo {
        current_version: CURRENT_VERSION.to_string(),
        latest_version: if latest_version.is_empty() {
            tag_name.clone()
        } else {
            latest_version
        },
        tag_name,
        has_update,
        release_name,
        release_notes,
        release_url: if release_url.starts_with(RELEASES_PAGE_URL) {
            release_url
        } else {
            RELEASES_PAGE_URL.to_string()
        },
        published_at,
        asset_name: asset.map(|a| a.name.clone()),
        asset_url,
        asset_size: asset.map(|a| a.size).filter(|&s| s > 0),
        asset_sha256,
        install_kind,
        can_online_update,
        checked_at: now_unix_secs(),
    }
}

fn build_http_client(timeout_secs: u64) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .map_err(|e| format!("初始化网络客户端失败：{e}"))
}

async fn check_for_update_via_api(client: &reqwest::Client) -> Result<UpdateInfo, String> {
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

    Ok(build_update_info(
        release.tag_name,
        release.name.unwrap_or_default(),
        release.body.unwrap_or_default(),
        release.html_url,
        release.published_at,
        &release.assets,
    ))
}

async fn check_for_update_via_web(client: &reqwest::Client) -> Result<UpdateInfo, String> {
    let response = client
        .get(RELEASES_LATEST_WEB)
        .header("User-Agent", format!("FloatNote/{CURRENT_VERSION}"))
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|e| format!("连接 GitHub 网页失败：{e}"))?;

    if !response.status().is_success() {
        return Err(format!(
            "无法获取最新版本信息（HTTP {}）",
            response.status()
        ));
    }

    let latest = response
        .json::<GitHubWebLatestRelease>()
        .await
        .map_err(|e| format!("解析网页更新信息失败：{e}"))?;

    if !is_valid_release_tag(&latest.tag_name) {
        return Err("网页通道返回了无效的版本标签".into());
    }

    let tag_name = latest.tag_name;
    let has_update = is_newer_version(CURRENT_VERSION, &tag_name);
    let assets = if has_update {
        let assets_url = format!("{RELEASES_EXPANDED_ASSETS_BASE}/{tag_name}");
        let assets_response = client
            .get(&assets_url)
            .header("User-Agent", format!("FloatNote/{CURRENT_VERSION}"))
            .send()
            .await
            .map_err(|e| format!("获取发布资产列表失败：{e}"))?;

        if !assets_response.status().is_success() {
            return Err(format!(
                "无法获取发布资产列表（HTTP {}）",
                assets_response.status()
            ));
        }

        let html = assets_response
            .text()
            .await
            .map_err(|e| format!("读取发布资产列表失败：{e}"))?;
        parse_expanded_assets_html(&html)
    } else {
        Vec::new()
    };

    let release_name = format!("FloatNote {tag_name}");
    let release_url = format!("{RELEASES_PAGE_URL}/tag/{tag_name}");
    let release_notes = match client
        .get(&release_url)
        .header("User-Agent", format!("FloatNote/{CURRENT_VERSION}"))
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => resp
            .text()
            .await
            .map(|html| parse_release_notes_html(&html))
            .unwrap_or_default(),
        _ => String::new(),
    };

    Ok(build_update_info(
        tag_name,
        release_name,
        release_notes,
        release_url,
        None,
        &assets,
    ))
}

pub async fn check_for_update() -> Result<UpdateInfo, String> {
    let client = build_http_client(15)?;
    match check_for_update_via_api(&client).await {
        Ok(info) => Ok(info),
        Err(api_err) => match check_for_update_via_web(&client).await {
            Ok(info) => Ok(info),
            Err(web_err) => Err(format!(
                "检查更新失败（API：{api_err}；网页降级：{web_err}）"
            )),
        },
    }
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

pub fn windows_update_script() -> &'static str {
    r#"param(
  [int]$OldPid,
  [string]$DownloadedPath,
  [string]$TargetPath,
  [string]$Mode
)
$ErrorActionPreference = 'Stop'
$logPath = Join-Path $PSScriptRoot 'apply-update.log'

function Write-UpdateLog {
  param([string]$Message)
  try {
    $ts = (Get-Date).ToString('yyyy-MM-dd HH:mm:ss.fff')
    Add-Content -LiteralPath $logPath -Value "[$ts] $Message" -Encoding UTF8 -ErrorAction SilentlyContinue
  } catch {}
}

try {
  Write-UpdateLog "Start update: OldPid=$OldPid Mode=$Mode DownloadedPath=$DownloadedPath TargetPath=$TargetPath"
  for ($i = 0; $i -lt 120; $i++) {
    if (-not (Get-Process -Id $OldPid -ErrorAction SilentlyContinue)) { break }
    Start-Sleep -Milliseconds 250
  }
  Start-Sleep -Milliseconds 300

  if ($Mode -eq 'windows-portable') {
    $staged = "$TargetPath.new"
    $backup = "$TargetPath.old"
    $lastError = $null

    if (Test-Path -LiteralPath $staged) {
      Remove-Item -LiteralPath $staged -Force -ErrorAction SilentlyContinue
    }
    if (Test-Path -LiteralPath $backup) {
      Remove-Item -LiteralPath $backup -Force -ErrorAction SilentlyContinue
    }

    $copied = $false
    for ($i = 0; $i -lt 10; $i++) {
      try {
        Copy-Item -LiteralPath $DownloadedPath -Destination $staged -Force
        $copied = $true
        Write-UpdateLog "Staged update to $staged on attempt $($i + 1)"
        break
      } catch {
        $lastError = $_.Exception.Message
        Write-UpdateLog "Stage copy attempt $($i + 1) failed: $lastError"
        if (Test-Path -LiteralPath $staged) {
          Remove-Item -LiteralPath $staged -Force -ErrorAction SilentlyContinue
        }
        Start-Sleep -Milliseconds 250
      }
    }

    if (-not $copied) {
      Write-UpdateLog "Failed to stage update from $DownloadedPath to $staged ($lastError)"
      if (Test-Path -LiteralPath $staged) {
        Remove-Item -LiteralPath $staged -Force -ErrorAction SilentlyContinue
      }
      if (Test-Path -LiteralPath $TargetPath) {
        Write-UpdateLog "Restarting existing app after staging failure: $TargetPath"
        Start-Process -FilePath $TargetPath -WorkingDirectory (Split-Path -Parent $TargetPath) -ErrorAction SilentlyContinue
      }
      throw "Failed to stage update to ${staged}: $lastError"
    }

    $replaced = $false
    for ($i = 0; $i -lt 20; $i++) {
      try {
        if (Test-Path -LiteralPath $TargetPath) {
          Move-Item -LiteralPath $TargetPath -Destination $backup -Force
        }
        Move-Item -LiteralPath $staged -Destination $TargetPath -Force
        $replaced = $true
        Write-UpdateLog "Replaced $TargetPath on attempt $($i + 1)"
        break
      } catch {
        $lastError = $_.Exception.Message
        Write-UpdateLog "Replace attempt $($i + 1) failed: $lastError"
        if (-not (Test-Path -LiteralPath $TargetPath) -and (Test-Path -LiteralPath $backup)) {
          Move-Item -LiteralPath $backup -Destination $TargetPath -Force -ErrorAction SilentlyContinue
        }
        Start-Sleep -Milliseconds 250
      }
    }

    if (-not $replaced) {
      Write-UpdateLog "Failed to replace $TargetPath after retries; rolling back ($lastError)"
      if (-not (Test-Path -LiteralPath $TargetPath) -and (Test-Path -LiteralPath $backup)) {
        Move-Item -LiteralPath $backup -Destination $TargetPath -Force -ErrorAction SilentlyContinue
      }
      if (Test-Path -LiteralPath $staged) {
        Remove-Item -LiteralPath $staged -Force -ErrorAction SilentlyContinue
      }
      if (Test-Path -LiteralPath $TargetPath) {
        Write-UpdateLog "Restarting rolled-back app: $TargetPath"
        Start-Process -FilePath $TargetPath -WorkingDirectory (Split-Path -Parent $TargetPath) -ErrorAction SilentlyContinue
      }
      throw "Failed to replace ${TargetPath}: $lastError"
    }

    Write-UpdateLog "Launching updated app: $TargetPath"
    Start-Process -FilePath $TargetPath -WorkingDirectory (Split-Path -Parent $TargetPath)
    Start-Sleep -Milliseconds 800
    Remove-Item -LiteralPath $backup -Force -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $DownloadedPath -Force -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $staged -Force -ErrorAction SilentlyContinue
    Write-UpdateLog "Update completed and cleanup finished"
  } else {
    Write-UpdateLog "Launching installer: $DownloadedPath"
    Start-Process -FilePath $DownloadedPath
  }
} catch {
  Write-UpdateLog "Update failed: $($_.Exception.Message)"
  throw
}
"#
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

    fs::write(&script_path, windows_update_script())
        .map_err(|e| format!("写入更新脚本失败：{e}"))?;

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

    #[test]
    fn parses_expanded_assets_html_and_builds_web_update_info() {
        let dmg_sha = "0123456789ABCDEF0123456789abcdef0123456789abcdef0123456789abcdef";
        let portable_sha = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let setup_sha = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

        let html = format!(
            r#"
            <div class="Box">
              <a href="/gosleeper/floating-note/releases/download/v0.5.0/ignored-outside-li.exe">ignored</a>
              <ul>
                <li class="Box-row">
                  <a href="/gosleeper/floating-note/releases/download/v0.5.0/FloatNote_0.5.0_aarch64.dmg" rel="nofollow">
                    FloatNote_0.5.0_aarch64.dmg
                  </a>
                  <span>sha256:01234567…</span>
                  <clipboard-copy value="sha256:{dmg_sha}"></clipboard-copy>
                </li>
                <li class="Box-row">
                  <a href="/gosleeper/floating-note/releases/download/v0.5.0/FloatNote_0.5.0_x64-portable.exe?download=1">
                    FloatNote_0.5.0_x64-portable.exe
                  </a>
                  <span>sha256:{portable_sha}</span>
                </li>
                <li class="Box-row">
                  <a href="/gosleeper/floating-note/releases/download/v0.5.0/FloatNote_0.5.0_x64-setup.exe">
                    FloatNote_0.5.0_x64-setup.exe
                  </a>
                  <span>sha256:{setup_sha}</span>
                </li>
                <li class="Box-row">
                  <a href="/gosleeper/floating-note/releases/download/v0.5.0/FloatNote_0.5.0_x64-setup.exe">
                    duplicate should be skipped
                  </a>
                  <span>sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc</span>
                </li>
                <li class="Box-row">
                  <a href="/gosleeper/floating-note/releases/download/v0.5.0/FloatNote_0.5.0_x64.dmg">
                    FloatNote_0.5.0_x64.dmg
                  </a>
                  <span>no digest here</span>
                </li>
                <li class="Box-row">
                  <a href="/gosleeper/floating-note/releases/download/v0.5.0/">empty</a>
                </li>
                <li class="Box-row">
                  <a href="/gosleeper/floating-note/archive/refs/tags/v0.5.0.zip">Source code (zip)</a>
                </li>
              </ul>
            </div>
            "#
        );

        let assets = parse_expanded_assets_html(&html);
        assert_eq!(assets.len(), 4);

        assert_eq!(assets[0].name, "FloatNote_0.5.0_aarch64.dmg");
        assert_eq!(
            assets[0].browser_download_url,
            "https://github.com/gosleeper/floating-note/releases/download/v0.5.0/FloatNote_0.5.0_aarch64.dmg"
        );
        assert_eq!(assets[0].size, 0);
        assert_eq!(
            assets[0].digest.as_deref(),
            Some("sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")
        );

        assert_eq!(assets[1].name, "FloatNote_0.5.0_x64-portable.exe");
        assert_eq!(
            assets[1].browser_download_url,
            "https://github.com/gosleeper/floating-note/releases/download/v0.5.0/FloatNote_0.5.0_x64-portable.exe"
        );
        assert_eq!(assets[1].size, 0);
        assert_eq!(
            assets[1].digest.as_deref(),
            Some("sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
        );

        assert_eq!(assets[2].name, "FloatNote_0.5.0_x64-setup.exe");
        assert_eq!(
            assets[2].browser_download_url,
            "https://github.com/gosleeper/floating-note/releases/download/v0.5.0/FloatNote_0.5.0_x64-setup.exe"
        );
        assert_eq!(assets[2].size, 0);
        assert_eq!(
            assets[2].digest.as_deref(),
            Some("sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb")
        );

        assert_eq!(assets[3].name, "FloatNote_0.5.0_x64.dmg");
        assert_eq!(
            assets[3].browser_download_url,
            "https://github.com/gosleeper/floating-note/releases/download/v0.5.0/FloatNote_0.5.0_x64.dmg"
        );
        assert_eq!(assets[3].size, 0);
        assert_eq!(assets[3].digest, None);

        for asset in &assets {
            assert!(is_allowed_download_url(&asset.browser_download_url));
        }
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

        let web_info = build_update_info(
            "v9.9.9".into(),
            "FloatNote v9.9.9".into(),
            String::new(),
            format!("{RELEASES_PAGE_URL}/tag/v9.9.9"),
            None,
            &assets,
        );
        assert!(web_info.has_update);
        assert_eq!(web_info.asset_size, None);
        assert_eq!(web_info.release_name, "FloatNote v9.9.9");
        assert_eq!(web_info.release_notes, "");
        assert_eq!(web_info.release_url, format!("{RELEASES_PAGE_URL}/tag/v9.9.9"));

        assert!(is_valid_release_tag("v0.5.0"));
        assert!(!is_valid_release_tag(""));
        assert!(!is_valid_release_tag("v0.5.0/extra"));
        assert!(!is_valid_release_tag("v0.5.0\\extra"));
        assert!(!is_valid_release_tag(".."));
        assert!(!is_valid_release_tag("v0.5.0 beta"));
    }

    #[test]
    fn windows_update_script_stages_on_same_volume_logs_and_recovers() {
        let script = windows_update_script();

        // Stages downloaded binary to same volume via Copy-Item instead of cross-volume Move-Item.
        assert!(script.contains(r#"$staged = "$TargetPath.new""#));
        assert!(script.contains(r#"$backup = "$TargetPath.old""#));
        assert!(script.contains("Copy-Item -LiteralPath $DownloadedPath -Destination $staged -Force"));
        assert!(script.contains("Move-Item -LiteralPath $staged -Destination $TargetPath -Force"));
        assert!(
            !script.contains("Move-Item -LiteralPath $DownloadedPath -Destination $TargetPath"),
            "must not move directly from $DownloadedPath to $TargetPath across volumes"
        );

        // Logs progress/errors to apply-update.log next to the script.
        assert!(script.contains("apply-update.log"));
        assert!(script.contains("$PSScriptRoot"));
        assert!(script.contains("-Encoding UTF8"));

        // Restarts with target working directory and cleans up temporary files.
        assert!(script.contains(
            "Start-Process -FilePath $TargetPath -WorkingDirectory (Split-Path -Parent $TargetPath)"
        ));
        assert!(script.contains("Remove-Item -LiteralPath $backup -Force -ErrorAction SilentlyContinue"));
        assert!(
            script.contains("Remove-Item -LiteralPath $DownloadedPath -Force -ErrorAction SilentlyContinue")
        );
        assert!(script.contains("Remove-Item -LiteralPath $staged -Force -ErrorAction SilentlyContinue"));

        // Rolls back and relaunches the previous app on failure.
        assert!(script.contains("Move-Item -LiteralPath $backup -Destination $TargetPath -Force -ErrorAction SilentlyContinue"));
        assert!(script.contains("Restarting rolled-back app"));
        assert!(script.contains("Restarting existing app after staging failure"));
    }

    #[test]
    fn parses_release_notes_from_github_tag_html() {
        let html = r#"
        <html>
          <body>
            <div class="Box-body">
              <div data-pjax="true" data-test-selector="body-content" data-view-component="true" class="markdown-body my-3">
                <div class="markdown-heading">
                  <h3 class="heading-element">更新内容 &amp; 修复</h3>
                </div>
                <ul>
                  <li>
                    <strong>跨盘符更新</strong>：支持 <code>C:</code> &lt;-&gt; <code>E:</code> 便携版替换
                  </li>
                  <li>
                    查看 <a href="https://github.com/gosleeper/floating-note">FloatNote&#39;s Repo</a><br />支持免限流降级
                  </li>
                </ul>
                <p>感谢使用&nbsp;&quot;FloatNote&quot;</p>
              </div>
              <div class="footer">ignored outside body-content</div>
            </div>
          </body>
        </html>
        "#;

        let notes = parse_release_notes_html(html);
        assert_eq!(
            notes,
            "更新内容 & 修复\n• 跨盘符更新：支持 C: <-> E: 便携版替换\n• 查看 FloatNote's Repo\n支持免限流降级\n感谢使用 \"FloatNote\""
        );
        assert!(!notes.contains("ignored outside body-content"));

        assert_eq!(
            parse_release_notes_html("<html><body><div>no release notes here</div></body></html>"),
            ""
        );
    }
}
