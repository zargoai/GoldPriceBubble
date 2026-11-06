#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Mutex, OnceLock,
};
use tauri::{
    menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
};
use tauri::{AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, WebviewWindow as Window};

mod ai;
mod ai_research;
mod desktop_state;
#[allow(dead_code)]
mod model;
mod price_alerts;
mod startup;
mod taskbar_bridge;
mod updates;
#[cfg(all(windows, any(target_vendor = "win7", test)))]
mod win7_bubble_bitmap;
#[cfg(all(windows, any(target_vendor = "win7", test)))]
mod win7_loader;
#[cfg(all(windows, any(target_vendor = "win7", test)))]
mod win7_surface;

#[cfg(not(all(windows, target_vendor = "win7")))]
mod taskbar_host;
#[cfg(all(windows, target_vendor = "win7"))]
#[path = "taskbar_host_win7.rs"]
mod taskbar_host;
use taskbar_host::{
    PriceDisplayMode, StatusCallback, TaskbarDisplayPayload, TaskbarDisplayStatus, TaskbarHost,
};

const CLIENT_LOG_MAX_BYTES: usize = 10 * 1024 * 1024;
const CLIENT_LOG_EXPORT_BYTES: usize = 1024 * 1024;
static RUNTIME_METADATA: OnceLock<serde_json::Value> = OnceLock::new();
static SESSION_STATE_PATH: OnceLock<PathBuf> = OnceLock::new();
static LAST_MANAGER_DPI_FIX_MS: AtomicU64 = AtomicU64::new(0);
static MANAGER_SURFACE_REVISION: AtomicU64 = AtomicU64::new(0);

#[derive(serde::Serialize, serde::Deserialize)]
struct ClientIdentity {
    install_id: String,
    legacy_client_id: Option<String>,
    created_at: String,
}

#[derive(serde::Serialize, serde::Deserialize, Clone)]
struct SessionStateRecord {
    session_id: String,
    status: String,
    started_at: String,
    last_heartbeat_at: String,
    exit_at: Option<String>,
    exit_reason: Option<String>,
    app_version: String,
}

// ========== 状态管理 ==========
struct AppState {
    bubble_visible: Mutex<bool>,
    bubble_ready: Mutex<bool>,
    auto_start_enabled: Mutex<bool>,
}

// ========== Tauri Commands ==========

#[tauri::command]
async fn quit_app(app: AppHandle) {
    request_app_exit(&app, "quit_app_command");
}

