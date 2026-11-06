//! Staged updates use the official updater for verification and installation.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter};
use tauri_plugin_updater::{Update, UpdaterExt};

const WIN7_TARGET: &str = "windows-win7-x86_64";

fn updater(app: &AppHandle) -> Result<tauri_plugin_updater::Updater, String> {
    let mut builder = app.updater_builder().timeout(Duration::from_secs(20));
    if super::is_legacy_windows_build() {
        builder = builder.target(WIN7_TARGET);
    }
    builder.build().map_err(|e| e.to_string())
}

fn validate_win7_manifest(raw: &Value, version: &str, url: &str) -> Result<(), String> {
    let entry = raw
        .get("platforms")
        .and_then(|p| p.get(WIN7_TARGET))
        .ok_or("更新源未提供 Win7 兼容安装包")?;
    let expected = format!("GoldPrice_{version}_win7_x64-setup.nsis.zip");
    let valid_url = reqwest::Url::parse(url).is_ok_and(|u| {
        u.scheme() == "https"
            && u.host_str().is_some()
            && u.username().is_empty()
            && u.password().is_none()
            && u.query().is_none()
            && u.fragment().is_none()
            && u.path_segments().and_then(|mut p| p.next_back()) == Some(expected.as_str())
    });
    if entry.get("url").and_then(Value::as_str) != Some(url) || !valid_url {
        return Err("更新包不属于 Win7 兼容通道，已停止更新".into());
    }
    Ok(())
}
fn validate_update(update: &Update) -> Result<(), String> {
    if super::is_legacy_windows_build() {
        if update.target != WIN7_TARGET {
            return Err("更新目标不匹配".into());
        }
        validate_win7_manifest(
            &update.raw_json,
            &update.version,
            update.download_url.as_str(),
        )?;
    }
    Ok(())
}

