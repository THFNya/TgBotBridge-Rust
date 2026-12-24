use crate::config::{AppConfig, Paths};
use crate::i18n::{is_en, tr};
use serde::Deserialize;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const UA: &str = concat!("TgBotBridgeRust/", env!("CARGO_PKG_VERSION"));
const TGWS_REPO: &str = "valnesfjord/tg-ws-proxy-rs";
pub const APP_REPO: &str = "THFNya/TgBotBridge-Rust";
pub const APP_CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Debug, Default)]
pub struct AvailableUpdates {
    pub app_current: String,
    pub app_latest: String,
    pub app_asset_name: String,
    pub app_asset_url: String,
    pub app_release_url: String,
    pub tgws_latest: String,
    pub tgws_current: String,
    pub checked_at: u64,
    pub error: Option<String>,
}

impl AvailableUpdates {
    pub fn app_newer(&self) -> bool {
        version_gt(&self.app_latest, &self.app_current)
    }
    pub fn has_app(&self) -> bool {
        self.app_newer() && !self.app_asset_url.is_empty()
    }
    pub fn has_tgws(&self) -> bool {
        version_gt(&self.tgws_latest, &self.tgws_current)
    }
    pub fn any(&self) -> bool {
        self.has_app() || self.has_tgws()
    }
}

#[derive(Clone, Debug, Default)]
pub struct UpdateStatus {
    pub busy: bool,
    pub title: String,
    pub detail: String,
    pub error: Option<String>,
    pub finished: bool,
    pub restart_required: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateOutcome {
    Components,
    AppRestart,
}

#[derive(Debug, Deserialize)]
struct GhAsset {
    #[serde(default)]
    name: String,
    #[serde(default)]
    browser_download_url: String,
}

#[derive(Debug, Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

fn agent() -> ureq::Agent {
    let mut builder = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(180))
        .timeout_write(Duration::from_secs(30))
        .user_agent(UA);
    if let Ok(connector) = ureq::native_tls::TlsConnector::new() {
        builder = builder.tls_connector(Arc::new(connector));
    }
    builder.build()
}

fn github_api_base() -> String {
    std::env::var("TGBOTBRIDGE_GITHUB_API_BASE")
        .ok()
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "https://api.github.com".to_string())
}

fn gh_release(repo: &str) -> Result<Option<GhRelease>, String> {
    let url = format!("{}/repos/{repo}/releases/latest", github_api_base());
    let resp = match agent()
        .get(&url)
        .set("Accept", "application/vnd.github+json")
        .call()
    {
        Ok(resp) => resp,
        Err(ureq::Error::Status(404, _)) => return Ok(None),
        Err(e) => return Err(format!("GitHub API {repo}: {e}")),
    };
    let text = resp
        .into_string()
        .map_err(|e| format!("GitHub API body: {e}"))?;
    let release = serde_json::from_str(&text).map_err(|e| format!("GitHub API JSON: {e}"))?;
    Ok(Some(release))
}

fn append_error(slot: &mut Option<String>, msg: String) {
    match slot {
        Some(existing) => {
            existing.push_str("; ");
            existing.push_str(&msg);
        }
        None => *slot = Some(msg),
    }
}

fn select_app_asset(assets: &[GhAsset]) -> Option<&GhAsset> {
    let zips: Vec<&GhAsset> = assets
        .iter()
        .filter(|a| {
            let name = a.name.to_ascii_lowercase();
            let url = a.browser_download_url.to_ascii_lowercase();
            !a.browser_download_url.is_empty() && (name.ends_with(".zip") || url.ends_with(".zip"))
        })
        .collect();
    zips.iter()
        .find(|a| a.name.to_ascii_lowercase().contains("tgbotbridge"))
        .copied()
        .or_else(|| zips.first().copied())
}