#[cfg(target_os = "windows")]
fn fix_window_dpi(window: &Window) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOZORDER,
    };

    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    let previous = LAST_MANAGER_DPI_FIX_MS.swap(now_ms, Ordering::Relaxed);
    if now_ms.saturating_sub(previous) < 400 {
        return;
    }
    if let (Ok(hwnd), Ok(size)) = (window.hwnd(), window.outer_size()) {
        unsafe {
            let _ = SetWindowPos(
                HWND(hwnd.0 as isize),
                HWND(0),
                0,
                0,
                size.width as i32,
                size.height as i32,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn fix_window_dpi(_window: &Window) {}

fn sync_manager_bounds(app: &AppHandle) -> Result<(), String> {
    let window = app
        .get_webview_window("manager")
        .ok_or("manager unavailable")?;
    if window.is_minimized().unwrap_or(false) {
        return Ok(());
    }
    let size = window.inner_size().map_err(|e| e.to_string())?;
    if size.width == 0 || size.height == 0 {
        return Ok(());
    }
    let webview: &tauri::Webview = window.as_ref();
    let actual = webview.size().map_err(|e| e.to_string())?;
    if actual != size {
        webview
            .set_bounds(tauri::Rect {
                position: PhysicalPosition::new(0, 0).into(),
                size: size.into(),
            })
            .map_err(|e| e.to_string())?;
        let _ = append_client_log_entry(
            app,
            "warn",
            "window",
            "manager_surface_repaired",
            "webview bounds synchronized to window client area",
            Some(
                serde_json::json!({"windowWidth":size.width,"windowHeight":size.height,
                "webviewWidth":actual.width,"webviewHeight":actual.height}),
            ),
        );
    }
    Ok(())
}

#[cfg(all(windows, target_vendor = "win7"))]
fn update_legacy_manager_region(window: &Window) {
    use windows::Win32::{
        Foundation::{HWND, RECT},
        Graphics::Gdi::{
            CreateRectRgn, CreateRoundRectRgn, DeleteObject, EqualRgn, GetWindowRgn, SetWindowRgn,
            HRGN,
        },
        UI::WindowsAndMessaging::{GetWindowRect, IsIconic, IsZoomed},
    };
    let Ok(handle) = window.hwnd() else { return };
    unsafe {
        let hwnd = HWND(handle.0 as isize);
        if IsIconic(hwnd).as_bool() {
            return;
        }
        if IsZoomed(hwnd).as_bool() {
            let current = CreateRectRgn(0, 0, 0, 0);
            if current.0 != 0 {
                if GetWindowRgn(hwnd, current).0 != 0 {
                    SetWindowRgn(hwnd, HRGN(0), true);
                }
                let _ = DeleteObject(current);
            }
            return;
        }
        let mut rect = RECT::default();
        if GetWindowRect(hwnd, &mut rect).is_err() {
            return;
        }
        let diameter = (24.0 * window.scale_factor().unwrap_or(1.0)).round() as i32;
        let region = CreateRoundRectRgn(
            0,
            0,
            rect.right - rect.left + 1,
            rect.bottom - rect.top + 1,
            diameter,
            diameter,
        );
        let current = CreateRectRgn(0, 0, 0, 0);
        if current.0 != 0 {
            let unchanged =
                GetWindowRgn(hwnd, current).0 != 0 && EqualRgn(current, region).as_bool();
            let _ = DeleteObject(current);
            if unchanged {
                let _ = DeleteObject(region);
                return;
            }
        }
        // Windows owns the region after success; release it only on failure.
        if region.0 != 0 && SetWindowRgn(hwnd, region, true) == 0 {
            let _ = DeleteObject(region);
        }
    }
}

fn schedule_manager_surface_sync(app: AppHandle) {
    let revision = MANAGER_SURFACE_REVISION.fetch_add(1, Ordering::Relaxed) + 1;
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        if MANAGER_SURFACE_REVISION.load(Ordering::Relaxed) == revision {
            if let Err(error) = sync_manager_bounds(&app) {
                let _ = append_client_log_entry(
                    &app,
                    "warn",
                    "window",
                    "manager_surface_sync_failed",
                    &error,
                    None,
                );
            }
        }
    });
}

#[tauri::command]
async fn sync_manager_surface(app: AppHandle, window: Window, theme: String) -> Result<(), String> {
    if window.label() != "manager" {
        return Err("manager window required".into());
    }
    let color = match theme.as_str() {
        "dark" => tauri::window::Color(28, 28, 28, 255),
        "light" => tauri::window::Color(245, 247, 250, 255),
        _ => return Err("invalid theme".into()),
    };
    window
        .set_background_color(Some(color))
        .map_err(|e| e.to_string())?;
    sync_manager_bounds(&app)
}

#[tauri::command]
async fn fix_manager_dpi(app: AppHandle) -> Result<(), String> {
    if let Some(window) = app.get_webview_window("manager") {
        fix_window_dpi(&window);
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct ManagerWindowFit {
    width: f64,
    height: f64,
    min_width: f64,
    min_height: f64,
}

fn calculate_manager_window_fit(work_width: f64, work_height: f64) -> ManagerWindowFit {
    const TARGET_WIDTH: f64 = 1200.0;
    const TARGET_HEIGHT: f64 = 800.0;
    const PREFERRED_MIN_WIDTH: f64 = 800.0;
    const PREFERRED_MIN_HEIGHT: f64 = 560.0;

    let work_width = work_width.max(1.0).floor();
    let work_height = work_height.max(1.0).floor();
    let compact = work_width < 1366.0 || work_height < 800.0;
    let available_width = if compact {
        (work_width - 48.0).max(1.0)
    } else {
        work_width
    };
    let available_height = if compact {
        (work_height - 48.0).max(1.0)
    } else {
        work_height
    };
    ManagerWindowFit {
        width: TARGET_WIDTH
            .min(if compact {
                (work_width * 0.88).floor().min(available_width)
            } else {
                available_width
            })
            .max(PREFERRED_MIN_WIDTH.min(available_width)),
        height: TARGET_HEIGHT
            .min(if compact {
                (work_height * 0.9).floor().min(available_height)
            } else {
                available_height
            })
            .max(PREFERRED_MIN_HEIGHT.min(available_height)),
        min_width: PREFERRED_MIN_WIDTH.min(available_width),
        min_height: PREFERRED_MIN_HEIGHT.min(available_height),
    }
}

#[cfg(target_os = "windows")]
fn manager_work_area(window: &Window) -> Result<(i32, i32, u32, u32), String> {
    use std::mem::size_of;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    };

    let hwnd = window.hwnd().map_err(|e| e.to_string())?;
    unsafe {
        let monitor = MonitorFromWindow(HWND(hwnd.0 as isize), MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(monitor, &mut info).as_bool() {
            return Err("GetMonitorInfoW failed".to_string());
        }
        let width = (info.rcWork.right - info.rcWork.left).max(1) as u32;
        let height = (info.rcWork.bottom - info.rcWork.top).max(1) as u32;
        Ok((info.rcWork.left, info.rcWork.top, width, height))
    }
}

fn clamp_window_position_to_work_area(
    x: i32,
    y: i32,
    window_width: u32,
    window_height: u32,
    work_left: i32,
    work_top: i32,
    work_width: u32,
    work_height: u32,
) -> (i32, i32) {
    let left = i64::from(work_left);
    let top = i64::from(work_top);
    let max_x = (left + i64::from(work_width) - i64::from(window_width)).max(left);
    let max_y = (top + i64::from(work_height) - i64::from(window_height)).max(top);
    (
        i64::from(x).clamp(left, max_x) as i32,
        i64::from(y).clamp(top, max_y) as i32,
    )
}

fn constrain_bubble_to_work_area(window: &Window) -> Result<(), String> {
    let position = window.outer_position().map_err(|e| e.to_string())?;
    let size = window.outer_size().map_err(|e| e.to_string())?;

    #[cfg(target_os = "windows")]
    let (work_left, work_top, work_width, work_height) = manager_work_area(window)?;
    #[cfg(not(target_os = "windows"))]
    let (work_left, work_top, work_width, work_height) = {
        let monitor = window
            .current_monitor()
            .map_err(|e| e.to_string())?
            .or_else(|| window.primary_monitor().ok().flatten())
            .ok_or_else(|| "no monitor available".to_string())?;
        (
            monitor.position().x,
            monitor.position().y,
            monitor.size().width,
            monitor.size().height,
        )
    };

    let (x, y) = clamp_window_position_to_work_area(
        position.x,
        position.y,
        size.width,
        size.height,
        work_left,
        work_top,
        work_width,
        work_height,
    );
    if x != position.x || y != position.y {
        window
            .set_position(PhysicalPosition::new(x, y))
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
async fn fit_manager_window(app: AppHandle) -> Result<(), String> {
    if let Some(window) = app.get_webview_window("manager") {
        if window.is_maximized().unwrap_or(false) {
            fix_window_dpi(&window);
            return Ok(());
        }

        #[cfg(target_os = "windows")]
        let (work_left, work_top, work_physical_width, work_physical_height) =
            manager_work_area(&window)?;
        #[cfg(not(target_os = "windows"))]
        let (work_left, work_top, work_physical_width, work_physical_height) = {
            let monitor = window
                .current_monitor()
                .map_err(|e| e.to_string())?
                .or_else(|| window.primary_monitor().ok().flatten())
                .ok_or_else(|| "no monitor available".to_string())?;
            (
                monitor.position().x,
                monitor.position().y,
                monitor.size().width,
                monitor.size().height,
            )
        };

        let scale = window.scale_factor().unwrap_or(1.0).max(0.1);
        let fit = calculate_manager_window_fit(
            work_physical_width as f64 / scale,
            work_physical_height as f64 / scale,
        );
        window
            .set_min_size(Some(LogicalSize::new(fit.min_width, fit.min_height)))
            .map_err(|e| e.to_string())?;
        let current = window.inner_size().map_err(|e| e.to_string())?;
        let width =
            (current.width as f64 / scale).clamp(fit.min_width, work_physical_width as f64 / scale);
        let height = (current.height as f64 / scale)
            .clamp(fit.min_height, work_physical_height as f64 / scale);
        window
            .set_size(LogicalSize::new(width, height))
            .map_err(|e| e.to_string())?;

        let position = window.outer_position().map_err(|e| e.to_string())?;
        let size = window.outer_size().map_err(|e| e.to_string())?;
        let (x, y) = clamp_window_position_to_work_area(
            position.x,
            position.y,
            size.width,
            size.height,
            work_left,
            work_top,
            work_physical_width,
            work_physical_height,
        );
        window
            .set_position(PhysicalPosition::new(x, y))
            .map_err(|e| e.to_string())?;
        fix_window_dpi(&window);
    }
    Ok(())
}

#[cfg(test)]
mod manager_window_fit_tests {
    use super::{calculate_manager_window_fit, ManagerWindowFit};

    #[test]
    fn keeps_preferred_size_when_work_area_is_large_enough() {
        assert_eq!(
            calculate_manager_window_fit(1920.0, 1040.0),
            ManagerWindowFit {
                width: 1200.0,
                height: 800.0,
                min_width: 800.0,
                min_height: 560.0,
            }
        );
    }

    #[test]
    fn uses_each_available_axis_without_aspect_ratio_gaps() {
        assert_eq!(
            calculate_manager_window_fit(1280.0, 680.0),
            ManagerWindowFit {
                width: 1126.0,
                height: 612.0,
                min_width: 800.0,
                min_height: 560.0,
            }
        );
    }

    #[test]
    fn never_exceeds_a_small_work_area() {
        assert_eq!(
            calculate_manager_window_fit(800.0, 450.0),
            ManagerWindowFit {
                width: 752.0,
                height: 402.0,
                min_width: 752.0,
                min_height: 402.0,
            }
        );
    }

    #[test]
    fn fits_a_4k_work_area_at_200_percent_scaling() {
        assert_eq!(
            calculate_manager_window_fit(3840.0 / 2.0, 2080.0 / 2.0),
            ManagerWindowFit {
                width: 1200.0,
                height: 800.0,
                min_width: 800.0,
                min_height: 560.0,
            }
        );
    }
}

#[cfg(test)]
mod bubble_position_tests {
    use super::clamp_window_position_to_work_area;

    #[test]
    fn keeps_bubble_below_a_top_taskbar() {
        assert_eq!(
            clamp_window_position_to_work_area(420, -80, 220, 120, 0, 48, 1920, 1032),
            (420, 48)
        );
    }

    #[test]
    fn keeps_bubble_above_a_bottom_taskbar() {
        assert_eq!(
            clamp_window_position_to_work_area(1720, 1040, 220, 120, 0, 0, 1920, 1040),
            (1700, 920)
        );
    }

    #[test]
    fn supports_negative_secondary_monitor_coordinates() {
        assert_eq!(
            clamp_window_position_to_work_area(-2100, 300, 220, 120, -1920, 0, 1920, 1040),
            (-1920, 300)
        );
    }
}

#[tauri::command]
async fn open_manager(app: AppHandle) -> Result<(), String> {
    if let Some(window) = app.get_webview_window("manager") {
        window.unminimize().map_err(|e| e.to_string())?;
        window.show().map_err(|e| e.to_string())?;
        if let Err(error) = fit_manager_window(app.clone()).await {
            let _ =
                append_client_log_entry(&app, "warn", "window", "manager_fit_failed", &error, None);
        }
        window.set_focus().map_err(|e| e.to_string())?;
        fix_window_dpi(&window);
        let app_after_show = app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(120)).await;
            let _ = fit_manager_window(app_after_show.clone()).await;
            if let Some(win) = app_after_show.get_webview_window("manager") {
                fix_window_dpi(&win);
            }
        });
    }
    Ok(())
}

#[tauri::command]
async fn hide_bubble(app: AppHandle) -> Result<(), String> {
    app.state::<TaskbarHost>().set_user_visible(false);
    synchronize_price_display(&app)?;
    Ok(())
}

#[tauri::command]
async fn show_bubble(app: AppHandle) -> Result<(), String> {
    *app.state::<AppState>().bubble_ready.lock().unwrap() = true;
    app.state::<TaskbarHost>().set_user_visible(true);
    synchronize_price_display(&app)?;
    Ok(())
}

#[tauri::command]
async fn sync_bubble_surface(
    window: Window,
    minimal: bool,
    opacity: u8,
    width: Option<u32>,
    height: Option<u32>,
    radius: Option<u32>,
) -> Result<(), String> {
    if window.label() != "bubble" {
        return Err("bubble window required".into());
    }
    if !(20..=100).contains(&opacity) {
        return Err("bubble opacity out of range".into());
    }
    #[cfg(all(windows, target_vendor = "win7"))]
    {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let target = window.clone();
        window
            .run_on_main_thread(move || {
                let _ = tx.send(win7_surface::sync_bubble_surface(
                    &target, minimal, opacity, width, height, radius,
                ));
            })
            .map_err(|error| error.to_string())?;
        return rx.await.map_err(|error| error.to_string())?;
    }
    #[cfg(not(all(windows, target_vendor = "win7")))]
    {
        let _ = (minimal, width, height, radius);
        Ok(())
    }
}

#[tauri::command]
async fn paint_bubble_bitmap(
    window: Window,
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    opacity: u8,
) -> Result<(), String> {
    if window.label() != "bubble" || !(20..=100).contains(&opacity) {
        return Err("invalid bubble bitmap request".into());
    }
    #[cfg(all(windows, target_vendor = "win7"))]
    {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let target = window.clone();
        window
            .run_on_main_thread(move || {
                let _ = tx.send(win7_bubble_bitmap::paint(
                    &target, width, height, &pixels, opacity,
                ));
            })
            .map_err(|e| e.to_string())?;
        return rx.await.map_err(|e| e.to_string())?;
    }
    #[cfg(not(all(windows, target_vendor = "win7")))]
    {
        let _ = (width, height, pixels);
        Err("legacy bubble bitmap unavailable".into())
    }
}

#[tauri::command]
async fn set_price_display_mode(app: AppHandle, mode: String) -> Result<(), String> {
    let mode = PriceDisplayMode::parse(&mode)?;
    let app_for_mode = app.clone();
    app.run_on_main_thread(move || {
        if mode == PriceDisplayMode::Taskbar {
            if let Some(window) = app_for_mode.get_webview_window("bubble") {
                let _ = hide_bubble_passively(&window);
            }
        }
        app_for_mode.state::<TaskbarHost>().set_mode(mode);
        let _ = synchronize_price_display(&app_for_mode);
    })
    .map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
async fn update_taskbar_display(
    app: AppHandle,
    payload: TaskbarDisplayPayload,
) -> Result<(), String> {
    app.state::<TaskbarHost>().update(payload);
    Ok(())
}

#[tauri::command]
async fn get_taskbar_display_status(app: AppHandle) -> Result<TaskbarDisplayStatus, String> {
    Ok(app.state::<TaskbarHost>().status())
}

#[tauri::command]
async fn resize_bubble(
    app: AppHandle,
    font_size: i32,
    rows: i32,
    pnl_rows: Option<i32>,
    content_width: Option<i32>,
    content_height: Option<i32>,
    dpi_scale: Option<f64>,
) -> Result<(), String> {
    if let Some(window) = app.get_webview_window("bubble") {
        let base_font_size = 12.0;
        let font_size_f = font_size as f64;
        let font_ratio = font_size_f / base_font_size;

        let scale = dpi_scale.unwrap_or_else(|| window.scale_factor().unwrap_or(1.0));

        // 宽度：前端 offsetWidth（解除约束后的自然宽度）+ buffer 防高DPI舍入裁边
        let side_buffer = 4.0;
        let width = if let Some(w) = content_width {
            w as f64 + side_buffer
        } else {
            let base_width = 220.0;
            let width_per_font = 8.0;
            base_width + (font_size_f - base_font_size) * width_per_font
        };

        let bottom_buffer = 4.0;
        let total_height = if let Some(dom_h) = content_height {
            dom_h as f64 + bottom_buffer
        } else {
            // Fallback：公式估算
            let header_height = 36.0;
            let padding_vertical = 24.0;
            let line_height = 18.0 * font_ratio;
            let line_spacing = 2.0;
            let has_pnl = pnl_rows.unwrap_or(0) > 0;
            let separator_height = if has_pnl { 11.0 } else { 0.0 };
            let valid_rows = rows.max(1);
            let c_height =
                (line_height + line_spacing) * valid_rows as f64 - line_spacing + separator_height;
            header_height + padding_vertical + c_height + 20.0
        };

        // 获取屏幕可用高度，留出任务栏空间
        let max_height = if let Ok(Some(monitor)) = window.current_monitor() {
            let logical_height = monitor.size().height as f64 / scale;
            (logical_height * 0.80).floor()
        } else {
            800.0
        };

        // 高度范围：60px ~ min(屏幕80%, 1000px)
        let height = total_height.ceil().max(60.0).min(max_height.min(1000.0));

        window
            .set_size(LogicalSize::new(width, height))
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
async fn open_devtools(app: AppHandle, label: String) -> Result<(), String> {
    if let Some(window) = app.get_webview_window(&label) {
        window.open_devtools();
    }
    Ok(())
}

#[tauri::command]
async fn set_bubble_size(app: AppHandle, width: f64, height: f64) -> Result<(), String> {
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
        return Err("invalid bubble size".into());
    }
    if let Some(window) = app.get_webview_window("bubble") {
        #[cfg(windows)]
        let (left, top, max_w, max_h) = manager_work_area(&window)?;
        #[cfg(not(windows))]
        let (left, top, max_w, max_h) = {
            let monitor = window
                .current_monitor()
                .map_err(|e| e.to_string())?
                .or_else(|| window.primary_monitor().ok().flatten())
                .ok_or("no monitor")?;
            let work = monitor.work_area();
            (
                work.position.x,
                work.position.y,
                work.size.width,
                work.size.height,
            )
        };
        let size = tauri::PhysicalSize::new(
            (width.ceil() as u32).min(max_w),
            (height.ceil() as u32).min(max_h),
        );
        let original = window.outer_position().map_err(|e| e.to_string())?;
        let (x, y) = clamp_window_position_to_work_area(
            original.x,
            original.y,
            size.width,
            size.height,
            left,
            top,
            max_w,
            max_h,
        );
        let (tx, rx) = tokio::sync::oneshot::channel();
        let target = window.clone();
        window
            .run_on_main_thread(move || {
                // Size and position change together, so monitor selection cannot jump mid-resize.
                #[cfg(windows)]
                let result = (|| {
                    use windows::Win32::{
                        Foundation::HWND,
                        UI::WindowsAndMessaging::{
                            SetWindowPos, SWP_NOACTIVATE, SWP_NOOWNERZORDER, SWP_NOZORDER,
                        },
                    };
                    let hwnd = target.hwnd().map_err(|e| e.to_string())?;
                    unsafe {
                        SetWindowPos(
                            HWND(hwnd.0 as isize),
                            HWND(0),
                            x,
                            y,
                            size.width as i32,
                            size.height as i32,
                            SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER,
                        )
                        .map_err(|e| e.to_string())
                    }
                })();
                #[cfg(not(windows))]
                let result = target
                    .set_size(size)
                    .map_err(|e| e.to_string())
                    .and_then(|_| {
                        target
                            .set_position(PhysicalPosition::new(x, y))
                            .map_err(|e| e.to_string())
                    });
                let _ = tx.send(result);
            })
            .map_err(|e| e.to_string())?;
        rx.await.map_err(|e| e.to_string())??;
    }
    Ok(())
}

#[tauri::command]
async fn get_bubble_position(app: AppHandle) -> Result<(i32, i32), String> {
    if let Some(window) = app.get_webview_window("bubble") {
        let position = window.outer_position().map_err(|e| e.to_string())?;
        Ok((position.x, position.y))
    } else {
        // Return default position
        Ok((100, 100))
    }
}

#[tauri::command]
async fn move_bubble(app: AppHandle, x: i32, y: i32) -> Result<(), String> {
    if let Some(window) = app.get_webview_window("bubble") {
        window
            .set_position(PhysicalPosition::new(x, y))
            .map_err(|e| e.to_string())?;
        constrain_bubble_to_work_area(&window)?;
    }
    Ok(())
}

#[tauri::command]
async fn save_bubble_position(app: AppHandle) -> Result<(), String> {
    if let Some(window) = app.get_webview_window("bubble") {
        constrain_bubble_to_work_area(&window)?;
        let position = window.outer_position().map_err(|e| e.to_string())?;

        // Save to file
        let app_data_dir = app_data_dir(&app)?;

        std::fs::create_dir_all(&app_data_dir).map_err(|e| e.to_string())?;

        let config_path = app_data_dir.join("bubble-position.json");
        let config = serde_json::json!({
            "x": position.x,
            "y": position.y
        });

        std::fs::write(config_path, config.to_string()).map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
async fn load_bubble_position(app: AppHandle) -> Result<Option<(i32, i32)>, String> {
    let app_data_dir = app_data_dir(&app)?;

    let config_path = app_data_dir.join("bubble-position.json");

    if config_path.exists() {
        let content = std::fs::read_to_string(config_path).map_err(|e| e.to_string())?;
        let config: serde_json::Value =
            serde_json::from_str(&content).map_err(|e| e.to_string())?;

        if let (Some(x), Some(y)) = (config["x"].as_i64(), config["y"].as_i64()) {
            return Ok(Some((x as i32, y as i32)));
        }
    }

    for filename in ["tauri-state.json", "gpui-state.json"] {
        let path = app_data_dir.join(filename);
        if path.exists() {
            let value: serde_json::Value =
                serde_json::from_slice(&fs::read(path).map_err(|e| e.to_string())?)
                    .map_err(|e| e.to_string())?;
            if let Some(position) = value["settings"]["bubblePhysicalPosition"].as_array() {
                if let (Some(x), Some(y)) = (
                    position.first().and_then(|v| v.as_i64()),
                    position.get(1).and_then(|v| v.as_i64()),
                ) {
                    return Ok(Some((x as i32, y as i32)));
                }
            }
        }
    }
    Ok(None)
}

#[tauri::command]
async fn show_bubble_context_menu(_app: AppHandle, _window: Window) -> Result<(), String> {
    // Note: Context menu in Tauri requires custom implementation
    // For now, right-clicking will be handled by system tray menu
    Ok(())
}

#[tauri::command]
async fn clear_all_data_and_quit(
    app: AppHandle,
    store: tauri::State<'_, desktop_state::DesktopStore>,
) -> Result<(), String> {
    desktop_state::replace_desktop_state(
        app.clone(),
        store,
        serde_json::json!({"warehouses": [], "selectedCodes": []}),
    )
    .await?;
    price_alerts::clear(&app)?;
    request_app_exit(&app, "clear_all_data_and_quit");
    Ok(())
}

#[tauri::command]
async fn set_auto_start(app: AppHandle, enabled: bool) -> Result<(), String> {
    startup::set(enabled).map_err(|e| e.to_string())?;

    // Update state and tray menu
    let state: tauri::State<AppState> = app.state();
    *state.auto_start_enabled.lock().unwrap() = enabled;
    update_tray_menu(&app);

    Ok(())
}

#[tauri::command]
async fn get_auto_start_status(_app: AppHandle) -> Result<bool, String> {
    startup::enabled().map_err(|e| e.to_string())
}

#[tauri::command]
async fn notify_bubble(
    app: AppHandle,
    message: String,
    payload: Option<serde_json::Value>,
) -> Result<(), String> {
    if let Some(window) = app.get_webview_window("bubble") {
        window
            .emit(&message, payload.unwrap_or(serde_json::Value::Null))
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
async fn refresh_bubble(app: AppHandle) -> Result<(), String> {
    if let Some(window) = app.get_webview_window("bubble") {
        window
            .emit("bubble-refresh-now", ())
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
fn get_app_version(app: AppHandle) -> String {
    app.package_info().version.to_string()
}

#[tauri::command]
fn is_legacy_windows_build() -> bool {
    cfg!(all(windows, target_vendor = "win7"))
}

fn app_data_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = if let Some(directory) = std::env::var_os("GOLDPRICE_DATA_DIR") {
        PathBuf::from(directory)
    } else {
        app.path()
            .app_data_dir()
            .ok()
            .ok_or("Failed to get app data dir")?
    };
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

fn identity_path(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(app_data_dir(app)?.join("client-identity.json"))
}

fn logs_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app_data_dir(app)?.join("logs");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

fn log_file_path(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(logs_dir(app)?.join("app.log"))
}

fn session_state_path(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(app_data_dir(app)?.join("session-state.json"))
}

fn read_session_state(path: &PathBuf) -> Option<SessionStateRecord> {
    let content = fs::read_to_string(path).ok()?;
    serde_json::from_str(&content).ok()
}

fn write_session_state(path: &PathBuf, record: &SessionStateRecord) -> Result<(), String> {
    let content = serde_json::to_vec_pretty(record).map_err(|e| e.to_string())?;
    fs::write(path, content).map_err(|e| e.to_string())
}

fn update_session_state(
    app: &AppHandle,
    status: &str,
    exit_reason: Option<&str>,
) -> Result<(), String> {
    let path = SESSION_STATE_PATH
        .get()
        .cloned()
        .unwrap_or(session_state_path(app)?);
    let now = chrono_like_now();
    let mut record = read_session_state(&path).unwrap_or(SessionStateRecord {
        session_id: uuid::Uuid::new_v4().to_string(),
        status: "running".to_string(),
        started_at: now.clone(),
        last_heartbeat_at: now.clone(),
        exit_at: None,
        exit_reason: None,
        app_version: app.package_info().version.to_string(),
    });
    record.status = status.to_string();
    record.last_heartbeat_at = now.clone();
    record.app_version = app.package_info().version.to_string();
    if status == "running" {
        record.exit_at = None;
        record.exit_reason = None;
    } else {
        record.exit_at = Some(now);
        record.exit_reason = exit_reason.map(|s| s.to_string());
    }
    write_session_state(&path, &record)
}

fn install_panic_hook() {
    static PANIC_HOOK_INSTALLED: AtomicBool = AtomicBool::new(false);
    if PANIC_HOOK_INSTALLED.swap(true, Ordering::SeqCst) {
        return;
    }
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic_info| {
        if let Some(path) = SESSION_STATE_PATH.get() {
            let now = chrono_like_now();
            let mut record = read_session_state(path).unwrap_or(SessionStateRecord {
                session_id: uuid::Uuid::new_v4().to_string(),
                status: "panic".to_string(),
                started_at: now.clone(),
                last_heartbeat_at: now.clone(),
                exit_at: Some(now.clone()),
                exit_reason: None,
                app_version: String::new(),
            });
            let payload = if let Some(msg) = panic_info.payload().downcast_ref::<&str>() {
                (*msg).to_string()
            } else if let Some(msg) = panic_info.payload().downcast_ref::<String>() {
                msg.clone()
            } else {
                "unknown panic payload".to_string()
            };
            let location = panic_info
                .location()
                .map(|loc| format!("{}:{}", loc.file(), loc.line()))
                .unwrap_or_else(|| "unknown location".to_string());
            record.status = "panic".to_string();
            record.last_heartbeat_at = now.clone();
            record.exit_at = Some(now);
            record.exit_reason = Some(format!("panic at {}: {}", location, payload));
            let _ = write_session_state(path, &record);
        }
        default_hook(panic_info);
    }));
}

fn initialize_session_tracking(app: &AppHandle) -> Result<(), String> {
    let path = session_state_path(app)?;
    let _ = SESSION_STATE_PATH.set(path.clone());
    install_panic_hook();

    if let Some(previous) = read_session_state(&path) {
        if previous.status == "running" {
            let _ = append_client_log_entry(
                app,
                "error",
                "lifecycle",
                "previous_session_unclean_exit",
                "previous session did not finish cleanly",
                Some(serde_json::json!({
                    "previousSessionId": previous.session_id,
                    "startedAt": previous.started_at,
                    "lastHeartbeatAt": previous.last_heartbeat_at,
                    "appVersion": previous.app_version,
                    "exitReason": previous.exit_reason,
                })),
            );
        }
    }

    let now = chrono_like_now();
    let record = SessionStateRecord {
        session_id: uuid::Uuid::new_v4().to_string(),
        status: "running".to_string(),
        started_at: now.clone(),
        last_heartbeat_at: now,
        exit_at: None,
        exit_reason: None,
        app_version: app.package_info().version.to_string(),
    };
    write_session_state(&path, &record)?;
    append_client_log_entry(
        app,
        "info",
        "lifecycle",
        "session_started",
        "session tracking started",
        Some(serde_json::json!({
            "sessionId": record.session_id,
            "appVersion": record.app_version,
        })),
    )?;

    let app_handle = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
            let _ = update_session_state(&app_handle, "running", None);
        }
    });
    Ok(())
}

fn request_app_exit(app: &AppHandle, reason: &str) {
    let _ = append_client_log_entry(
        app,
        "warn",
        "lifecycle",
        "app_exit_requested",
        "app exit requested",
        Some(serde_json::json!({ "reason": reason })),
    );
    let _ = update_session_state(app, "clean_exit", Some(reason));
    app.state::<TaskbarHost>().restore_taskbar();
    app.exit(0);
}

#[cfg(target_os = "windows")]
fn detect_windows_version() -> Option<String> {
    use winreg::{enums::HKEY_LOCAL_MACHINE, RegKey};
    let key = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion")
        .ok()?;
    let build: String = key.get_value("CurrentBuildNumber").ok()?;
    Some(format!("Windows build {build}"))
}

#[cfg(not(target_os = "windows"))]
fn detect_windows_version() -> Option<String> {
    None
}

#[cfg(target_os = "windows")]
fn detect_webview2_runtime_version() -> Option<String> {
    if is_legacy_windows_build() {
        return tauri::webview_version().ok();
    }
    use winreg::{
        enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE},
        RegKey,
    };
    for (root, path) in [
        (
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}",
        ),
        (
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}",
        ),
        (
            HKEY_CURRENT_USER,
            r"SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}",
        ),
    ] {
        if let Ok(key) = RegKey::predef(root).open_subkey(path) {
            if let Ok(version) = key.get_value::<String, _>("pv") {
                return Some(version);
            }
        }
    }
    None
}

#[cfg(not(target_os = "windows"))]
fn detect_webview2_runtime_version() -> Option<String> {
    None
}

fn runtime_metadata() -> &'static serde_json::Value {
    RUNTIME_METADATA.get_or_init(|| {
        serde_json::json!({
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "windows_version": detect_windows_version(),
            "webview2_runtime_version": detect_webview2_runtime_version(),
        })
    })
}

fn append_client_log_entry(
    app: &AppHandle,
    level: &str,
    module: &str,
    event: &str,
    message: &str,
    context: Option<serde_json::Value>,
) -> Result<(), String> {
    let path = log_file_path(app)?;
    let entry = serde_json::json!({
        "ts": chrono_like_now(),
        "level": level,
        "module": module,
        "event": event,
        "message": message,
        "context": context,
        "app_version": app.package_info().version.to_string(),
        "runtime": runtime_metadata(),
    });
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| e.to_string())?;
    file.write_all(entry.to_string().as_bytes())
        .map_err(|e| e.to_string())?;
    file.write_all(b"\n").map_err(|e| e.to_string())?;
    file.flush().map_err(|e| e.to_string())?;
    trim_log_file(&path, CLIENT_LOG_MAX_BYTES)
}

