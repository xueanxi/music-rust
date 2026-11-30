//! Single-instance guard: named mutex + `instance.json` + activation message.
//!
//! The mutex name is `Local\music-rust-<fnv1a64(data_dir)>` (16 lowercase hex
//! digits). The hash is a fixed inline FNV-1a, not a dependency: it only has to
//! be stable for a given canonical data directory.
//!
//! This module never calls `SetForegroundWindow`; the sender only posts
//! `WM_APP_ACTIVATE` to the first instance, which owns any foreground policy.

use std::ffi::c_void;
use std::path::{Path, PathBuf};

use music_core::{AtomicWriter, RepoError};
use serde::{Deserialize, Serialize};
use tracing::{debug, warn};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND, LPARAM, WPARAM,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP, WM_CLOSE};

use crate::fs_atomic::Win32Writer;
use crate::util::win32_code;

/// Private message that asks the existing instance to come to the front.
pub const WM_APP_ACTIVATE: u32 = WM_APP + 1;

const INSTANCE_FILE: &str = "instance.json";
const WAIT_RETRIES: usize = 10;
const WAIT_DELAY_MS: u64 = 100;

/// Contents of `instance.json` (§10.4).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceInfo {
    pub pid: u32,
    /// `HWND` as an integer so the file stays JSON-portable.
    pub hwnd: usize,
    /// Unix seconds; useful for diagnosing a stale file.
    pub started_at: u64,
}

impl InstanceInfo {
    pub fn hwnd(&self) -> HWND {
        HWND(self.hwnd as *mut c_void)
    }
}

/// Result of [`acquire`].
pub enum AcquireResult {
    /// This process owns the mutex (or single-instance was disabled after a
    /// `CreateMutexW` failure, per §10.4).
    Acquired(SingleInstance),
    /// Another process owns the mutex and left a readable `instance.json`.
    AlreadyRunning(InstanceInfo),
}

impl std::fmt::Debug for AcquireResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Acquired(guard) => f.debug_tuple("Acquired").field(guard).finish(),
            Self::AlreadyRunning(info) => f.debug_tuple("AlreadyRunning").field(info).finish(),
        }
    }
}

/// Owns the named mutex for the lifetime of the process (or test).
pub struct SingleInstance {
    handle: Option<HANDLE>,
    data_dir: PathBuf,
}

impl SingleInstance {
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }
}

impl std::fmt::Debug for SingleInstance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SingleInstance")
            .field("data_dir", &self.data_dir)
            .field("has_mutex", &self.handle.is_some())
            .finish()
    }
}

impl Drop for SingleInstance {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            unsafe {
                let _ = CloseHandle(handle);
            }
        }
    }
}

/// Try to become the first instance for `data_dir`.
///
/// A `CreateMutexW` failure is logged and treated as "single instance disabled":
/// the app continues rather than exiting silently (§10.4). If the mutex exists
/// but `instance.json` cannot be read, the caller gets an `Acquired` guard
/// without a mutex, matching the "start normally after retries" rule.
pub fn acquire(data_dir: &Path) -> AcquireResult {
    let name = mutex_name(data_dir);
    let wide = to_wide(&name);

    let handle = match unsafe { CreateMutexW(None, false, PCWSTR(wide.as_ptr())) } {
        Ok(handle) => handle,
        Err(err) => {
            warn!(
                error = %err,
                code = win32_code(&err),
                mutex = %name,
                "CreateMutexW failed; continuing without single-instance protection"
            );
            return AcquireResult::Acquired(SingleInstance {
                handle: None,
                data_dir: data_dir.to_path_buf(),
            });
        }
    };

    let already_exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    if !already_exists {
        return AcquireResult::Acquired(SingleInstance {
            handle: Some(handle),
            data_dir: data_dir.to_path_buf(),
        });
    }

    // The mutex is not ours; close our handle and hand over the running info.
    unsafe {
        let _ = CloseHandle(handle);
    }
    match read_instance(data_dir) {
        Some(info) => AcquireResult::AlreadyRunning(info),
        None => {
            warn!(
                mutex = %name,
                "instance mutex exists but instance.json is unreadable; starting normally"
            );
            AcquireResult::Acquired(SingleInstance {
                handle: None,
                data_dir: data_dir.to_path_buf(),
            })
        }
    }
}

/// Atomic `instance.json` write through the same [`Win32Writer`] as data files.
pub fn write_instance(data_dir: &Path, info: &InstanceInfo) -> Result<(), RepoError> {
    let bytes = serde_json::to_vec(info).map_err(|err| {
        warn!(error = %err, "could not serialize instance.json");
        RepoError::Write
    })?;
    Win32Writer::new().save(&instance_path(data_dir), &bytes)
}

/// Read `instance.json`, returning `None` for missing/corrupt files.
pub fn read_instance(data_dir: &Path) -> Option<InstanceInfo> {
    let path = instance_path(data_dir);
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(err) => {
            debug!(path = %path.display(), error = %err, "instance.json is not readable yet");
            return None;
        }
    };
    match serde_json::from_slice::<InstanceInfo>(&bytes) {
        Ok(info) => Some(info),
        Err(err) => {
            warn!(path = %path.display(), error = %err, "instance.json is corrupt");
            None
        }
    }
}

/// Delete `instance.json` on a clean exit.
pub fn clear_instance(data_dir: &Path) {
    let path = instance_path(data_dir);
    match std::fs::remove_file(&path) {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => warn!(path = %path.display(), error = %err, "could not remove instance.json"),
    }
}