fn select_tgws_asset(assets: &[GhAsset]) -> Option<&GhAsset> {
    let zips: Vec<&GhAsset> = assets
        .iter()
        .filter(|a| {
            let name = a.name.to_ascii_lowercase();
            name.ends_with(".zip") && name.contains("windows") && a.browser_download_url.len() > 0
        })
        .collect();
    zips.iter()
        .find(|a| a.name.to_ascii_lowercase().contains("x86_64-pc-windows-gnu"))
        .copied()
        .or_else(|| {
            zips.iter()
                .find(|a| a.name.to_ascii_lowercase().contains("x86_64"))
                .copied()
        })
}

pub fn check_updates(paths: &Paths, cfg: &AppConfig) -> AvailableUpdates {
    let mut out = AvailableUpdates {
        app_current: APP_CURRENT_VERSION.to_string(),
        tgws_current: cfg.components.tgws_version.clone(),
        checked_at: now_secs(),
        ..Default::default()
    };
    match gh_release(APP_REPO) {
        Ok(Some(rel)) => {
            out.app_latest = normalize_version(&rel.tag_name);
            out.app_release_url = rel
                .html_url
                .unwrap_or_else(|| format!("https://github.com/{APP_REPO}/releases"));
            if let Some(asset) = select_app_asset(&rel.assets) {
                out.app_asset_name = asset.name.clone();
                out.app_asset_url = asset.browser_download_url.clone();
            }
            if out.app_newer() && out.app_asset_url.is_empty() {
                append_error(
                    &mut out.error,
                    if is_en() {
                        format!(
                            "Release TgBotBridge v{} has no ZIP archive for update",
                            out.app_latest
                        )
                    } else {
                        format!(
                            "В релизе TgBotBridge v{} нет ZIP-архива для обновления",
                            out.app_latest
                        )
                    },
                );
            }
        }
        Ok(None) => {}
        Err(err) => append_error(&mut out.error, err),
    }
    match gh_release(TGWS_REPO) {
        Ok(Some(rel)) => out.tgws_latest = normalize_version(&rel.tag_name),
        Ok(None) => {}
        Err(err) => append_error(&mut out.error, err),
    }
    if paths.tgws_exe().exists() {
        out.tgws_current =
            installed_tgws_version(paths).unwrap_or_else(|| out.tgws_current.clone());
    }
    out
}

fn installed_tgws_version(paths: &Paths) -> Option<String> {
    fs::read_to_string(paths.components_dir().join("tgws.version"))
        .ok()
        .map(|s| normalize_version(s.trim()))
        .filter(|s| !s.is_empty())
}