fn trim_log_file(path: &PathBuf, max_bytes: usize) -> Result<(), String> {
    let meta = match fs::metadata(path) {
        Ok(meta) => meta,
        Err(_) => return Ok(()),
    };
    if meta.len() as usize <= max_bytes {
        return Ok(());
    }
    let mut file = OpenOptions::new()
        .read(true)
        .open(path)
        .map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    file.read_to_end(&mut buf).map_err(|e| e.to_string())?;
    if buf.len() <= max_bytes {
        return Ok(());
    }
    let start = buf.len().saturating_sub(max_bytes);
    let slice = &buf[start..];
    let aligned = match slice.iter().position(|b| *b == b'\n') {
        Some(pos) if pos + 1 < slice.len() => &slice[pos + 1..],
        _ => slice,
    };
    fs::write(path, aligned).map_err(|e| e.to_string())
}

#[tauri::command]
fn get_or_create_client_identity(
    app: AppHandle,
    legacy_client_id: Option<String>,
) -> Result<serde_json::Value, String> {
    let path = identity_path(&app)?;
    if path.exists() {
        let content = fs::read_to_string(&path).map_err(|e| e.to_string())?;
        let mut identity: ClientIdentity =
            serde_json::from_str(&content).map_err(|e| e.to_string())?;
        if identity.legacy_client_id.is_none()
            && legacy_client_id
                .as_deref()
                .map(|s| !s.trim().is_empty())
                .unwrap_or(false)
        {
            identity.legacy_client_id = legacy_client_id.filter(|s| !s.trim().is_empty());
            fs::write(
                &path,
                serde_json::to_vec_pretty(&identity).map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
        }
        return Ok(serde_json::json!(identity));
    }

    let identity = ClientIdentity {
        install_id: uuid::Uuid::new_v4().to_string(),
        legacy_client_id: legacy_client_id.filter(|s| !s.trim().is_empty()),
        created_at: chrono_like_now(),
    };
    fs::write(
        &path,
        serde_json::to_vec_pretty(&identity).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    Ok(serde_json::json!(identity))
}

fn chrono_like_now() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let dt = now as i64;
    let tm = time_from_unix(dt);
    tm
}

fn time_from_unix(secs: i64) -> String {
    use std::time::{Duration, UNIX_EPOCH};
    let st = UNIX_EPOCH + Duration::from_secs(secs as u64);
    let datetime: chrono_stub::DateTime = st.into();
    datetime.to_rfc3339()
}

mod chrono_stub {
    use std::time::{SystemTime, UNIX_EPOCH};

    pub struct DateTime(SystemTime);

    impl From<SystemTime> for DateTime {
        fn from(value: SystemTime) -> Self {
            Self(value)
        }
    }

    impl DateTime {
        pub fn to_rfc3339(&self) -> String {
            let secs = self
                .0
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs() as i64;
            let tm = time::OffsetDateTime::from_unix_timestamp(secs)
                .unwrap_or(time::OffsetDateTime::UNIX_EPOCH);
            tm.format(&time::format_description::well_known::Rfc3339)
                .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string())
        }
    }
}