/// Poll `instance.json` for up to 10 x 100 ms (§10.4).
pub fn wait_for_instance(data_dir: &Path) -> Option<InstanceInfo> {
    for attempt in 0..WAIT_RETRIES {
        if let Some(info) = read_instance(data_dir) {
            return Some(info);
        }
        if attempt + 1 < WAIT_RETRIES {
            std::thread::sleep(std::time::Duration::from_millis(WAIT_DELAY_MS));
        }
    }
    None
}

/// Ask the first instance to activate itself. Never foregrounds from here.
/// Ask a window to close (WM_CLOSE) without touching the mouse or keyboard.
///
/// Used by the process E2E tests so they exercise the same path as the user's
/// Alt+F4 / title-bar X. Returns `false` for a null handle.
pub fn request_close_raw(hwnd: usize) -> bool {
    if hwnd == 0 {
        return false;
    }
    let hwnd = HWND(hwnd as *mut core::ffi::c_void);
    unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)).is_ok() }
}

/// [`activate`] for callers that only have the integer stored in
/// `instance.json` (keeps `music-app` free of `windows` types).
pub fn activate_raw(hwnd: usize) -> bool {
    if hwnd == 0 {
        return false;
    }
    activate(HWND(hwnd as *mut core::ffi::c_void))
}

pub fn activate(hwnd: HWND) -> bool {
    if hwnd.0.is_null() {
        return false;
    }
    match unsafe { PostMessageW(Some(hwnd), WM_APP_ACTIVATE, WPARAM(0), LPARAM(0)) } {
        Ok(()) => true,
        Err(err) => {
            warn!(error = %err, "PostMessageW(WM_APP_ACTIVATE) failed");
            false
        }
    }
}

/// Full `Local\music-rust-<16 hex>` mutex name for a data directory.
pub fn mutex_name(data_dir: &Path) -> String {
    format!(
        r"Local\music-rust-{:016x}",
        fnv1a64(canonical_dir(data_dir).as_bytes())
    )
}

/// Exposed for diagnostics/tests: canonical, lowercased directory key.
pub fn canonical_dir(data_dir: &Path) -> String {
    let path = std::fs::canonicalize(data_dir)
        .or_else(|_| std::path::absolute(data_dir))
        .unwrap_or_else(|_| data_dir.to_path_buf());
    let mut text = path.to_string_lossy().replace('/', r"\");
    while text.len() > 3 && text.ends_with('\\') {
        text.pop();
    }
    text.to_lowercase()
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut hash = OFFSET_BASIS;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(PRIME);
    }
    hash
}

fn instance_path(data_dir: &Path) -> PathBuf {
    data_dir.join(INSTANCE_FILE)
}

fn to_wide(value: &str) -> Vec<u16> {
    let mut wide: Vec<u16> = value.encode_utf16().collect();
    wide.push(0);
    wide
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(hwnd: usize) -> InstanceInfo {
        InstanceInfo {
            pid: std::process::id(),
            hwnd,
            started_at: 1_700_000_000,
        }
    }

    #[test]
    fn same_data_dir_second_acquire_is_already_running() {
        let dir = tempfile::tempdir().expect("tempdir");
        let first = acquire(dir.path());
        let AcquireResult::Acquired(guard) = first else {
            panic!("first acquire must win: {first:?}");
        };
        write_instance(dir.path(), &info(4242)).expect("write instance");

        let second = acquire(dir.path());
        match second {
            AcquireResult::AlreadyRunning(found) => assert_eq!(found, info(4242)),
            AcquireResult::Acquired(_) => panic!("second acquire must see the mutex"),
        }
        drop(guard);
    }

    #[test]
    fn different_data_dirs_are_independent() {
        let first_dir = tempfile::tempdir().expect("first tempdir");
        let second_dir = tempfile::tempdir().expect("second tempdir");

        let first = acquire(first_dir.path());
        let second = acquire(second_dir.path());

        assert!(
            matches!(first, AcquireResult::Acquired(_)),
            "first dir must acquire"
        );
        assert!(
            matches!(second, AcquireResult::Acquired(_)),
            "second dir must acquire"
        );
    }

    #[test]
    fn mutex_name_is_local_and_sixteen_hex_digits() {
        let dir = tempfile::tempdir().expect("tempdir");
        let name = mutex_name(dir.path());
        let suffix = name
            .strip_prefix(r"Local\music-rust-")
            .expect("fixed prefix");
        assert_eq!(suffix.len(), 16, "sha1/mutex suffix is 16 hex digits");
        assert!(suffix.chars().all(|c| c.is_ascii_hexdigit()));

        let same = mutex_name(dir.path());
        assert_eq!(name, same, "same dir must hash equally");
    }

    #[test]
    fn different_dirs_get_different_mutexes() {
        let a = tempfile::tempdir().expect("a");
        let b = tempfile::tempdir().expect("b");
        assert_ne!(mutex_name(a.path()), mutex_name(b.path()));
    }

    #[test]
    fn instance_json_round_trips_atomically() {
        let dir = tempfile::tempdir().expect("tempdir");
        write_instance(dir.path(), &info(99)).expect("write");

        let path = instance_path(dir.path());
        assert!(path.exists());
        assert!(!path.with_extension("json.tmp").exists());
        assert_eq!(read_instance(dir.path()), Some(info(99)));

        clear_instance(dir.path());
        assert!(!path.exists());
        assert_eq!(read_instance(dir.path()), None);
    }

    #[test]
    fn corrupt_instance_json_is_none() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(instance_path(dir.path()), b"not json").expect("seed");
        assert_eq!(read_instance(dir.path()), None);
    }

    #[test]
    fn null_hwnd_cannot_be_activated() {
        assert!(!activate(HWND(std::ptr::null_mut())));
    }

    #[test]
    fn activate_message_is_in_the_private_range() {
        assert_eq!(WM_APP_ACTIVATE, WM_APP + 1);
    }
}