const MAX_PACKAGE: u64 = 256 * 1024 * 1024;
static PENDING: Mutex<Option<Update>> = Mutex::new(None);
static BUSY: AtomicBool = AtomicBool::new(false);
static CANCEL: AtomicBool = AtomicBool::new(false);
struct Operation;
impl Operation {
    fn begin() -> Result<Self, String> {
        BUSY.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .map_err(|_| "更新任务正在进行，请稍候".to_string())?;
        Ok(Self)
    }
}
impl Drop for Operation {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::SeqCst);
    }
}
#[derive(Serialize, Deserialize)]
struct CachedRelease {
    identifier: String,
    target: String,
    raw: Value,
}
fn emit(app: &AppHandle, status: &str, received: u64, total: Option<u64>, attempt: u8) {
    let _ = app.emit(
        "update-progress",
        json!({"status":status,"received":received,"total":total,"attempt":attempt}),
    );
}
fn cache_dir(app: &AppHandle) -> Result<std::path::PathBuf, String> {
    let base = super::app_data_dir(app)?.join("update-cache");
    Ok(if super::is_legacy_windows_build() {
        base.join("win7")
    } else {
        base
    })
}
fn atomic_write(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path.parent().ok_or("invalid cache path")?;
    fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let mut file = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    file.write_all(bytes).map_err(|e| e.to_string())?;
    file.as_file().sync_all().map_err(|e| e.to_string())?;
    file.persist(path).map_err(|e| e.to_string())?;
    Ok(())
}
fn read_package(app: &AppHandle, update: &Update) -> Result<Vec<u8>, String> {
    let path = cache_dir(app)?.join("package.bin");
    let size = fs::metadata(&path).map_err(|e| e.to_string())?.len();
    if size == 0 || size > MAX_PACKAGE {
        return Err("安装包大小异常，请重新下载".into());
    }
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    update
        .verify(&bytes)
        .map_err(|_| "安装包校验失败，请重新下载".to_string())?;
    Ok(bytes)
}
fn discard_cache(app: &AppHandle) {
    if let Ok(dir) = cache_dir(app) {
        // Fixed cache files only; never remove user data or recurse through app-data.
        let _ = fs::remove_file(dir.join("release.json"));
        let _ = fs::remove_file(dir.join("package.bin"));
    }
}
fn restore(app: &AppHandle) -> Result<Option<Update>, String> {
    let path = cache_dir(app)?.join("release.json");
    if !path.exists() {
        return Ok(None);
    }
    if fs::metadata(&path).map_err(|e| e.to_string())?.len() > 1024 * 1024 {
        return Err("invalid release cache".into());
    }
    let cached: CachedRelease = serde_json::from_slice(&fs::read(path).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    if cached.identifier != app.config().identifier {
        return Err("update identity mismatch".into());
    }
    let updater = updater(app)?;
    let update = updater
        .restore_update(cached.raw)
        .map_err(|e| e.to_string())?;
    if let Some(ref update) = update {
        validate_update(update)?;
        if update.target != cached.target {
            return Err("update target mismatch".into());
        }
        read_package(app, update)?;
    }
    Ok(update)
}
fn result(update: &Update, ready: bool) -> Value {
    json!({"shouldUpdate":true,"ready":ready,"manifest":{"version":update.version,"body":update.body,"date":update.date.and_then(|d|d.format(&time::format_description::well_known::Rfc3339).ok())}})
}
#[tauri::command]
pub async fn check_update(app: AppHandle) -> Result<Value, String> {
    if !app.config().plugins.0.contains_key("updater") {
        return Ok(json!({"shouldUpdate":false,"disabled":true}));
    }
    let _operation = Operation::begin()?;
    match restore(&app) {
        Ok(Some(update)) => {
            let response = result(&update, true);
            *PENDING.lock().map_err(|e| e.to_string())? = Some(update);
            return Ok(response);
        }
        Ok(None) => discard_cache(&app),
        Err(_) => {
            let _ = super::append_client_log_entry(
                &app,
                "warn",
                "updater",
                "cache_rejected",
                "cached update was rejected; checking for a fresh release",
                None,
            );
            discard_cache(&app);
        }
    }
    let update = updater(&app)?
        .check()
        .await
        .map_err(|_| "检查更新失败，请检查网络后重试".to_string())?;
    if let Some(ref update) = update {
        validate_update(update)?;
    }
    let response = update
        .as_ref()
        .map(|u| result(u, false))
        .unwrap_or(json!({"shouldUpdate":false}));
    *PENDING.lock().map_err(|e| e.to_string())? = update;
    Ok(response)
}
#[tauri::command]
pub fn cancel_update() {
    CANCEL.store(true, Ordering::SeqCst);
}
#[tauri::command]
pub async fn stage_update_download(app: AppHandle) -> Result<(), String> {
    let _operation = Operation::begin()?;
    CANCEL.store(false, Ordering::SeqCst);
    let mut update = PENDING
        .lock()
        .map_err(|e| e.to_string())?
        .clone()
        .ok_or("请先检查更新")?;
    validate_update(&update)?;
    if read_package(&app, &update).is_ok() {
        emit(&app, "READY", 0, None, 0);
        return Ok(());
    }
    if update.download_url.scheme() != "https" {
        return Err("更新地址必须使用 HTTPS".into());
    }
    update.timeout = Some(Duration::from_secs(180));
    let outcome = async {
        for attempt in 1..=3 {
            emit(&app,"DOWNLOADING",0,None,attempt);
            let oversized = AtomicBool::new(false);
            let mut received = 0u64;
            let mut last_emit = Instant::now() - Duration::from_secs(1);
            let download = update.download(|chunk, total| {
                received = received.saturating_add(chunk as u64);
                if received > MAX_PACKAGE || total.is_some_and(|n|n > MAX_PACKAGE) { oversized.store(true,Ordering::SeqCst); }
                if last_emit.elapsed() >= Duration::from_millis(120) {
                    emit(&app,"DOWNLOADING",received,total,attempt);
                    last_emit = Instant::now();
                }
            }, ||emit(&app,"VERIFYING",0,None,attempt));
            tokio::pin!(download);
            let bytes = loop {
                tokio::select! {
                    result = &mut download => break result,
                    _ = tokio::time::sleep(Duration::from_millis(100)) => {
                        if CANCEL.load(Ordering::SeqCst) { return Err("下载已取消".to_string()); }
                        if oversized.load(Ordering::SeqCst) { return Err("安装包超过大小限制".to_string()); }
                    }
                }
            };
            match bytes {
                Ok(bytes) => {
                    if bytes.is_empty() || bytes.len() as u64 > MAX_PACKAGE { return Err("安装包大小异常".into()); }
                    let directory = cache_dir(&app)?;
                    // Metadata is committed last: interrupted writes never become a ready update.
                    discard_cache(&app);
                    atomic_write(&directory.join("package.bin"), &bytes)?;
                    let cached = CachedRelease {identifier:app.config().identifier.clone(),target:update.target.clone(),raw:update.raw_json.clone()};
                    atomic_write(&directory.join("release.json"), &serde_json::to_vec(&cached).map_err(|e|e.to_string())?)?;
                    emit(&app,"READY",bytes.len() as u64,Some(bytes.len() as u64),attempt);
                    return Ok(());
                }
                Err(tauri_plugin_updater::Error::Reqwest(_)) if attempt < 3 => {
                    emit(&app,"RETRYING",0,None,attempt);
                    for _ in 0..(attempt * 20) {
                        if CANCEL.load(Ordering::SeqCst) { return Err("下载已取消".into()); }
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                }
                Err(tauri_plugin_updater::Error::Reqwest(_) | tauri_plugin_updater::Error::Network(_)) => return Err("下载失败，请检查网络后重试".into()),
                Err(_) => return Err("更新包校验失败，已停止更新，请重新检查版本".into()),
            }
        }
        Err("下载失败".into())
    }.await;
    if let Err(ref error) = outcome {
        let _ =
            super::append_client_log_entry(&app, "warn", "updater", "download_failed", error, None);
        let _ = app.emit("update-progress", json!({"status":"ERROR","error":error}));
    }
    outcome
}
#[tauri::command]
pub async fn install_update(app: AppHandle) -> Result<(), String> {
    let _operation = Operation::begin()?;
    let update = PENDING
        .lock()
        .map_err(|e| e.to_string())?
        .clone()
        .ok_or("请先检查更新")?;
    validate_update(&update)?;
    let bytes = match read_package(&app, &update) {
        Ok(bytes) => bytes,
        Err(error) => {
            discard_cache(&app);
            let _ = app.emit(
                "update-progress",
                json!({"status":"ERROR","error":error,"needsDownload":true}),
            );
            return Err(error);
        }
    };
    emit(&app, "INSTALLING", 0, None, 0);
    // Official installer re-verifies the signature and retains the app identifier / data directory.
    tauri::async_runtime::spawn_blocking(move || {
        update
            .install(bytes)
            .map_err(|_| "无法启动安装，请重试或稍后安装".to_string())
    })
    .await
    .map_err(|e| e.to_string())??;
    #[cfg(not(windows))]
    app.restart();
    #[cfg(windows)]
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn win7_channel_rejects_mainline_or_unexpected_packages() {
        let version = "2.4.0";
        let url =
            format!("https://downloads.example.com/GoldPrice_{version}_win7_x64-setup.nsis.zip");
        let raw = json!({"platforms":{WIN7_TARGET:{"url":url}}});
        assert!(validate_win7_manifest(&raw, version, &url).is_ok());
        assert!(validate_win7_manifest(
            &json!({"platforms":{"windows-x86_64":{"url":url}}}),
            version,
            &url
        )
        .is_err());
        assert!(validate_win7_manifest(&json!({"url":url}), version, &url).is_err());
        assert!(validate_win7_manifest(&raw, "2.5.0", &url).is_err());
        assert!(validate_win7_manifest(&raw, version, "https://example.invalid/app.exe").is_err());
    }
    #[test]
    fn only_one_update_operation_can_run() {
        let first = Operation::begin().unwrap();
        assert!(Operation::begin().is_err());
        drop(first);
        assert!(Operation::begin().is_ok());
    }
    #[test]
    fn cache_writes_replace_complete_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("package.bin");
        atomic_write(&file, b"first").unwrap();
        atomic_write(&file, b"second").unwrap();
        assert_eq!(fs::read(file).unwrap(), b"second");
    }
}