#[tauri::command]
fn append_client_log(
    app: AppHandle,
    level: String,
    module: String,
    event: String,
    message: String,
    context: Option<serde_json::Value>,
) -> Result<(), String> {
    append_client_log_entry(&app, &level, &module, &event, &message, context)
}

#[tauri::command]
fn get_recent_client_logs(app: AppHandle) -> Result<String, String> {
    let path = log_file_path(&app)?;
    if !path.exists() {
        return Ok(String::new());
    }
    let mut buf = fs::read(&path).map_err(|e| e.to_string())?;
    if buf.len() > CLIENT_LOG_EXPORT_BYTES {
        let start = buf.len().saturating_sub(CLIENT_LOG_EXPORT_BYTES);
        buf = buf[start..].to_vec();
        if let Some(pos) = buf.iter().position(|b| *b == b'\n') {
            if pos + 1 < buf.len() {
                buf = buf[pos + 1..].to_vec();
            }
        }
    }
    Ok(String::from_utf8_lossy(&buf).to_string())
}

#[tauri::command]
fn open_bubble_devtools(app: AppHandle) {
    if let Some(window) = app.get_webview_window("bubble") {
        window.open_devtools();
    }
}

/// 带 Cookie Jar 的预请求抓取，支持两阶段 Session 建立。
/// 流程：①访问 pre_url（HTML页面）→ ②第一次调 API（触发服务端创建 Java Session / 种下 JSESSIONID）
/// → ③若返回 JSON 直接用，否则等短暂延迟后 ④第二次调 API（此时 Cookie Jar 已有 JSESSIONID）。
/// 解决建行等需要 JSESSIONID 但依赖 JS 初始化的站点问题。
#[tauri::command]
async fn fetch_with_pre(
    pre_url: String,
    url: String,
    headers: std::collections::HashMap<String, String>,
) -> Result<String, String> {
    use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
    use std::str::FromStr;

    let ua = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

    let client = reqwest::Client::builder()
        .cookie_store(true)
        .timeout(std::time::Duration::from_secs(15))
        .danger_accept_invalid_certs(false)
        .build()
        .map_err(|e| e.to_string())?;

    // ① 访问公开页面，让服务端通过 HTTP Set-Cookie 初始化基础 Cookie
    let _ = client
        .get(&pre_url)
        .header("User-Agent", ua)
        .header(
            "Accept",
            "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
        )
        .header("Accept-Language", "zh-CN,zh;q=0.9,en;q=0.8")
        .send()
        .await; // 忽略错误，继续尝试

    // 随机延迟，模拟用户停留页面
    let jitter = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_millis() as u64
        % 400;
    tokio::time::sleep(std::time::Duration::from_millis(300 + jitter)).await;

    // 构建 API 请求头
    let build_headers = |h: &std::collections::HashMap<String, String>| -> HeaderMap {
        let mut map = HeaderMap::new();
        for (k, v) in h {
            if let (Ok(name), Ok(value)) = (HeaderName::from_str(k), HeaderValue::from_str(v)) {
                map.insert(name, value);
            }
        }
        map
    };

    // ② 第一次调 API：即使返回 HTML 登录页，服务端也会在响应头中 Set-Cookie JSESSIONID
    //    Cookie Jar 自动捕获，为第二次调用做准备
    let first_body = client
        .get(&url)
        .headers(build_headers(&headers))
        .send()
        .await
        .map_err(|e| e.to_string())?
        .text()
        .await
        .map_err(|e| e.to_string())?;

    // 如果已经拿到 JSON（不以 '<' 开头），直接返回
    if !first_body.trim_start().starts_with('<') {
        return Ok(first_body);
    }

    // ③ 第一次返回 HTML（登录页），等待后用已积累的 Cookie（含 JSESSIONID）再试一次
    let jitter2 = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_millis() as u64
        % 300;
    tokio::time::sleep(std::time::Duration::from_millis(200 + jitter2)).await;

    let second_body = client
        .get(&url)
        .headers(build_headers(&headers))
        .send()
        .await
        .map_err(|e| e.to_string())?
        .text()
        .await
        .map_err(|e| e.to_string())?;

    Ok(second_body)
}

