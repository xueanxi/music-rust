//! Folder picker built on `IFileOpenDialog`.
//!
//! COM is initialized per call and uninitialized on the way out. Cancelling the
//! dialog is not an error: it returns an empty vector. No tests call this
//! function because it would open a visible dialog.

use std::ffi::c_void;
use std::path::PathBuf;

use tracing::{debug, warn};
use windows::core::Result;
use windows::Win32::Foundation::{ERROR_CANCELLED, HWND, RPC_E_CHANGED_MODE, S_FALSE, S_OK};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Shell::{
    FileOpenDialog, IFileOpenDialog, IShellItem, FOS_ALLOWMULTISELECT, FOS_FORCEFILESYSTEM,
    FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
};

use crate::util::win32_code;

/// Show the folder picker. `parent` owns the dialog when given.
///
/// Cancel, COM failure and dialog failure all yield an empty vector; a partial
/// result (some items unreadable) yields the readable folders.
pub fn pick_folders(parent: Option<HWND>) -> Vec<PathBuf> {
    let Some(_com) = ComApartment::init() else {
        return Vec::new();
    };

    match pick_folders_inner(parent) {
        Ok(paths) => paths,
        Err(err) => {
            if win32_code(&err) == ERROR_CANCELLED.0 {
                debug!("folder picker cancelled");
            } else {
                warn!(error = %err, "folder picker failed");
            }
            Vec::new()
        }
    }
}

fn pick_folders_inner(parent: Option<HWND>) -> Result<Vec<PathBuf>> {
    let dialog: IFileOpenDialog =
        unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)? };

    let options = unsafe { dialog.GetOptions()? };
    unsafe {
        dialog.SetOptions(options | FOS_PICKFOLDERS | FOS_ALLOWMULTISELECT | FOS_FORCEFILESYSTEM)?
    };

    unsafe { dialog.Show(parent)? };

    let results = unsafe { dialog.GetResults()? };
    let count = unsafe { results.GetCount()? };
    let mut paths = Vec::with_capacity(count as usize);
    for index in 0..count {
        let item: IShellItem = unsafe { results.GetItemAt(index)? };
        let name = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH)? };
        let text = unsafe { name.to_string() };
        // The string is allocated by the shell with CoTaskMemAlloc.
        unsafe { CoTaskMemFree(Some(name.0 as *const c_void)) };
        match text {
            Ok(text) if !text.is_empty() => paths.push(PathBuf::from(text)),
            Ok(_) => {}
            Err(err) => warn!(index, error = %err, "folder picker item had no path"),
        }
    }
    Ok(paths)
}

/// Balanced `CoInitializeEx`/`CoUninitialize` for one picker call.
struct ComApartment {
    owned: bool,
}

impl ComApartment {
    fn init() -> Option<Self> {
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if hr == S_OK || hr == S_FALSE {
            return Some(Self { owned: true });
        }
        if hr == RPC_E_CHANGED_MODE {
            // COM is already initialized in another mode; the shell dialog can
            // still run, but this call must not uninitialize the apartment.
            debug!("COM already initialized in a different apartment");
            return Some(Self { owned: false });
        }
        warn!(hresult = ?hr, "CoInitializeEx failed; folder picker disabled");
        None
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        if self.owned {
            unsafe { CoUninitialize() };
        }
    }
}
