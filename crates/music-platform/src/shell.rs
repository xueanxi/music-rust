//! Shell integration: reveal a file in Explorer.
//!
//! `SHOpenFolderAndSelectItems` is the call Explorer's own "show in folder"
//! uses. It needs COM on the calling thread (provided by [`ComApartment`]) and
//! takes a shell item id list, so no command line is built and a path with
//! spaces or metacharacters needs no quoting. Opening Explorer creates a
//! visible window, so no automated test calls this; docs/manual-checks.md
//! MC-13 covers it by hand.

use std::path::Path;

use tracing::warn;
use windows::core::PCWSTR;
use windows::Win32::UI::Shell::{ILCreateFromPathW, ILFree, SHOpenFolderAndSelectItems};

use crate::com::ComApartment;
use crate::util::to_wide;

/// Open the folder containing `path` in Explorer and select the file.
///
/// Returns `false` when COM or the shell rejected the request (for example the
/// file and its folder are both gone); the caller decides how to tell the
/// user.
pub fn reveal_in_explorer(path: &Path) -> bool {
    let Some(_com) = ComApartment::init() else {
        return false;
    };
    let wide = to_wide(path);
    // SAFETY: `wide` is NUL-terminated and outlives the call; the returned
    // item id list is owned by us and freed below.
    let pidl = unsafe { ILCreateFromPathW(PCWSTR(wide.as_ptr())) };
    if pidl.is_null() {
        warn!(path = %path.display(), "could not turn the path into a shell item");
        return false;
    }
    // SAFETY: `pidl` is a valid item id list for the duration of the call; the
    // shell copies what it needs before returning.
    let opened = unsafe { SHOpenFolderAndSelectItems(pidl as *const _, None, 0) };
    // SAFETY: `pidl` came from ILCreateFromPathW and is not used afterwards.
    unsafe { ILFree(Some(pidl as *const _)) };
    match opened {
        Ok(()) => true,
        Err(err) => {
            warn!(path = %path.display(), error = %err, "could not reveal the file in Explorer");
            false
        }
    }
}
