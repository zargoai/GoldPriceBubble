use serde::{Deserialize, Serialize};
use std::{collections::VecDeque, fs, io::Write, sync::Mutex};
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rule {
    market: String,
    direction: String,
    target: f64,
    enabled: bool,
    #[serde(default)]
    triggered_at: Option<u64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Notice {
    market: String,
    direction: String,
    target: f64,
    value: f64,
    at: u64,
    dark: bool,
    test: bool,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Document {
    rules: Vec<Rule>,
    history: Vec<Notice>,
}

#[derive(Default)]
struct Inner {
    document: Option<Document>,
    queue: VecDeque<Notice>,
}

#[derive(Default)]
pub struct AlertState(Mutex<Inner>);

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn supported() -> Result<(), String> {
    if cfg!(all(windows, not(target_vendor = "win7"))) {
        Ok(())
    } else {
        Err("价格提醒暂仅支持 Windows 10/11".into())
    }
}

fn valid_market(market: &str) -> bool {
    matches!(market, "cny" | "usd")
}

fn validate_rule(rule: &Rule) -> Result<(), String> {
    if !valid_market(&rule.market)
        || !matches!(rule.direction.as_str(), "above" | "below")
        || !rule.target.is_finite()
        || rule.target <= 0.0
        || rule.target > 1_000_000_000.0
    {
        return Err("请设置有效的币种、提醒方向和目标价格".into());
    }
    Ok(())
}

fn load(app: &AppHandle, inner: &mut Inner) -> Result<Document, String> {
    if let Some(document) = &inner.document {
        return Ok(document.clone());
    }
    let path = super::app_data_dir(app)?.join("price-alerts.json");
    let document: Document = if path.exists() {
        let bytes = fs::read(&path).map_err(|e| e.to_string())?;
        serde_json::from_slice(&bytes).map_err(|_| "价格提醒文件损坏，原文件已保留".to_string())?
    } else {
        Document::default()
    };
    if document.rules.len() > 2 || document.history.len() > 50 {
        return Err("价格提醒数据超出限制，原文件已保留".into());
    }
    for (index, rule) in document.rules.iter().enumerate() {
        validate_rule(rule)?;
        if document.rules[..index]
            .iter()
            .any(|r| r.market == rule.market)
        {
            return Err("价格提醒数据存在重复币种，原文件已保留".into());
        }
    }
    inner.document = Some(document.clone());
    Ok(document)
}

fn save(app: &AppHandle, inner: &mut Inner, document: Document) -> Result<(), String> {
    let dir = super::app_data_dir(app)?;
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join("price-alerts.json");
    let write = |target: &std::path::Path, bytes: &[u8]| -> Result<(), String> {
        let mut file = tempfile::NamedTempFile::new_in(&dir).map_err(|e| e.to_string())?;
        file.write_all(bytes).map_err(|e| e.to_string())?;
        file.as_file().sync_all().map_err(|e| e.to_string())?;
        file.persist(target).map_err(|e| e.to_string())?;
        Ok(())
    };
    if path.exists() {
        write(
            &dir.join("price-alerts.previous.json"),
            &fs::read(&path).map_err(|e| e.to_string())?,
        )?;
    }
    write(
        &path,
        &serde_json::to_vec_pretty(&document).map_err(|e| e.to_string())?,
    )?;
    inner.document = Some(document);
    Ok(())
}

pub fn clear(app: &AppHandle) -> Result<(), String> {
    let state = app.state::<AlertState>();
    let mut inner = state.0.lock().map_err(|_| "价格提醒数据锁不可用")?;
    save(app, &mut inner, Document::default())?;
    inner.queue.clear();
    if let Some(window) = app.get_webview_window("price-alert") {
        hide_popup(&window)?;
    }
    Ok(())
}

#[tauri::command]
pub async fn price_alert_load(
    app: AppHandle,
    state: State<'_, AlertState>,
) -> Result<Document, String> {
    supported()?;
    let mut inner = state.0.lock().map_err(|_| "价格提醒数据锁不可用")?;
    load(&app, &mut inner)
}

#[tauri::command]
pub async fn price_alert_save(
    app: AppHandle,
    state: State<'_, AlertState>,
    mut rule: Rule,
) -> Result<Document, String> {
    supported()?;
    validate_rule(&rule)?;
    rule.triggered_at = None;
    let mut inner = state.0.lock().map_err(|_| "价格提醒数据锁不可用")?;
    let mut document = load(&app, &mut inner)?;
    document.rules.retain(|r| r.market != rule.market);
    document.rules.push(rule);
    save(&app, &mut inner, document.clone())?;
    Ok(document)
}

#[tauri::command]
pub async fn price_alert_delete(
    app: AppHandle,
    state: State<'_, AlertState>,
    market: String,
) -> Result<Document, String> {
    supported()?;
    let mut inner = state.0.lock().map_err(|_| "价格提醒数据锁不可用")?;
    let mut document = load(&app, &mut inner)?;
    document.rules.retain(|r| r.market != market);
    save(&app, &mut inner, document.clone())?;
    Ok(document)
}

#[derive(Deserialize)]
pub struct Quote {
    market: String,
    value: f64,
    ts: u64,
}

fn evaluate(document: &mut Document, quotes: &[Quote], now: u64, dark: bool) -> Vec<Notice> {
    let mut notices = Vec::new();
    for rule in &mut document.rules {
        if !rule.enabled || rule.triggered_at.is_some() {
            continue;
        }
        let Some(quote) = quotes.iter().find(|q| {
            q.market == rule.market
                && q.value.is_finite()
                && q.value > 0.0
                && q.ts <= now.saturating_add(2000)
                && now.saturating_sub(q.ts) <= 15000
        }) else {
            continue;
        };
        if (rule.direction == "above" && quote.value >= rule.target)
            || (rule.direction == "below" && quote.value <= rule.target)
        {
            rule.enabled = false;
            rule.triggered_at = Some(now);
            notices.push(Notice {
                market: rule.market.clone(),
                direction: rule.direction.clone(),
                target: rule.target,
                value: quote.value,
                at: now,
                dark,
                test: false,
            });
        }
    }
    for notice in &notices {
        document.history.insert(0, notice.clone());
    }
    document.history.truncate(50);
    notices
}

#[tauri::command]
pub async fn price_alert_evaluate(
    app: AppHandle,
    state: State<'_, AlertState>,
    quotes: Vec<Quote>,
    dark: bool,
) -> Result<Option<Document>, String> {
    supported()?;
    if quotes.len() > 2 {
        return Err("价格提醒只接受 CNY、USD 两组行情".into());
    }
    let changed = {
        let mut inner = state.0.lock().map_err(|_| "价格提醒数据锁不可用")?;
        let mut document = load(&app, &mut inner)?;
        let notices = evaluate(&mut document, &quotes, now_ms(), dark);
        if notices.is_empty() {
            return Ok(None);
        }
        // Persist before displaying: a restart must not retrigger a completed rule.
        save(&app, &mut inner, document.clone())?;
        inner.queue.extend(notices);
        document
    };
    if let Err(error) = show_popup(&app) {
        let _ = super::append_client_log_entry(
            &app,
            "error",
            "price_alert",
            "popup_failed",
            &error,
            None,
        );
    }
    let _ = super::append_client_log_entry(
        &app,
        "info",
        "price_alert",
        "triggered",
        "price alert triggered and saved",
        None,
    );
    Ok(Some(changed))
}

#[derive(Serialize)]
pub struct Popup {
    notice: Option<Notice>,
    remaining: usize,
}

#[tauri::command]
pub async fn price_alert_current(state: State<'_, AlertState>) -> Result<Popup, String> {
    let inner = state.0.lock().map_err(|_| "价格提醒数据锁不可用")?;
    Ok(Popup {
        notice: inner.queue.front().cloned(),
        remaining: inner.queue.len().saturating_sub(1),
    })
}

fn show_popup(app: &AppHandle) -> Result<(), String> {
    let window = if let Some(window) = app.get_webview_window("price-alert") {
        window
    } else {
        let builder = WebviewWindowBuilder::new(
            app,
            "price-alert",
            WebviewUrl::App("price-alert.html".into()),
        )
        .title("GoldPrice 价格提醒")
        .inner_size(360.0, 206.0)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        .skip_taskbar(true)
        .always_on_top(true)
        .focused(false)
        .visible(false);
        // WebViews sharing a profile must use identical browser environment options.
        #[cfg(windows)]
        let builder = if let Some(args) = app
            .config()
            .app
            .windows
            .iter()
            .find(|config| config.label == "manager")
            .and_then(|config| config.additional_browser_args.as_deref())
        {
            builder.additional_browser_args(args)
        } else {
            builder
        };
        builder.build().map_err(|e| e.to_string())?
    };
    // Primary monitor is stable even when the manager is hidden on another monitor.
    let monitor = window
        .primary_monitor()
        .map_err(|e| e.to_string())?
        .ok_or("未找到显示器")?;
    let work = monitor.work_area();
    let scale = monitor.scale_factor();
    let width = (360.0 * scale).min(f64::from(work.size.width.saturating_sub(16)));
    let height = (206.0 * scale).min(f64::from(work.size.height.saturating_sub(16)));
    let position = tauri::PhysicalPosition::new(
        work.position.x + work.size.width as i32 - width as i32 - (12.0 * scale) as i32,
        work.position.y + work.size.height as i32 - height as i32 - (12.0 * scale) as i32,
    );
    // Move onto the target monitor before applying its physical size (mixed DPI).
    window.set_position(position).map_err(|e| e.to_string())?;
    window
        .set_size(tauri::PhysicalSize::new(width as u32, height as u32))
        .map_err(|e| e.to_string())?;
    window.set_position(position).map_err(|e| e.to_string())?;
    #[cfg(windows)]
    unsafe {
        use windows::Win32::UI::WindowsAndMessaging::*;
        let raw = window.hwnd().map_err(|e| e.to_string())?;
        let hwnd = windows::Win32::Foundation::HWND(raw.0 as isize);
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        SetWindowLongW(
            hwnd,
            GWL_EXSTYLE,
            (ex | WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0) as i32,
        );
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
    #[cfg(not(windows))]
    window.show().map_err(|e| e.to_string())?;
    window
        .emit("price-alert-changed", ())
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn price_alert_dismiss(
    app: AppHandle,
    state: State<'_, AlertState>,
) -> Result<(), String> {
    let empty = {
        let mut inner = state.0.lock().map_err(|_| "价格提醒数据锁不可用")?;
        inner.queue.pop_front();
        inner.queue.is_empty()
    };
    if empty {
        if let Some(window) = app.get_webview_window("price-alert") {
            hide_popup(&window)?;
        }
    } else {
        show_popup(&app)?;
    }
    Ok(())
}

fn hide_popup(window: &tauri::WebviewWindow) -> Result<(), String> {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};
        let raw = window.hwnd().map_err(|e| e.to_string())?;
        // Showing with SW_SHOWNOACTIVATE bypasses Tao's cached visibility flag.
        // Always hide the actual HWND as well, otherwise a transparent input surface remains.
        let _ = ShowWindow(windows::Win32::Foundation::HWND(raw.0 as isize), SW_HIDE);
    }
    window.hide().map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn price_alert_test(
    app: AppHandle,
    state: State<'_, AlertState>,
    market: String,
    dark: bool,
) -> Result<(), String> {
    supported()?;
    if !valid_market(&market) {
        return Err("币种无效".into());
    }
    {
        let mut inner = state.0.lock().map_err(|_| "价格提醒数据锁不可用")?;
        if inner.queue.len() >= 4 {
            return Err("请先关闭已有提醒".into());
        }
        inner.queue.push_back(Notice {
            market,
            direction: "above".into(),
            target: 0.0,
            value: 0.0,
            at: now_ms(),
            dark,
            test: true,
        });
    }
    show_popup(&app)
}

#[tauri::command]
pub async fn price_alert_open_chart(app: AppHandle, market: String) -> Result<(), String> {
    if !valid_market(&market) {
        return Err("币种无效".into());
    }
    super::open_manager(app.clone()).await?;
    app.emit_to("manager", "price-alert-open-chart", market)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn rule(market: &str, direction: &str, target: f64) -> Rule {
        Rule {
            market: market.into(),
            direction: direction.into(),
            target,
            enabled: true,
            triggered_at: None,
        }
    }
    #[test]
    fn jumps_over_target_and_triggers_only_once_even_after_reload() {
        let mut doc = Document {
            rules: vec![rule("cny", "above", 880.0)],
            ..Default::default()
        };
        let quotes = [Quote {
            market: "cny".into(),
            value: 881.0,
            ts: 10000,
        }];
        assert_eq!(evaluate(&mut doc, &quotes, 10000, false).len(), 1);
        let mut restored: Document =
            serde_json::from_slice(&serde_json::to_vec(&doc).unwrap()).unwrap();
        assert!(evaluate(&mut restored, &quotes, 10001, false).is_empty());
        assert_eq!(restored.history.len(), 1);
    }
    #[test]
    fn independent_markets_ignore_stale_invalid_and_wrong_quotes() {
        let mut doc = Document {
            rules: vec![rule("cny", "above", 880.0), rule("usd", "below", 3000.0)],
            ..Default::default()
        };
        let quotes = [
            Quote {
                market: "cny".into(),
                value: 900.0,
                ts: 1000,
            },
            Quote {
                market: "usd".into(),
                value: 0.0,
                ts: 20000,
            },
        ];
        assert!(evaluate(&mut doc, &quotes, 20000, false).is_empty());
        let quotes = [Quote {
            market: "usd".into(),
            value: 3000.0,
            ts: 20000,
        }];
        assert_eq!(evaluate(&mut doc, &quotes, 20000, false).len(), 1);
        assert!(doc.rules[0].enabled);
        doc.rules[0].enabled = false;
        assert!(evaluate(
            &mut doc,
            &[Quote {
                market: "cny".into(),
                value: 900.0,
                ts: 20000
            }],
            20000,
            false
        )
        .is_empty());
    }
    #[test]
    fn invalid_targets_are_rejected() {
        for target in [0.0, -1.0, f64::NAN, f64::INFINITY, 1e12] {
            assert!(validate_rule(&rule("cny", "above", target)).is_err());
        }
        assert!(validate_rule(&rule("eur", "above", 1.0)).is_err());
    }
}
