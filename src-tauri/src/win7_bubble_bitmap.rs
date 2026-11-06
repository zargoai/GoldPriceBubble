use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex, OnceLock,
};
use std::time::Instant;
use tauri::{Manager, WebviewWindow};
use windows::Win32::{
    Foundation::{COLORREF, HANDLE, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM},
    Graphics::Gdi::*,
    UI::{
        Input::KeyboardAndMouse::{GetDoubleClickTime, ReleaseCapture, SetCapture},
        WindowsAndMessaging::*,
    },
};

static ACTIVE: AtomicBool = AtomicBool::new(false);
static APP: OnceLock<tauri::AppHandle> = OnceLock::new();
static POINTER: Mutex<(
    Option<(i32, i32, i32, i32, bool)>,
    Option<(Instant, i32, i32)>,
)> = Mutex::new((None, None));

const HOVER_TIMER: usize = 0x47504248;
struct Frame {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    opacity: u8,
    scale: f64,
    hovered: bool,
}
static FRAME: Mutex<Option<Frame>> = Mutex::new(None);

fn draw_handle(frame: &Frame) -> Vec<u8> {
    let mut rgba = frame.pixels.clone();
    // Layered windows pass alpha-zero pixels through. Reserve the number
    // block as an effectively invisible drag target, including line spacing.
    let price_start = (18.0 * frame.scale).round() as usize * frame.width as usize * 4;
    let start = price_start.min(rgba.len());
    for pixel in rgba[start..].chunks_exact_mut(4) {
        if pixel[3] == 0 {
            pixel.copy_from_slice(&[128, 128, 128, 1]);
        }
    }
    if !frame.hovered {
        return rgba;
    }
    let width = (36.0 * frame.scale).round() as i32;
    let height = (16.0 * frame.scale).round() as i32;
    let left = (frame.width as i32 - width) / 2;
    let top = (frame.scale * 1.0).round() as i32;
    let radius = (5.0 * frame.scale).round().max(1.0) as i32;
    for y in top..(top + height).min(frame.height as i32) {
        for x in left.max(0)..(left + width).min(frame.width as i32) {
            let cx = x.clamp(left + radius, left + width - radius - 1);
            let cy = y.clamp(top + radius, top + height - radius - 1);
            if (x - cx).pow(2) + (y - cy).pow(2) > radius.pow(2) {
                continue;
            }
            let at = (y as usize * frame.width as usize + x as usize) * 4;
            rgba[at..at + 4].copy_from_slice(&[65, 72, 82, 205]);
        }
    }
    let dot = frame.scale.round().max(1.0) as i32;
    for row in 0..2 {
        for col in 0..3 {
            let x = frame.width as i32 / 2 + ((col - 1) as f64 * 5.0 * frame.scale).round() as i32;
            let y = top + (height / 2) + ((row as f64 - 0.5) * 5.0 * frame.scale).round() as i32;
            for py in y - dot..=y {
                for px in x - dot..=x {
                    if px >= 0 && py >= 0 && px < frame.width as i32 && py < frame.height as i32 {
                        let at = (py as usize * frame.width as usize + px as usize) * 4;
                        rgba[at..at + 4].copy_from_slice(&[238, 241, 245, 255]);
                    }
                }
            }
        }
    }
    rgba
}

unsafe fn refresh_hover(hwnd: HWND) {
    let mut point = POINT::default();
    let mut rect = windows::Win32::Foundation::RECT::default();
    let _ = GetCursorPos(&mut point);
    let _ = GetWindowRect(hwnd, &mut rect);
    let hovered = IsWindowVisible(hwnd).as_bool()
        && point.x >= rect.left
        && point.x < rect.right
        && point.y >= rect.top
        && point.y < rect.bottom;
    if let Ok(mut guard) = FRAME.lock() {
        if let Some(frame) = guard.as_mut() {
            if frame.hovered != hovered {
                frame.hovered = hovered;
                let rgba = draw_handle(frame);
                let _ = present(hwnd, frame.width, frame.height, &rgba, frame.opacity);
            }
        }
    }
}

pub fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