pub fn apply_updates(
    paths: &Paths,
    cfg: &mut AppConfig,
    status: &Arc<Mutex<UpdateStatus>>,
) -> Result<UpdateOutcome, String> {
    if let Ok(mut st) = status.lock() {
        st.busy = true;
        st.finished = false;
        st.restart_required = false;
        st.error = None;
        st.title = tr("Проверка обновлений", "Checking for updates").into();
        st.detail = tr(
            "Получение информации о релизах...",
            "Fetching release information...",
        )
        .into();
    }

    if let Ok(Some(rel)) = gh_release(APP_REPO) {
        let version = normalize_version(&rel.tag_name);
        if version_gt(&version, APP_CURRENT_VERSION) {
            let asset = select_app_asset(&rel.assets).ok_or_else(|| {
                if is_en() {
                    format!("Release TgBotBridge v{version} has no ZIP archive for update")
                } else {
                    format!("В релизе TgBotBridge v{version} нет ZIP-архива для обновления")
                }
            })?;
            set_status(
                status,
                tr("Загрузка TgBotBridge", "Downloading TgBotBridge"),
                &if is_en() {
                    format!("Version v{version} ({})", asset.name)
                } else {
                    format!("Версия v{version} ({})", asset.name)
                },
            );
            let payload =
                stage_app_update(paths, &version, &asset.browser_download_url, status)?;
            set_status(
                status,
                tr("Подготовка перезапуска", "Preparing restart"),
                &format!("{} v{version}", tr("Версия", "Version")),
            );
            spawn_applier(paths, &payload)?;
            cfg.components.last_update_check = now_secs();
            cfg.save(paths).map_err(|e| format!("save config: {e}"))?;
            if let Ok(mut st) = status.lock() {
                st.busy = false;
                st.finished = true;
                st.restart_required = true;
                st.title = tr("TgBotBridge обновлён", "TgBotBridge updated").into();
                st.detail = format!(
                    "{} v{version}: {}...",
                    tr("Версия", "Version"),
                    tr("перезапуск", "restarting")
                );
            }
            crate::log_line(&format!(
                "TgBotBridge v{version} staged, restarting application"
            ));
            return Ok(UpdateOutcome::AppRestart);
        }
    }

    let release = gh_release(TGWS_REPO)?
        .ok_or_else(|| format!("GitHub release not found for {TGWS_REPO}"))?;
    let version = normalize_version(&release.tag_name);
    let asset = select_tgws_asset(&release.assets).ok_or_else(|| {
        tr(
            "В релизе tg-ws-proxy-rs нет Windows x64 ZIP-архива",
            "Release tg-ws-proxy-rs has no Windows x64 ZIP archive",
        )
        .to_string()
    })?;
    set_status(
        status,
        tr("Загрузка tg-ws-proxy", "Downloading tg-ws-proxy"),
        &format!("{} v{version}", tr("Версия", "Version")),
    );
    update_tgws(paths, &version, &asset.browser_download_url, status)?;

    cfg.components.tgws_version = version;
    cfg.components.last_update_check = now_secs();
    cfg.save(paths).map_err(|e| format!("save config: {e}"))?;

    if let Ok(mut st) = status.lock() {
        st.busy = false;
        st.finished = true;
        st.restart_required = false;
        st.detail = tr("Компонент обновлён", "Component updated").into();
    }
    crate::log_line("tg-ws-proxy-rs updated");
    Ok(UpdateOutcome::Components)
}

fn set_status(status: &Arc<Mutex<UpdateStatus>>, title: &str, detail: &str) {
    if let Ok(mut st) = status.lock() {
        st.title = title.into();
        st.detail = detail.into();
    }
    crate::log_line(&format!("{title}: {detail}"));
}

fn stage_app_update(
    paths: &Paths,
    version: &str,
    url: &str,
    status: &Arc<Mutex<UpdateStatus>>,
) -> Result<PathBuf, String> {
    let base = paths.runtime_root().join("app-update");
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).map_err(|e| format!("create update dir: {e}"))?;
    let zip_path = base.join("release.zip");
    set_status(
        status,
        tr("Загрузка TgBotBridge", "Downloading TgBotBridge"),
        &format!("{} v{version}", tr("Версия", "Version")),
    );
    download(url, &zip_path)?;

    set_status(
        status,
        tr("Распаковка TgBotBridge", "Extracting TgBotBridge"),
        &format!("{} v{version}", tr("Версия", "Version")),
    );
    let extracted = base.join("extracted");
    extract_zip(&zip_path, &extracted)?;
    let root = find_app_root(&extracted).ok_or_else(|| {
        tr(
            "В архиве обновления не найдены TgBotBridge.exe и tg-ws-proxy.exe",
            "TgBotBridge.exe and tg-ws-proxy.exe were not found in the update archive",
        )
        .to_string()
    })?;
    if !file_has_magic(&root.join("TgBotBridge.exe"), b"MZ") {
        return Err(tr(
            "TgBotBridge.exe в архиве обновления повреждён",
            "TgBotBridge.exe in the update archive is corrupted",
        )
        .into());
    }
    if root.join("tg-ws-proxy.exe").exists()
        && !file_has_magic(&root.join("tg-ws-proxy.exe"), b"MZ")
    {
        return Err(tr(
            "tg-ws-proxy.exe в архиве обновления повреждён",
            "tg-ws-proxy.exe in the update archive is corrupted",
        )
        .into());
    }

    let payload = base.join("payload");
    copy_dir_filtered(&root, &payload, &["data"])?;
    let _ = fs::remove_file(&zip_path);
    let _ = fs::remove_dir_all(&extracted);
    Ok(payload)
}

