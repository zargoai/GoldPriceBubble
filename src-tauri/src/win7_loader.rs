//! Compatibility for DLL search flags absent from an unpatched Windows 7 SP1.
//! This callback can run during CRT initialization: do not allocate or use TLS.

use std::ffi::c_void;

type LoadLibraryFn = unsafe extern "system" fn(*const u16, isize, u32) -> isize;
const SEARCH_FLAGS: u32 = 0x1f00;
const SEARCH_SYSTEM32: u32 = 0x800;

#[link(name = "kernel32")]
extern "system" {
    fn GetModuleHandleW(name: *const u16) -> isize;
    fn GetProcAddress(module: isize, name: *const u8) -> *const c_void;
    fn GetLastError() -> u32;
    fn SetLastError(error: u32);
    fn GetSystemDirectoryW(buffer: *mut u16, size: u32) -> u32;
}

fn absolute(path: &[u16]) -> bool {
    (path.len() > 2 && path[1] == b':' as u16 && matches!(path[2], 47 | 92))
        || (path.len() > 1 && path[0] == 92 && path[1] == 92)
}

fn fallback_path(name: &[u16], flags: u32, system: &[u16], out: &mut [u16]) -> bool {
    let bare_name = !name.iter().any(|c| matches!(*c, 47 | 58 | 92));
    if flags & SEARCH_SYSTEM32 != 0 && bare_name {
        if name.is_empty() || system.is_empty() || system.len() + name.len() + 2 > out.len() {
            return false;
        }
        out[..system.len()].copy_from_slice(system);
        out[system.len()] = 92;
        out[system.len() + 1..system.len() + 1 + name.len()].copy_from_slice(name);
        out[system.len() + 1 + name.len()] = 0;
        true
    } else if absolute(name) && name.len() < out.len() {
        out[..name.len()].copy_from_slice(name);
        out[name.len()] = 0;
        true
    } else {
        false
    }
}

unsafe extern "system" fn compatible_load_library(
    name: *const u16,
    file: isize,
    flags: u32,
) -> isize {
    let kernel_name = [107, 101, 114, 110, 101, 108, 51, 50, 46, 100, 108, 108, 0];
    let kernel = GetModuleHandleW(kernel_name.as_ptr());
    let address = GetProcAddress(kernel, b"LoadLibraryExW\0".as_ptr());
    if address.is_null() {
        SetLastError(127);
        return 0;
    }
    let native: LoadLibraryFn = std::mem::transmute(address);
    let result = native(name, file, flags);
    let error = GetLastError();
    if result != 0
        || name.is_null()
        || file != 0
        || flags & SEARCH_FLAGS == 0
        || !matches!(error, 50 | 87)
        || !GetProcAddress(kernel, b"AddDllDirectory\0".as_ptr()).is_null()
    {
        SetLastError(error);
        return result;
    }
    let mut len = 0;
    while len < 32767 && *name.add(len) != 0 {
        len += 1;
    }
    if len == 32767 {
        SetLastError(206);
        return 0;
    }
    let mut system = [0u16; 32768];
    let system_len = GetSystemDirectoryW(system.as_mut_ptr(), system.len() as u32) as usize;
    let mut path = [0u16; 32768];
    if system_len == 0
        || system_len >= system.len()
        || !fallback_path(
            std::slice::from_raw_parts(name, len),
            flags,
            &system[..system_len],
            &mut path,
        )
    {
        SetLastError(error);
        return 0;
    }
    native(path.as_ptr(), file, (flags & !SEARCH_FLAGS) | 8)
}

// Override the static loader's import without modifying any system DLL or the
// runtime itself. Mainline Windows builds never compile this compatibility path.
#[used]
#[no_mangle]
pub static __imp_LoadLibraryExW: LoadLibraryFn = compatible_load_library;

#[cfg(test)]
mod tests {
    use super::*;

    fn resolve(name: &str, flags: u32, capacity: usize) -> Option<String> {
        let mut out = vec![0; capacity];
        let name: Vec<_> = name.encode_utf16().collect();
        let system: Vec<_> = "C:\\Windows\\System32".encode_utf16().collect();
        fallback_path(&name, flags, &system, &mut out)
            .then(|| String::from_utf16(&out[..out.iter().position(|c| *c == 0).unwrap()]).unwrap())
    }

    #[test]
    fn system_lookup_uses_absolute_system_directory() {
        assert_eq!(
            resolve("version.dll", SEARCH_SYSTEM32, 128).as_deref(),
            Some("C:\\Windows\\System32\\version.dll")
        );
    }

    #[test]
    fn runtime_lookup_preserves_absolute_unicode_path() {
        let path = "D:\\软件\\GoldPrice\\EmbeddedBrowserWebView.dll";
        assert_eq!(resolve(path, 0x1100, 128).as_deref(), Some(path));
    }

    #[test]
    fn fallback_rejects_relative_paths_and_short_buffers() {
        for path in ["..\\version.dll", "subdir/version.dll", "C:version.dll", ""] {
            assert!(resolve(path, SEARCH_SYSTEM32, 128).is_none());
        }
        assert!(resolve("version.dll", 0x100, 128).is_none());
        assert!(resolve("version.dll", SEARCH_SYSTEM32, 8).is_none());
    }
}