pub fn restore(window: &WebviewWindow) -> Result<(), String> {
    if !ACTIVE.swap(false, Ordering::Relaxed) {
        return Ok(());
    }
    let handle = window.hwnd().map_err(|e| e.to_string())?;
    unsafe {
        let hwnd = HWND(handle.0 as isize);
        let _ = KillTimer(hwnd, HOVER_TIMER);
        if let Ok(mut frame) = FRAME.lock() {
            *frame = None;
        }
        if let Ok(mut pointer) = POINTER.lock() {
            *pointer = (None, None);
        }
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE);
        SetWindowLongW(hwnd, GWL_EXSTYLE, ex & !(WS_EX_LAYERED.0 as i32));
        SetWindowLongW(hwnd, GWL_EXSTYLE, ex);
        let child = GetWindow(hwnd, GW_CHILD);
        if child.0 != 0 {
            ShowWindow(child, SW_SHOWNOACTIVATE);
        }
        RedrawWindow(hwnd, None, HRGN(0), RDW_INVALIDATE | RDW_ALLCHILDREN);
    }
    Ok(())
}

pub fn paint(
    window: &WebviewWindow,
    width: u32,
    height: u32,
    rgba: &[u8],
    opacity: u8,
) -> Result<(), String> {
    if !crate::win7_surface::minimal_enabled() {
        return Ok(());
    }
    if width == 0
        || height == 0
        || width > 4096
        || height > 4096
        || u64::from(width) * u64::from(height) > 1_048_576
        || rgba.len() != width as usize * height as usize * 4
    {
        return Err("invalid bubble bitmap".into());
    }
    let handle = window.hwnd().map_err(|e| e.to_string())?;
    let _ = APP.set(window.app_handle().clone());
    let hwnd = HWND(handle.0 as isize);
    let mut guard = FRAME.lock().map_err(|_| "bubble frame unavailable")?;
    let hovered = guard.as_ref().is_some_and(|frame| frame.hovered);
    let frame = Frame {
        width,
        height,
        pixels: rgba.to_vec(),
        opacity,
        scale: window.scale_factor().unwrap_or(1.0),
        hovered,
    };
    let output = draw_handle(&frame);
    *guard = Some(frame);
    drop(guard);
    let result = unsafe { present(hwnd, width, height, &output, opacity) };
    if result.is_err() {
        let _ = restore(window);
        let _ = crate::win7_surface::apply_bubble_alpha(hwnd);
    }
    result
}

unsafe fn present(
    hwnd: HWND,
    width: u32,
    height: u32,
    rgba: &[u8],
    opacity: u8,
) -> Result<(), String> {
    let dc = CreateCompatibleDC(HDC(0));
    if dc.0 == 0 {
        return Err("bubble bitmap DC unavailable".into());
    }
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    let bitmap = match CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, HANDLE(0), 0) {
        Ok(bitmap) => bitmap,
        Err(error) => {
            DeleteDC(dc);
            return Err(error.to_string());
        }
    };
    let pixels = std::slice::from_raw_parts_mut(bits as *mut u8, rgba.len());
    for (src, dst) in rgba.chunks_exact(4).zip(pixels.chunks_exact_mut(4)) {
        let a = if src[3] == 0 {
            0
        } else {
            ((u16::from(src[3]) * u16::from(opacity) + 50) / 100).max(1)
        };
        dst[0] = ((u16::from(src[2]) * a + 127) / 255) as u8;
        dst[1] = ((u16::from(src[1]) * a + 127) / 255) as u8;
        dst[2] = ((u16::from(src[0]) * a + 127) / 255) as u8;
        dst[3] = a as u8;
    }
    let previous = SelectObject(dc, bitmap);
    if !ACTIVE.swap(true, Ordering::Relaxed) {
        // UpdateLayeredWindow cannot follow SetLayeredWindowAttributes
        // until the layered style is reset. Hide the child WebView surface;
        // it continues delivering data and measuring text off screen.
        SetTimer(hwnd, HOVER_TIMER, 100, None);
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE);
        SetWindowLongW(hwnd, GWL_EXSTYLE, ex & !(WS_EX_LAYERED.0 as i32));
        SetWindowLongW(hwnd, GWL_EXSTYLE, ex | WS_EX_LAYERED.0 as i32);
        let child = GetWindow(hwnd, GW_CHILD);
        if child.0 != 0 {
            ShowWindow(child, SW_HIDE);
        }
    }
    let size = SIZE {
        cx: width as i32,
        cy: height as i32,
    };
    let origin = POINT::default();
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    let result = UpdateLayeredWindow(
        hwnd,
        HDC(0),
        None,
        Some(&size),
        dc,
        Some(&origin),
        COLORREF(0),
        Some(&blend),
        ULW_ALPHA,
    )
    .map_err(|error| error.to_string());
    SelectObject(dc, previous);
    DeleteObject(bitmap);
    DeleteDC(dc);
    result
}