fn extract_zip(zip_path: &Path, dst: &Path) -> Result<(), String> {
    let file = File::open(zip_path).map_err(|e| format!("open archive: {e}"))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| format!("zip: {e}"))?;
    fs::create_dir_all(dst).map_err(|e| format!("create extract dir: {e}"))?;
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("zip entry {i}: {e}"))?;
        let Some(rel) = entry.enclosed_name() else {
            continue;
        };
        if rel.components().any(|c| c.as_os_str() == "__MACOSX") {
            continue;
        }
        let out = dst.join(&rel);
        if entry.is_dir() {
            fs::create_dir_all(&out).map_err(|e| format!("mkdir {}: {e}", out.display()))?;
            continue;
        }
        if let Some(parent) = out.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
        }
        let mut f = File::create(&out).map_err(|e| format!("create {}: {e}", out.display()))?;
        std::io::copy(&mut entry, &mut f).map_err(|e| format!("extract {}: {e}", out.display()))?;
    }
    Ok(())
}

fn find_app_root(dir: &Path) -> Option<PathBuf> {
    if dir.join("TgBotBridge.exe").is_file()
        && (dir.join("tg-ws-proxy.exe").is_file() || dir.join("components.zip").is_file())
    {
        return Some(dir.to_path_buf());
    }
    let entries = fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let Ok(ty) = entry.file_type() else {
            continue;
        };
        if !ty.is_dir() {
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name == "__MACOSX" || name == "data" {
            continue;
        }
        if let Some(found) = find_app_root(&entry.path()) {
            return Some(found);
        }
    }
    None
}

fn file_has_magic(path: &Path, magic: &[u8]) -> bool {
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let mut buf = vec![0u8; magic.len()];
    file.read_exact(&mut buf).is_ok() && buf == magic
}

fn copy_dir_filtered(src: &Path, dst: &Path, skip_top: &[&str]) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| format!("mkdir {}: {e}", dst.display()))?;
    for entry in fs::read_dir(src).map_err(|e| format!("read {}: {e}", src.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name();
        let name_text = name.to_string_lossy();
        if skip_top.iter().any(|s| *s == name_text) {
            continue;
        }
        let ty = entry.file_type().map_err(|e| e.to_string())?;
        let to = dst.join(&name);
        if ty.is_dir() {
            copy_dir_filtered(&entry.path(), &to, &[])?;
        } else if ty.is_file() {
            fs::copy(entry.path(), &to).map_err(|e| format!("copy {}: {e}", to.display()))?;
        }
    }
    Ok(())
}

fn ps_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

fn stable_path(path: &Path) -> String {
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let text = resolved.to_string_lossy().to_string();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        text
    }
}

