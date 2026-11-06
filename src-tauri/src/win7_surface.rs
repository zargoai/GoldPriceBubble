use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use tauri::WebviewWindow;
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    Graphics::Gdi::{RedrawWindow, HRGN, RDW_ALLCHILDREN, RDW_INVALIDATE},
    UI::{
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::{
            GetWindowLongW, SetWindowLongW, SetWindowPos, GWL_EXSTYLE, GWL_STYLE, STYLESTRUCT,
            SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
            WM_EXITSIZEMOVE, WM_NCACTIVATE, WM_NCDESTROY, WM_NCPAINT, WM_STYLECHANGING, WS_BORDER,
            WS_CAPTION, WS_CLIPCHILDREN, WS_DLGFRAME, WS_EX_CLIENTEDGE, WS_EX_DLGMODALFRAME,
            WS_EX_STATICEDGE, WS_EX_WINDOWEDGE,
        },
    },
};

const SUBCLASS_ID: usize = 0x47505346;
static BUBBLE_MINIMAL: AtomicBool = AtomicBool::new(false);
static BUBBLE_ALPHA: AtomicU8 = AtomicU8::new(255);

pub fn minimal_enabled() -> bool {
    BUBBLE_MINIMAL.load(Ordering::Relaxed)
}

pub fn apply_bubble_alpha(hwnd: HWND) -> Result<(), String> {
    if crate::win7_bubble_bitmap::active() {
        return Ok(());
    }
    use windows::Win32::{
        Foundation::COLORREF,
        UI::WindowsAndMessaging::{SetLayeredWindowAttributes, LWA_ALPHA, LWA_COLORKEY},
    };
    let minimal = BUBBLE_MINIMAL.load(Ordering::Relaxed);
    unsafe {
        SetLayeredWindowAttributes(
            hwnd,
            COLORREF(0x00030201),
            if minimal {
                BUBBLE_ALPHA.load(Ordering::Relaxed)
            } else {
                255
            },
            if minimal {
                LWA_ALPHA | LWA_COLORKEY
            } else {
                LWA_ALPHA
            },
        )
        .map_err(|error| error.to_string())
    }
}

pub fn sync_bubble_surface(
    window: &WebviewWindow,
    minimal: bool,
    opacity: u8,
    width: Option<u32>,
    height: Option<u32>,
    radius: Option<u32>,
) -> Result<(), String> {
    if !minimal {
        crate::win7_bubble_bitmap::restore(window)?;
    }
    let handle = window.hwnd().map_err(|error| error.to_string())?;
    // A color key works on the classic desktop without DWM per-pixel alpha.
    // Match the opaque WebView backing color and CSS; neither black nor white
    // is used as the key so both selectable text colors remain visible.
    let color = if minimal {
        tauri::window::Color(1, 2, 3, 255)
    } else {
        tauri::window::Color(0, 0, 0, 0)
    };
    window
        .set_background_color(Some(color))
        .map_err(|error| error.to_string())?;
    BUBBLE_MINIMAL.store(minimal, Ordering::Relaxed);
    BUBBLE_ALPHA.store(((opacity as u16 * 255 + 50) / 100) as u8, Ordering::Relaxed);
    let hwnd = HWND(handle.0 as isize);
    unsafe {
        use windows::Win32::{
            Foundation::RECT, Graphics::Gdi::*, UI::WindowsAndMessaging::GetWindowRect,
        };
        if minimal {
            SetWindowRgn(hwnd, HRGN(0), true);
        } else {
            let mut rect = RECT::default();
            let _ = GetWindowRect(hwnd, &mut rect);
            let w = width
                .unwrap_or((rect.right - rect.left - 2).max(1) as u32)
                .clamp(1, 8192) as i32;
            let h = height
                .unwrap_or((rect.bottom - rect.top - 2).max(1) as u32)
                .clamp(1, 8192) as i32;
            let r = radius
                .unwrap_or((16.0 * window.scale_factor().unwrap_or(1.0)).round() as u32)
                .min(1024) as i32;
            let region = CreateRoundRectRgn(0, 0, w + 1, h + 1, r * 2, r * 2);
            let current = CreateRectRgn(0, 0, 0, 0);
            let same = GetWindowRgn(hwnd, current).0 != 0 && EqualRgn(current, region).as_bool();
            DeleteObject(current);
            if same || SetWindowRgn(hwnd, region, true) == 0 {
                DeleteObject(region);
            }
        }
    }
    apply_bubble_alpha(hwnd)
}

unsafe extern "system" fn surface_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    if message == WM_STYLECHANGING && wparam.0 as i32 == GWL_STYLE.0 {
        // Tao rebuilds window styles for sizing/maximize/show operations.
        // Preserve clipping across those updates, not just at installation.
        let style = &mut *(lparam.0 as *mut STYLESTRUCT);
        style.styleNew =
            (style.styleNew | WS_CLIPCHILDREN.0) & !(WS_CAPTION.0 | WS_BORDER.0 | WS_DLGFRAME.0);
    }
    if message == WM_STYLECHANGING && wparam.0 as i32 == GWL_EXSTYLE.0 {
        let style = &mut *(lparam.0 as *mut STYLESTRUCT);
        style.styleNew &=
            !(WS_EX_DLGMODALFRAME.0 | WS_EX_WINDOWEDGE.0 | WS_EX_CLIENTEDGE.0 | WS_EX_STATICEDGE.0);
    }
    // WebView2 109 may ask the default procedure to paint a classic caption
    // during activation, even when the manager uses a custom title bar.
    if message == WM_NCACTIVATE {
        return LRESULT(1);
    }
    if message == WM_NCPAINT {
        return LRESULT(0);
    }
    if message == WM_NCDESTROY {
        RemoveWindowSubclass(hwnd, Some(surface_proc), id);
    }
    let result = DefSubclassProc(hwnd, message, wparam, lparam);
    if message == WM_EXITSIZEMOVE {
        // Invalidate once after the native modal drag loop, without erasing the
        // WebView backing surface or starting a continuous repaint timer.
        RedrawWindow(hwnd, None, HRGN(0), RDW_INVALIDATE | RDW_ALLCHILDREN);
    }
    result
}

pub fn install(window: &WebviewWindow) -> Result<(), String> {
    let handle = window.hwnd().map_err(|error| error.to_string())?;
    unsafe {
        let hwnd = HWND(handle.0 as isize);
        // The opaque top-level background must not erase its child WebView
        // during software-rendered moves/resizes on the classic desktop.
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        SetWindowLongW(
            hwnd,
            GWL_STYLE,
            ((style | WS_CLIPCHILDREN.0) & !(WS_CAPTION.0 | WS_BORDER.0 | WS_DLGFRAME.0)) as i32,
        );
        if !SetWindowSubclass(hwnd, Some(surface_proc), SUBCLASS_ID, 0).as_bool() {
            return Err("could not install Win7 surface subclass".into());
        }
        let _ = SetWindowPos(
            hwnd,
            HWND(0),
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
    Ok(())
}