pub unsafe fn pointer_message(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> Option<LRESULT> {
    if !active() {
        return None;
    }
    let x = (lparam.0 as u16) as i16 as i32;
    let y = ((lparam.0 >> 16) as u16) as i16 as i32;
    match message {
        WM_SETCURSOR => {
            if let Ok(cursor) = LoadCursorW(None, IDC_SIZEALL) {
                SetCursor(cursor);
            }
            Some(LRESULT(1))
        }
        WM_TIMER if wparam.0 == HOVER_TIMER => {
            refresh_hover(hwnd);
            Some(LRESULT(0))
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            let mut rect = windows::Win32::Foundation::RECT::default();
            let _ = GetWindowRect(hwnd, &mut rect);
            POINTER.lock().ok()?.0 =
                Some((rect.left + x, rect.top + y, rect.left, rect.top, false));
            SetCapture(hwnd);
            Some(LRESULT(0))
        }
        WM_MOUSEMOVE if wparam.0 & 1 != 0 => {
            let mut pointer = POINTER.lock().ok()?;
            if let Some((sx, sy, wx, wy, moved)) = pointer.0 {
                let mut rect = windows::Win32::Foundation::RECT::default();
                let _ = GetWindowRect(hwnd, &mut rect);
                let dx = rect.left + x - sx;
                let dy = rect.top + y - sy;
                if moved || dx.abs() >= 4 || dy.abs() >= 4 {
                    pointer.0 = Some((sx, sy, wx, wy, true));
                    pointer.1 = None;
                    drop(pointer);
                    // Move directly while captured. Tao's no-activate popup
                    // procedure does not reliably enter a caption drag on Win7.
                    let _ = SetWindowPos(
                        hwnd,
                        HWND(0),
                        wx + dx,
                        wy + dy,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            }
            Some(LRESULT(0))
        }
        WM_LBUTTONUP => {
            let _ = ReleaseCapture();
            let mut pointer = POINTER.lock().ok()?;
            let down = pointer.0.take();
            if down.is_none() {
                return Some(LRESULT(0));
            }
            if down.is_some_and(|(_, _, _, _, moved)| moved) {
                pointer.1 = None;
                drop(pointer);
                if let Some(app) = APP.get().cloned() {
                    tauri::async_runtime::spawn(async move {
                        let _ = crate::save_bubble_position(app).await;
                    });
                }
                return Some(LRESULT(0));
            }
            let now = Instant::now();
            let double = pointer.1.is_some_and(|(at, sx, sy)| {
                now.duration_since(at).as_millis() <= u128::from(GetDoubleClickTime())
                    && (sx - x).abs() <= 4
                    && (sy - y).abs() <= 4
            });
            pointer.1 = if double { None } else { Some((now, x, y)) };
            drop(pointer);
            if double {
                if let Some(app) = APP.get().cloned() {
                    tauri::async_runtime::spawn(async move {
                        let _ = crate::open_manager(app).await;
                    });
                }
            }
            Some(LRESULT(0))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn handle_appears_only_on_hover_without_covering_prices() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let width = (100.0 * scale) as u32;
            let height = (80.0 * scale) as u32;
            let mut frame = Frame {
                width,
                height,
                pixels: vec![0; (width * height * 4) as usize],
                opacity: 100,
                scale,
                hovered: false,
            };
            let idle = draw_handle(&frame);
            assert_eq!(
                &idle[..(18.0 * scale).round() as usize * width as usize * 4],
                &frame.pixels[..(18.0 * scale).round() as usize * width as usize * 4]
            );
            assert!(
                idle[((18.0 * scale).round() as usize * width as usize * 4)..]
                    .chunks_exact(4)
                    .all(|p| p[3] == 1)
            );
            frame.hovered = true;
            let output = draw_handle(&frame);
            assert!(output.chunks_exact(4).any(|pixel| pixel[3] != 0));
            let price_start = (18.0 * scale).round() as usize * width as usize * 4;
            assert_eq!(&output[price_start..], &idle[price_start..]);
            assert_eq!(output[3], 0);
        }
    }
}