fn spawn_applier(paths: &Paths, payload: &Path) -> Result<(), String> {
    let runtime = paths.runtime_root();
    fs::create_dir_all(&runtime).map_err(|e| format!("create runtime dir: {e}"))?;
    let runtime_long = stable_path(&runtime);
    let root_long = stable_path(&paths.root);
    let payload_long = stable_path(payload);
    let script_path = PathBuf::from(&runtime_long).join("apply-app-update.ps1");
    let log_path = PathBuf::from(&runtime_long).join("app-update.log");
    let pid = std::process::id();
    let payload_q = ps_quote(&payload_long);
    let dst_q = ps_quote(&root_long);
    let log_q = ps_quote(&log_path.to_string_lossy());
    let script = format!(
        r#"$ErrorActionPreference = 'Stop'
$log = {log_q}
function Write-Log($m) {{
    try {{ Add-Content -LiteralPath $log -Value ("[{{0}}] {{1}}" -f (Get-Date -Format 'yyyy-MM-dd HH:mm:ss'), $m) -Encoding UTF8 }} catch {{}}
}}
$targetPid = {pid}
$src = {payload_q}
$dst = {dst_q}
try {{
    Write-Log "Waiting for TgBotBridge PID $targetPid to exit..."
    for ($i = 0; $i -lt 240; $i++) {{
        if (-not (Get-Process -Id $targetPid -ErrorAction SilentlyContinue)) {{ break }}
        Start-Sleep -Milliseconds 500
    }}
    Start-Sleep -Milliseconds 700
    Write-Log "Applying update from $src to $dst"
    Get-ChildItem -LiteralPath $src -Force | Where-Object {{ $_.Name -ne 'data' }} | ForEach-Object {{
        $target = Join-Path $dst $_.Name
        if ($_.PSIsContainer) {{
            if (Test-Path -LiteralPath $target) {{ Remove-Item -LiteralPath $target -Recurse -Force }}
            Copy-Item -LiteralPath $_.FullName -Destination $target -Recurse -Force
        }} else {{
            Copy-Item -LiteralPath $_.FullName -Destination $target -Force
        }}
    }}
    Start-Process -FilePath (Join-Path $dst 'TgBotBridge.exe') -WorkingDirectory $dst
    Write-Log "Update applied; application restarted."
}} catch {{
    try {{ Write-Log ("ERROR: " + $_.Exception.ToString() + " STACK: " + $_.ScriptStackTrace) }} catch {{}}
}}
Remove-Item -LiteralPath $src -Recurse -Force -ErrorAction SilentlyContinue
Remove-Item -LiteralPath $PSCommandPath -Force -ErrorAction SilentlyContinue
"#,
        log_q = log_q,
        pid = pid,
        payload_q = payload_q,
        dst_q = dst_q,
    );
    let mut script_bytes = Vec::with_capacity(script.len() + 3);
    script_bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    script_bytes.extend_from_slice(script.as_bytes());
    fs::write(&script_path, script_bytes).map_err(|e| format!("write update script: {e}"))?;
    Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-WindowStyle",
            "Hidden",
            "-File",
        ])
        .arg(&script_path)
        .current_dir(&root_long)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("start update script: {e}"))?;
    Ok(())
}

fn update_tgws(
    paths: &Paths,
    version: &str,
    url: &str,
    status: &Arc<Mutex<UpdateStatus>>,
) -> Result<(), String> {
    let temp_dir = paths.runtime_root().join("update-tmp");
    let _ = fs::remove_dir_all(&temp_dir);
    fs::create_dir_all(&temp_dir).map_err(|e| e.to_string())?;
    let zip_path = temp_dir.join("tgws.zip");
    download(url, &zip_path)?;

    set_status(
        status,
        tr("Распаковка tg-ws-proxy", "Extracting tg-ws-proxy"),
        &format!("{} v{version}", tr("Версия", "Version")),
    );
    let mut archive = zip::ZipArchive::new(File::open(&zip_path).map_err(|e| e.to_string())?)
        .map_err(|e| format!("zip: {e}"))?;
    let mut extracted = None;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
        let name = entry.name().replace('\\', "/");
        let base = name.rsplit('/').next().unwrap_or("");
        if !base.eq_ignore_ascii_case("tg-ws-proxy.exe") {
            continue;
        }
        let out = temp_dir.join("tg-ws-proxy.exe");
        let mut f = File::create(&out).map_err(|e| e.to_string())?;
        std::io::copy(&mut entry, &mut f).map_err(|e| e.to_string())?;
        extracted = Some(out);
        break;
    }
    let extracted = extracted.ok_or_else(|| {
        tr(
            "В архиве tg-ws-proxy-rs не найден tg-ws-proxy.exe",
            "tg-ws-proxy.exe not found in the tg-ws-proxy-rs archive",
        )
        .to_string()
    })?;
    if !file_has_magic(&extracted, b"MZ") {
        return Err(tr(
            "tg-ws-proxy.exe в архиве повреждён",
            "tg-ws-proxy.exe in the archive is corrupted",
        )
        .into());
    }
    fs::create_dir_all(paths.components_dir()).map_err(|e| e.to_string())?;
    let dst = paths.tgws_exe();
    if dst.exists() {
        let _ = fs::remove_file(&dst);
    }
    fs::copy(&extracted, &dst)
        .map_err(|e| format!("replace {}: {e}", dst.display()))?;
    fs::write(
        paths.components_dir().join("tgws.version"),
        format!("{version}\n"),
    )
    .map_err(|e| e.to_string())?;
    let _ = fs::remove_dir_all(&temp_dir);
    Ok(())
}

