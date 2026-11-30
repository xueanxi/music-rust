//! Small Win32 helpers shared by the platform modules.

use std::ffi::OsStr;
use std::path::Path;

use windows::core::Error;

/// NUL-terminated UTF-16 for a filesystem path.
pub(crate) fn to_wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    let mut wide: Vec<u16> = OsStr::new(path.as_os_str()).encode_wide().collect();
    wide.push(0);
    wide
}

/// Extract the `Win32` error code from the HRESULT a `windows` call returned.
///
/// `windows` wraps `GetLastError()` as `HRESULT_FROM_WIN32(code)`, so the low
/// 16 bits carry the real code (e.g. `5`, `32`, `2`).
pub(crate) fn win32_code(err: &Error) -> u32 {
    let hresult = err.code().0 as u32;
    if hresult & 0xFFFF_0000 == 0x8007_0000 {
        hresult & 0xFFFF
    } else {
        hresult
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn win32_codes_are_unwrapped_from_hresults() {
        let denied = Error::from(windows::Win32::Foundation::WIN32_ERROR(5));
        assert_eq!(win32_code(&denied), 5);

        let sharing = Error::from(windows::Win32::Foundation::WIN32_ERROR(32));
        assert_eq!(win32_code(&sharing), 32);
    }

    #[test]
    fn paths_are_nul_terminated_utf16() {
        let wide = to_wide(Path::new(r"C:\Music\晴天.mp3"));
        assert_eq!(wide.last(), Some(&0));
        assert!(wide.len() > 1);
        let text = String::from_utf16_lossy(&wide[..wide.len() - 1]);
        assert_eq!(text, r"C:\Music\晴天.mp3");
    }
}