/// WebSocket 数据源抓取：支持自定义请求头（含 Origin），可选发送订阅消息，
/// 返回第一条有效文本消息供 JS 侧用 JSONPath/Regex 提取数据。
#[tauri::command]
async fn fetch_ws(
    url: String,
    headers: std::collections::HashMap<String, String>,
    send_msg: Option<String>,
    timeout_secs: Option<u64>,
) -> Result<String, String> {
    use futures_util::{SinkExt, StreamExt};
    use tokio::time::Duration;
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    use tokio_tungstenite::tungstenite::Message;

    let timeout = Duration::from_secs(timeout_secs.unwrap_or(15));

    // 构建带自定义请求头的 WS 握手请求
    let mut request = url
        .as_str()
        .into_client_request()
        .map_err(|e| e.to_string())?;
    for (key, value) in &headers {
        if let (Ok(name), Ok(val)) = (
            tokio_tungstenite::tungstenite::http::header::HeaderName::from_bytes(key.as_bytes()),
            tokio_tungstenite::tungstenite::http::header::HeaderValue::from_str(value),
        ) {
            request.headers_mut().insert(name, val);
        }
    }

    let (ws_stream, _) = tokio::time::timeout(timeout, tokio_tungstenite::connect_async(request))
        .await
        .map_err(|_| "WebSocket connection timeout".to_string())?
        .map_err(|e| e.to_string())?;

    let (mut write, mut read) = ws_stream.split();

    // 发送订阅消息（如果配置了）
    if let Some(msg) = send_msg {
        write
            .send(Message::Text(msg))
            .await
            .map_err(|e| e.to_string())?;
    }

    // 等待第一条有效文本/二进制消息
    let result = tokio::time::timeout(timeout, async {
        while let Some(msg_result) = read.next().await {
            match msg_result {
                Ok(Message::Text(text)) if !text.trim().is_empty() => {
                    return Ok(text);
                }
                Ok(Message::Binary(data)) => {
                    return Ok(String::from_utf8_lossy(&data).to_string());
                }
                Ok(_) => continue, // Ping/Pong/Close 忽略
                Err(e) => return Err(e.to_string()),
            }
        }
        Err("WebSocket closed without data".to_string())
    })
    .await
    .map_err(|_| "WebSocket message timeout".to_string())?;

    result
}