fn download(url: &str, dest: &Path) -> Result<(), String> {
    let resp = agent()
        .get(url)
        .call()
        .map_err(|e| format!("download {url}: {e}"))?;
    let mut reader = resp.into_reader();
    let mut file = File::create(dest).map_err(|e| format!("create {}: {e}", dest.display()))?;
    std::io::copy(&mut reader, &mut file).map_err(|e| format!("write {}: {e}", dest.display()))?;
    file.flush().map_err(|e| e.to_string())?;
    Ok(())
}

pub fn normalize_version(v: &str) -> String {
    v.trim().trim_start_matches('v').trim().to_string()
}

pub fn version_gt(a: &str, b: &str) -> bool {
    let a = normalize_version(a);
    let b = normalize_version(b);
    if a.is_empty() || b.is_empty() {
        return false;
    }
    let pa = parse_version(&a);
    let pb = parse_version(&b);
    for i in 0..pa.len().max(pb.len()) {
        let x = *pa.get(i).unwrap_or(&0);
        let y = *pb.get(i).unwrap_or(&0);
        if x != y {
            return x > y;
        }
    }
    false
}

fn parse_version(v: &str) -> Vec<u64> {
    v.split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse::<u64>().ok())
        .collect()
}

pub fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_version_compare() {
        assert!(version_gt("v2.0.1", "2.0.0"));
        assert!(!version_gt("2.0.0", "2.0.0"));
        assert!(version_gt("2.10.0", "2.9.9"));
    }

    #[test]
    fn asset_selection_prefers_tgbotbridge_zip() {
        let assets = vec![
            GhAsset {
                name: "notes.txt".into(),
                browser_download_url: "https://example/notes.txt".into(),
            },
            GhAsset {
                name: "source.zip".into(),
                browser_download_url: "https://example/source.zip".into(),
            },
            GhAsset {
                name: "TgBotBridge-Rust-2.0.1.zip".into(),
                browser_download_url: "https://example/TgBotBridge-Rust-2.0.1.zip".into(),
            },
        ];
        let chosen = select_app_asset(&assets).unwrap();
        assert_eq!(chosen.name, "TgBotBridge-Rust-2.0.1.zip");
    }

    #[test]
    fn select_tgws_windows_zip() {
        let assets = vec![
            GhAsset {
                name: "tg-ws-proxy-aarch64-apple-darwin.tar.gz".into(),
                browser_download_url: "https://example/mac".into(),
            },
            GhAsset {
                name: "tg-ws-proxy-x86_64-pc-windows-gnu.zip".into(),
                browser_download_url: "https://example/win.zip".into(),
            },
            GhAsset {
                name: "tg-ws-proxy-i686-win7-windows-msvc.zip".into(),
                browser_download_url: "https://example/win32.zip".into(),
            },
        ];
        let chosen = select_tgws_asset(&assets).unwrap();
        assert_eq!(chosen.name, "tg-ws-proxy-x86_64-pc-windows-gnu.zip");
    }

    #[test]
    fn find_nested_app_root_and_skip_data() {
        let base = std::env::temp_dir().join(format!(
            "tgbotbridge-rust-update-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        let root = base.join("TgBotBridge-Rust-2.0.1").join("App");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("TgBotBridge.exe"), b"MZtest").unwrap();
        fs::write(root.join("tg-ws-proxy.exe"), b"MZtest").unwrap();
        fs::create_dir_all(root.join("data")).unwrap();
        fs::write(root.join("data").join("config.json"), b"secret").unwrap();
        assert_eq!(find_app_root(&base).unwrap(), root);
        let out = base.join("payload");
        copy_dir_filtered(&root, &out, &["data"]).unwrap();
        assert!(out.join("TgBotBridge.exe").exists());
        assert!(out.join("tg-ws-proxy.exe").exists());
        assert!(!out.join("data").exists());
        let _ = fs::remove_dir_all(&base);
    }
}