// ========== 辅助函数 ==========

// WebView2 Runtime 144.x.x 回归 Bug：透明窗口会被重新画上系统标题栏
// 参考：https://github.com/MicrosoftEdge/WebView2Feedback/issues/5492
// 用替换 WNDPROC 方式拦截 WM_NCACTIVATE / WM_NCPAINT，阻止非客户区重绘
#[cfg(target_os = "windows")]
static ORIG_BUBBLE_PROC: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

#[cfg(target_os = "windows")]
unsafe extern "system" fn bubble_wnd_proc(
    hwnd: windows::Win32::Foundation::HWND,
    msg: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    #[cfg(target_vendor = "win7")]
    if let Some(result) = win7_bubble_bitmap::pointer_message(hwnd, msg, wparam, lparam) {
        return result;
    }
    use windows::Win32::Foundation::LRESULT;
    use windows::Win32::UI::WindowsAndMessaging::{
        CallWindowProcW, DefWindowProcW, MA_NOACTIVATE, WM_MOUSEACTIVATE, WM_NCACTIVATE,
        WM_NCPAINT, WNDPROC,
    };
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_NCACTIVATE => LRESULT(1), // 阻止激活/失活时重绘标题栏
        WM_NCPAINT => LRESULT(0),    // 阻止非客户区绘制
        _ => {
            let orig = ORIG_BUBBLE_PROC.load(std::sync::atomic::Ordering::SeqCst);
            if orig != 0 {
                let orig_fn: WNDPROC = std::mem::transmute(orig);
                CallWindowProcW(orig_fn, hwnd, msg, wparam, lparam)
            } else {
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
        }
    }
}

#[cfg(target_os = "windows")]
fn apply_frameless_style(window: &Window) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::*;
    if let Ok(hwnd) = window.hwnd() {
        unsafe {
            let hwnd = HWND(hwnd.0 as isize);

            // 移除标题栏/边框样式，保留 POPUP
            let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
            SetWindowLongW(
                hwnd,
                GWL_STYLE,
                ((style | WS_POPUP.0)
                    & !(WS_CAPTION.0
                        | WS_BORDER.0
                        | WS_DLGFRAME.0
                        | WS_THICKFRAME.0
                        | WS_SYSMENU.0)) as i32,
            );

            // 移除边框扩展样式，添加分层 + 不激活
            let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            SetWindowLongW(
                hwnd,
                GWL_EXSTYLE,
                ((ex & !(WS_EX_DLGMODALFRAME.0
                    | WS_EX_WINDOWEDGE.0
                    | WS_EX_CLIENTEDGE.0
                    | WS_EX_STATICEDGE.0))
                    | WS_EX_LAYERED.0
                    | WS_EX_NOACTIVATE.0) as i32,
            );

            #[cfg(target_vendor = "win7")]
            {
                // A newly layered HWND has no visible surface until its alpha
                // attributes (or UpdateLayeredWindow) are initialized. Do not
                // rely on DWM/WebView2 doing that on a classic Win7 desktop.
                if let Err(error) = win7_surface::apply_bubble_alpha(hwnd) {
                    let _ = append_client_log_entry(
                        window.app_handle(),
                        "error",
                        "bubble",
                        "layered_alpha_failed",
                        &error.to_string(),
                        None,
                    );
                }
            }

            // 替换窗口过程以拦截 WM_NCACTIVATE/WM_NCPAINT（只安装一次）
            if ORIG_BUBBLE_PROC.load(std::sync::atomic::Ordering::SeqCst) == 0 {
                let orig =
                    SetWindowLongPtrW(hwnd, GWLP_WNDPROC, bubble_wnd_proc as *const () as isize);
                if orig != 0 {
                    ORIG_BUBBLE_PROC.store(orig, std::sync::atomic::Ordering::SeqCst);
                }
            }

            let _ = SetWindowPos(
                hwnd,
                HWND(0),
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED
                    | SWP_NOMOVE
                    | SWP_NOSIZE
                    | SWP_NOOWNERZORDER
                    | SWP_NOZORDER
                    | SWP_NOACTIVATE,
            );
        }
    }
}

fn set_bubble_to_default_position(window: &Window) -> Result<(), String> {
    const MARGIN_RIGHT: f64 = 24.0;
    const BUBBLE_W: f64 = 220.0;
    const BUBBLE_H: f64 = 80.0;

    let (x, y) = if let Ok(Some(monitor)) = window.primary_monitor() {
        let scale = monitor.scale_factor();
        let pos = monitor.position();
        let size = monitor.size();

        // 尝试通过 Win32 SPI_GETWORKAREA 获取排除任务栏的工作区域
        #[cfg(target_os = "windows")]
        let (work_right, work_bottom) = {
            use std::mem;
            use windows::Win32::Foundation::RECT;
            use windows::Win32::UI::WindowsAndMessaging::{SystemParametersInfoW, SPI_GETWORKAREA};
            let mut rc: RECT = unsafe { mem::zeroed() };
            let ok = unsafe {
                SystemParametersInfoW(
                    SPI_GETWORKAREA,
                    0,
                    Some(&mut rc as *mut _ as *mut _),
                    windows::Win32::UI::WindowsAndMessaging::SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
                )
                .is_ok()
            };
            if ok {
                (rc.right as i32, rc.bottom as i32)
            } else {
                (pos.x + size.width as i32, pos.y + size.height as i32)
            }
        };
        #[cfg(not(target_os = "windows"))]
        let (work_right, work_bottom) = (pos.x + size.width as i32, pos.y + size.height as i32);

        let margin_right_phys = (MARGIN_RIGHT * scale) as i32;
        let bubble_w_phys = (BUBBLE_W * scale) as i32;
        let bubble_h_phys = (BUBBLE_H * scale) as i32;
        let x = work_right - bubble_w_phys - margin_right_phys;
        let y = work_bottom - bubble_h_phys;
        (x.max(pos.x), y.max(pos.y))
    } else {
        (1660, 940)
    };

    window
        .set_position(PhysicalPosition::new(x, y))
        .map_err(|e| e.to_string())?;
    Ok(())
}

// ========== 系统托盘 ==========
fn tray_menu(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let state = app.state::<AppState>();
    let status = app.state::<TaskbarHost>().status();
    let manager = MenuItem::with_id(app, "manager", "管理界面", true, None::<&str>)?;
    let display = CheckMenuItem::with_id(
        app,
        "bubble_toggle",
        "行情显示",
        true,
        status.user_visible,
        None::<&str>,
    )?;
    let taskbar = CheckMenuItem::with_id(
        app,
        "taskbar_toggle",
        "任务栏展示",
        true,
        status.requested_mode == PriceDisplayMode::Taskbar,
        None::<&str>,
    )?;
    let reset = MenuItem::with_id(app, "reset_position", "重置浮窗位置", true, None::<&str>)?;
    let auto = CheckMenuItem::with_id(
        app,
        "auto_start",
        "开机自启",
        !tauri::is_dev() || *state.auto_start_enabled.lock().unwrap(),
        *state.auto_start_enabled.lock().unwrap(),
        None::<&str>,
    )?;
    let quit = MenuItem::with_id(app, "quit", "退出", true, None::<&str>)?;
    Menu::with_items(
        app,
        &[
            &manager,
            &PredefinedMenuItem::separator(app)?,
            &display,
            &taskbar,
            &reset,
            &auto,
            &PredefinedMenuItem::separator(app)?,
            &quit,
        ],
    )
}

fn build_tray(app: &AppHandle) -> tauri::Result<()> {
    let mut tray = TrayIconBuilder::with_id("main")
        .tooltip("GoldPrice")
        .menu(&tray_menu(app)?)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| handle_tray_menu(app, event.id.as_ref()))
        .on_tray_icon_event(|tray, event| {
            if matches!(
                event,
                TrayIconEvent::DoubleClick { .. }
                    | TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    }
            ) {
                show_manager_from_tray(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

fn update_tray_menu(app: &AppHandle) {
    if let (Some(tray), Ok(menu)) = (app.tray_by_id("main"), tray_menu(app)) {
        let _ = tray.set_menu(Some(menu));
    }
}

fn handle_tray_menu(app: &AppHandle, id: &str) {
    match id {
        "manager" => {
            show_manager_from_tray(app);
        }
        "bubble_toggle" => {
            toggle_price_display(app);
        }
        "taskbar_toggle" => {
            let host = app.state::<TaskbarHost>();
            let mode = if host.status().requested_mode == PriceDisplayMode::Taskbar {
                PriceDisplayMode::Bubble
            } else {
                PriceDisplayMode::Taskbar
            };
            if mode == PriceDisplayMode::Taskbar {
                if let Some(window) = app.get_webview_window("bubble") {
                    let _ = hide_bubble_passively(&window);
                }
            }
            host.set_mode(mode);
            let _ = app.emit(
                "price-display-mode-changed",
                if mode == PriceDisplayMode::Taskbar {
                    "taskbar"
                } else {
                    "bubble"
                },
            );
            let _ = synchronize_price_display(app);
        }
        "refresh" => {
            if let Some(window) = app.get_webview_window("bubble") {
                let _ = window.emit("bubble-refresh-now", ());
            }
        }
        "reset_position" => {
            if let Some(window) = app.get_webview_window("bubble") {
                // Reset to top-left corner
                let _ = set_bubble_to_default_position(&window);
            }
        }
        "auto_start" => {
            let enabled = !*app.state::<AppState>().auto_start_enabled.lock().unwrap();
            if startup::set(enabled).is_ok() {
                *app.state::<AppState>().auto_start_enabled.lock().unwrap() = enabled;
                update_tray_menu(app);
                let _ = app.emit("auto-start-changed", enabled);
            }
        }
        "quit" => {
            request_app_exit(app, "tray_quit");
        }
        _ => {}
    }
}

fn show_manager_from_tray(app: &AppHandle) {
    let _ = tauri::async_runtime::block_on(open_manager(app.clone()));
}

fn toggle_price_display(app: &AppHandle) {
    let host = app.state::<TaskbarHost>();
    let visible = !host.status().user_visible;
    host.set_user_visible(visible);
    let _ = synchronize_price_display(app);
}

fn synchronize_price_display(app: &AppHandle) -> Result<(), String> {
    let status = app.state::<TaskbarHost>().status();
    let state = app.state::<AppState>();
    let bubble_ready = *state.bubble_ready.lock().unwrap();
    let show_bubble = bubble_ready
        && taskbar_host::should_show_bubble(status.requested_mode, status.user_visible, &status);
    if let Some(window) = app.get_webview_window("bubble") {
        if show_bubble {
            let was_visible = window.is_visible().unwrap_or(false);
            constrain_bubble_to_work_area(&window)?;
            if !was_visible {
                show_bubble_passively(&window)?;
                let _ = window.emit(
                    "bubble-refresh-now",
                    serde_json::json!({ "reason": "display_mode_restored" }),
                );
            }
        } else {
            hide_bubble_passively(&window)?;
        }
    }
    *state.bubble_visible.lock().unwrap() = show_bubble;
    update_tray_menu(app);
    Ok(())
}

fn hide_bubble_passively(window: &Window) -> Result<(), String> {
    set_bubble_native_visibility(window, false)
}

fn show_bubble_passively(window: &Window) -> Result<(), String> {
    set_bubble_native_visibility(window, true)
}

fn set_bubble_native_visibility(window: &Window, visible: bool) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::{
            Foundation::HWND,
            System::Threading::GetCurrentThreadId,
            UI::WindowsAndMessaging::{
                GetWindowThreadProcessId, ShowWindow, SW_HIDE, SW_SHOWNOACTIVATE,
            },
        };
        let hwnd = window.hwnd().map_err(|e| e.to_string())?.0 as isize;
        let window_for_show = window.clone();
        let apply = move || unsafe {
            if visible {
                apply_frameless_style(&window_for_show);
            }
            let _ = ShowWindow(
                HWND(hwnd),
                if visible { SW_SHOWNOACTIVATE } else { SW_HIDE },
            );
            if visible {
                let position = window_for_show.outer_position().ok();
                let size = window_for_show.outer_size().ok();
                let _ = append_client_log_entry(
                    window_for_show.app_handle(),
                    "info",
                    "bubble",
                    "native_show_applied",
                    "native bubble visibility applied",
                    Some(serde_json::json!({
                        "visible": window_for_show.is_visible().unwrap_or(false),
                        "position": position, "size": size,
                        "legacyLayeredAlpha": is_legacy_windows_build(),
                    })),
                );
            }
        };
        // Native visibility operations must run on the HWND's owning thread.
        // Cross-thread ShowWindow can wait on the same UI loop as a resize IPC.
        if unsafe { GetWindowThreadProcessId(HWND(hwnd), None) == GetCurrentThreadId() } {
            apply();
            Ok(())
        } else {
            window.run_on_main_thread(apply).map_err(|e| e.to_string())
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        if visible {
            window.show()
        } else {
            window.hide()
        }
        .map_err(|e| e.to_string())
    }
}

// ========== Main ==========
fn main() {
    #[cfg(all(windows, target_vendor = "win7"))]
    if !std::env::args().any(|arg| arg == "--hardware-rendering") {
        let mut args = std::env::var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS").unwrap_or_default();
        args.push_str(" --disable-gpu");
        std::env::set_var("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS", args);
    }
    let context = tauri::generate_context!();

    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            if argv.iter().any(|arg| arg == "--background") {
                return;
            }
            // A manual second launch restores the existing manager.
            if let Some(window) = app.get_webview_window("manager") {
                let _ = window.show();
                let _ = window.set_focus();
                let _ = window.unminimize();
            }
        }))
        .plugin(tauri_plugin_http::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_shell::init());
    let builder = if context.config().plugins.0.contains_key("updater") {
        builder.plugin(tauri_plugin_updater::Builder::new().build())
    } else {
        builder
    };
    builder
        .setup(|app| {
            let app_handle_for_status = app.handle().clone();
            let status_callback: StatusCallback = std::sync::Arc::new(move |status| {
                let app_for_dispatch = app_handle_for_status.clone();
                let status_for_log = status.clone();
                let _ = app_handle_for_status.run_on_main_thread(move || {
                    let _ = append_client_log_entry(
                        &app_for_dispatch,
                        if status_for_log.fallback_reason.is_some() {
                            "warn"
                        } else {
                            "info"
                        },
                        "taskbar_host",
                        "status_changed",
                        "taskbar display status changed",
                        serde_json::to_value(status_for_log).ok(),
                    );
                });

                let app_for_sync = app_handle_for_status.clone();
                let _ = app_handle_for_status.run_on_main_thread(move || {
                    let _ = synchronize_price_display(&app_for_sync);
                });
            });
            app.manage(TaskbarHost::new());
            app.state::<TaskbarHost>()
                .start(app.handle().clone(), status_callback);
            let app_handle_for_taskbar_init = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(750)).await;
                let status = app_handle_for_taskbar_init.state::<TaskbarHost>().status();
                let _ = append_client_log_entry(
                    &app_handle_for_taskbar_init,
                    if status.supported { "info" } else { "warn" },
                    "taskbar_host",
                    "initialized",
                    "taskbar display host initialized",
                    serde_json::to_value(status).ok(),
                );
            });

            // Tao reserves native side/bottom insets for undecorated shadows.
            // Win7 paints those insets as a visible frame; keep its client flush.
            if let Some(window) = app.get_webview_window("manager") {
                #[cfg(target_os = "windows")]
                let _ = window.set_shadow(!is_legacy_windows_build());
                #[cfg(target_os = "windows")]
                if let Ok((_, _, width, height)) = manager_work_area(&window) {
                    let scale = window.scale_factor().unwrap_or(1.0).max(0.1);
                    let fit =
                        calculate_manager_window_fit(width as f64 / scale, height as f64 / scale);
                    let _ =
                        window.set_min_size(Some(LogicalSize::new(fit.min_width, fit.min_height)));
                    let _ = window.set_size(LogicalSize::new(
                        fit.width.max(fit.min_width),
                        fit.height.max(fit.min_height),
                    ));
                    let _ = window.center();
                }
                #[cfg(all(windows, target_vendor = "win7"))]
                win7_surface::install(&window).map_err(std::io::Error::other)?;
                #[cfg(all(windows, target_vendor = "win7"))]
                update_legacy_manager_region(&window);
            }

            // Setup bubble window
            if let Some(window) = app.get_webview_window("bubble") {
                let _ = window.hide();
                let _ = window.set_decorations(false);

                #[cfg(target_os = "windows")]
                {
                    let _ = window.set_shadow(false);
                    apply_frameless_style(&window);

                    let win_ev = window.clone();
                    let app_handle_for_close = app.handle().clone();
                    window.on_window_event(move |event| match event {
                        tauri::WindowEvent::Focused(true) => {
                            apply_frameless_style(&win_ev);
                        }
                        tauri::WindowEvent::CloseRequested { api, .. } => {
                            api.prevent_close();
                            let _ = hide_bubble_passively(&win_ev);
                            let state: tauri::State<AppState> = app_handle_for_close.state();
                            *state.bubble_visible.lock().unwrap() = false;
                            update_tray_menu(&app_handle_for_close);
                            let _ = append_client_log_entry(
                                &app_handle_for_close,
                                "warn",
                                "window",
                                "bubble_close_intercepted",
                                "bubble close request intercepted and hidden instead",
                                None,
                            );
                        }
                        tauri::WindowEvent::Destroyed => {
                            let _ = append_client_log_entry(
                                &app_handle_for_close,
                                "error",
                                "window",
                                "bubble_window_destroyed",
                                "bubble window was destroyed",
                                None,
                            );
                        }
                        _ => {}
                    });
                }

                let _ = window.set_always_on_top(true);

                let app_handle = app.handle().clone();
                if let Ok(Some((x, y))) =
                    tauri::async_runtime::block_on(load_bubble_position(app_handle))
                {
                    // 检查保存的位置是否仍在某个显示器范围内，防止切换/缩放后气泡飞出屏幕
                    let in_bounds = window
                        .available_monitors()
                        .ok()
                        .map(|monitors| {
                            monitors.iter().any(|m| {
                                let pos = m.position();
                                let size = m.size();
                                x >= pos.x
                                    && x < pos.x + size.width as i32
                                    && y >= pos.y
                                    && y < pos.y + size.height as i32
                            })
                        })
                        .unwrap_or(false);
                    if in_bounds {
                        let _ = window.set_position(PhysicalPosition::new(x, y));
                        let _ = constrain_bubble_to_work_area(&window);
                        let _ = append_client_log_entry(
                            &app.handle(),
                            "info",
                            "window",
                            "bubble_position_restored",
                            "restored saved bubble position",
                            Some(serde_json::json!({ "x": x, "y": y })),
                        );
                    } else {
                        let _ = set_bubble_to_default_position(&window);
                        let _ = append_client_log_entry(
                            &app.handle(),
                            "warn",
                            "window",
                            "bubble_position_out_of_bounds",
                            "saved bubble position was out of bounds; reset to default",
                            Some(serde_json::json!({ "x": x, "y": y })),
                        );
                    }
                } else {
                    let _ = set_bubble_to_default_position(&window);
                    let _ = append_client_log_entry(
                        &app.handle(),
                        "info",
                        "window",
                        "bubble_position_defaulted",
                        "no saved bubble position found; using default position",
                        None,
                    );
                }

                // 气泡窗口不在此处 show：等 JS 第一次数据就绪后再通过 show_bubble 命令显示，
                // 避免空白气泡在数据加载前出现。bubble_visible 保持 false，
                // tray 菜单也会正确反映"浮窗隐藏"状态。
                #[cfg(target_os = "windows")]
                {
                    std::thread::sleep(std::time::Duration::from_millis(80));
                    apply_frameless_style(&window);
                }
            }

            // Setup manager window
            if let Some(window) = app.get_webview_window("manager") {
                // 关闭改为隐藏
                let app_handle_for_manager = app.handle().clone();
                let window_clone = window.clone();
                window.on_window_event(move |event| match event {
                    tauri::WindowEvent::ScaleFactorChanged { .. } => {
                        #[cfg(all(windows, target_vendor = "win7"))]
                        update_legacy_manager_region(&window_clone);
                        let fit_app = app_handle_for_manager.clone();
                        tauri::async_runtime::spawn(async move {
                            tokio::time::sleep(std::time::Duration::from_millis(120)).await;
                            let _ = fit_manager_window(fit_app).await;
                        });
                        schedule_manager_surface_sync(app_handle_for_manager.clone());
                    }
                    tauri::WindowEvent::Resized(_) | tauri::WindowEvent::Focused(true) => {
                        #[cfg(all(windows, target_vendor = "win7"))]
                        update_legacy_manager_region(&window_clone);
                        schedule_manager_surface_sync(app_handle_for_manager.clone());
                    }
                    tauri::WindowEvent::CloseRequested { api, .. } => {
                        api.prevent_close();
                        let _ = window_clone.hide();
                    }
                    tauri::WindowEvent::Destroyed => {
                        let _ = append_client_log_entry(
                            &app_handle_for_manager,
                            "error",
                            "window",
                            "manager_window_destroyed",
                            "manager window was destroyed",
                            None,
                        );
                    }
                    _ => {}
                });

                // 只有第一次安装/启动才主动打开管理界面
                let is_first_launch = app_data_dir(app.handle())
                    .ok()
                    .map(|dir| {
                        let flag = dir.join(".launched");
                        if !flag.exists() {
                            std::fs::create_dir_all(&dir).ok();
                            std::fs::write(&flag, "").ok();
                            true
                        } else {
                            false
                        }
                    })
                    .unwrap_or(true);

                if !std::env::args().any(|arg| arg == "--background") || is_first_launch {
                    let _ = window.show();
                    let _ = window.set_focus();
                    fix_window_dpi(&window);
                }
                // 非首次启动：管理界面隐藏，通过托盘菜单打开
            }

            // An installed build repairs stale paths left by older/dev clients.
            if let Err(error) = startup::refresh_registration() {
                let _ = append_client_log_entry(
                    app.handle(),
                    "warn",
                    "startup",
                    "registration_refresh_failed",
                    &error.to_string(),
                    None,
                );
            }
            // 检查实际的开机自启状态并更新
            let state: tauri::State<AppState> = app.state();
            if let Ok(enabled) = startup::enabled() {
                *state.auto_start_enabled.lock().unwrap() = enabled;
            }

            build_tray(app.handle())?;
            // 更新托盘菜单以反映当前状态
            update_tray_menu(&app.handle());
            initialize_session_tracking(&app.handle())?;
            Ok(())
        })
        .manage(desktop_state::DesktopStore::default())
        .manage(price_alerts::AlertState::default())
        .manage(ai::AiState::default())
        .manage(AppState {
            bubble_visible: Mutex::new(false),
            bubble_ready: Mutex::new(false),
            auto_start_enabled: Mutex::new(false),
        })
        .invoke_handler(tauri::generate_handler![
            price_alerts::price_alert_load,
            price_alerts::price_alert_save,
            price_alerts::price_alert_delete,
            price_alerts::price_alert_evaluate,
            price_alerts::price_alert_current,
            price_alerts::price_alert_dismiss,
            price_alerts::price_alert_test,
            price_alerts::price_alert_open_chart,
            desktop_state::export_desktop_backup,
            desktop_state::choose_desktop_backup,
            updates::check_update,
            updates::stage_update_download,
            updates::install_update,
            updates::cancel_update,
            ai::ai_get_settings,
            ai::ai_list_models,
            ai::harness::ai_run,
            ai::harness::ai_get_run,
            ai::ai_save_settings,
            ai::ai_clear_key,
            ai::ai_test_connection,
            ai::ai_cancel,
            desktop_state::load_desktop_state,
            desktop_state::save_desktop_settings,
            desktop_state::replace_desktop_state,
            desktop_state::mutate_desktop_warehouse,
            open_manager,
            fix_manager_dpi,
            fit_manager_window,
            sync_manager_surface,
            hide_bubble,
            show_bubble,
            sync_bubble_surface,
            paint_bubble_bitmap,
            set_price_display_mode,
            update_taskbar_display,
            get_taskbar_display_status,
            resize_bubble,
            set_bubble_size,
            open_devtools,
            get_bubble_position,
            move_bubble,
            save_bubble_position,
            load_bubble_position,
            show_bubble_context_menu,
            set_auto_start,
            get_auto_start_status,
            clear_all_data_and_quit,
            quit_app,
            notify_bubble,
            refresh_bubble,
            get_app_version,
            is_legacy_windows_build,
            get_or_create_client_identity,
            append_client_log,
            get_recent_client_logs,
            fetch_with_pre,
            fetch_ws,
            open_bubble_devtools,
        ])
        .build(context)
        .expect("error while building tauri application")
        .run(|app, event| match event {
            tauri::RunEvent::ExitRequested { api, code, .. } => {
                // Explicit quit (including updater restart) carries an exit code.
                // Only keep the tray resident for automatic last-window exits.
                if code.is_some() {
                    return;
                }
                api.prevent_exit();
                let _ = append_client_log_entry(
                    app,
                    "info",
                    "lifecycle",
                    "automatic_exit_prevented",
                    "automatic event-loop exit prevented for tray-resident app",
                    None,
                );
            }
            tauri::RunEvent::Exit => {
                let _ = append_client_log_entry(
                    app,
                    "info",
                    "lifecycle",
                    "event_loop_exited",
                    "tauri event loop exited directly",
                    None,
                );
            }
            _ => {}
        });
}
