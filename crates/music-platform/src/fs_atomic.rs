//! Win32 implementation of the atomic write in `docs/architecture.md` §9.2.
//!
//! Sequence:
//! 1. write `path.tmp` with a `BufWriter`, `sync_all`, drop;
//! 2. when `path` exists, `ReplaceFileW(path, tmp, bak, IGNORE_MERGE_ERRORS)`:
//!    tmp becomes the new path and the old bytes are moved to `.bak`;
//! 3. when `path` is missing (or vanished between the check and step 2), fall
//!    back to `MoveFileExW(tmp, path, REPLACE_EXISTING | WRITE_THROUGH)`;
//! 4. both paths retry `ERROR_ACCESS_DENIED` / `ERROR_SHARING_VIOLATION` with
//!    20/40/80 ms backoff (three retries, four attempts total);
//! 5. on permanent failure remove the tmp file and return [`RepoError::Write`].

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use music_core::{AtomicWriter, RepoError};
use tracing::{debug, warn};
use windows::core::PCWSTR;
use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::Storage::FileSystem::{
    MoveFileExW, ReplaceFileW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    REPLACEFILE_IGNORE_MERGE_ERRORS,
};

use crate::util::{to_wide, win32_code};

/// Backoff between attempts, per §9.2.
pub const RETRY_DELAYS_MS: [u64; 3] = [20, 40, 80];

/// Attempts per install path: one initial try plus the three retries.
pub const INSTALL_ATTEMPTS: usize = RETRY_DELAYS_MS.len() + 1;

/// Errors that make an install call worth retrying.
const RETRYABLE_ERRORS: [u32; 2] = [5, 32]; // ACCESS_DENIED, SHARING_VIOLATION
const ERROR_FILE_NOT_FOUND_CODE: u32 = ERROR_FILE_NOT_FOUND.0;

/// Test seam: lets a test force failures without relying on ACLs/timing.
///
/// The policy is consulted before the real Win32 call; a synthetic error code is
/// returned as if the API had failed with that code.
#[derive(Clone, Debug, Default)]
pub struct FailPolicy {
    tmp_write_error: Option<u32>,
    /// Error code for the `n`-th `ReplaceFileW` attempt; `0` means "let it run".
    replace_script: Vec<u32>,
    /// When set, every `ReplaceFileW` attempt fails with this code.
    replace_always: Option<u32>,
    /// Error code for the `n`-th `MoveFileExW` attempt; `0` means "let it run".
    move_script: Vec<u32>,
    /// When set, every `MoveFileExW` attempt fails with this code.
    move_always: Option<u32>,
}

impl FailPolicy {
    /// No injected failures (production default).
    pub fn none() -> Self {
        Self::default()
    }

    /// Fail while writing `path.tmp`.
    pub fn fail_tmp_write(code: u32) -> Self {
        Self {
            tmp_write_error: Some(code),
            ..Self::default()
        }
    }

    /// Fail the first `n` `ReplaceFileW` attempts.
    pub fn fail_replaces(script: impl Into<Vec<u32>>) -> Self {
        Self {
            replace_script: script.into(),
            ..Self::default()
        }
    }

    /// Every `ReplaceFileW` attempt fails with `code`.
    pub fn always_fail_replaces(code: u32) -> Self {
        Self {
            replace_always: Some(code),
            ..Self::default()
        }
    }

    /// Fail the first `n` `MoveFileExW` attempts with the given codes.
    pub fn fail_moves(script: impl Into<Vec<u32>>) -> Self {
        Self {
            move_script: script.into(),
            ..Self::default()
        }
    }

    /// Every `MoveFileExW` attempt fails with `code`.
    pub fn always_fail_moves(code: u32) -> Self {
        Self {
            move_always: Some(code),
            ..Self::default()
        }
    }

    fn tmp_write_error(&self) -> Option<u32> {
        self.tmp_write_error
    }

    fn replace_error(&self, attempt: usize) -> Option<u32> {
        scripted(self.replace_always, &self.replace_script, attempt)
    }

    fn move_error(&self, attempt: usize) -> Option<u32> {
        scripted(self.move_always, &self.move_script, attempt)
    }
}

fn scripted(always: Option<u32>, script: &[u32], attempt: usize) -> Option<u32> {
    if let Some(code) = always {
        return Some(code);
    }
    script.get(attempt).copied().filter(|code| *code != 0)
}

/// Atomic writer backed by `ReplaceFileW` with a `MoveFileExW` fallback.
#[derive(Clone, Debug)]
pub struct Win32Writer {
    policy: FailPolicy,
    retry_delays_ms: [u64; 3],
}

impl Default for Win32Writer {
    fn default() -> Self {
        Self::new()
    }
}

impl Win32Writer {
    pub fn new() -> Self {
        Self {
            policy: FailPolicy::none(),
            retry_delays_ms: RETRY_DELAYS_MS,
        }
    }

    /// Writer with an injected [`FailPolicy`] (tests and fault injection).
    pub fn with_policy(policy: FailPolicy) -> Self {
        Self {
            policy,
            retry_delays_ms: RETRY_DELAYS_MS,
        }
    }

    /// Override the backoff, mainly to keep failure tests fast.
    pub fn with_retry_delays_ms(mut self, delays: [u64; 3]) -> Self {
        self.retry_delays_ms = delays;
        self
    }

    fn save_inner(&self, path: &Path, bytes: &[u8]) -> Result<(), RepoError> {
        let tmp = tmp_path(path);
        let bak = bak_path(path);

        if let Some(code) = self.policy.tmp_write_error() {
            warn!(
                code,
                tmp = %tmp.display(),
                "atomic write: injected tmp write failure"
            );
            cleanup_tmp(&tmp);
            return Err(RepoError::Write);
        }

        if let Err(err) = write_tmp(&tmp, bytes) {
            warn!(error = %err, tmp = %tmp.display(), "atomic write: tmp write failed");
            cleanup_tmp(&tmp);
            return Err(RepoError::Write);
        }

        if path.exists() {
            match self.replace_into_place(&tmp, path, &bak) {
                Ok(()) => return Ok(()),
                Err(Install::NotFound) => {
                    debug!(
                        path = %path.display(),
                        "atomic write: target vanished, falling back to MoveFileExW"
                    );
                }
                Err(Install::Failed) => {
                    cleanup_tmp(&tmp);
                    return Err(RepoError::Write);
                }
            }
        }

        self.move_into_place(&tmp, path)
    }

    /// Replace `path` with `tmp`, keeping the old bytes in `bak`.
    fn replace_into_place(&self, tmp: &Path, path: &Path, bak: &Path) -> Result<(), Install> {
        let mut last_code = 0;
        for attempt in 0..INSTALL_ATTEMPTS {
            let code = match self.policy.replace_error(attempt) {
                Some(code) => code,
                None => match replace_file(path, tmp, bak) {
                    Ok(()) => return Ok(()),
                    Err(code) => code,
                },
            };
            last_code = code;

            if code == ERROR_FILE_NOT_FOUND_CODE {
                return Err(Install::NotFound);
            }
            if !RETRYABLE_ERRORS.contains(&code) {
                warn!(
                    code,
                    attempt = attempt + 1,
                    path = %path.display(),
                    "atomic write: non-retryable ReplaceFileW failure"
                );
                return Err(Install::Failed);
            }
            if attempt + 1 == INSTALL_ATTEMPTS {
                warn!(
                    code,
                    attempts = INSTALL_ATTEMPTS,
                    path = %path.display(),
                    "atomic write: ReplaceFileW still failing after retries"
                );
                return Err(Install::Failed);
            }
            self.backoff(attempt, code, "ReplaceFileW");
        }

        warn!(
            code = last_code,
            path = %path.display(),
            "atomic write: ReplaceFileW failed"
        );
        Err(Install::Failed)
    }

    fn move_into_place(&self, tmp: &Path, path: &Path) -> Result<(), RepoError> {
        for attempt in 0..INSTALL_ATTEMPTS {
            let code = match self.policy.move_error(attempt) {
                Some(code) => code,
                None => match move_file(tmp, path) {
                    Ok(()) => return Ok(()),
                    Err(code) => code,
                },
            };

            if !RETRYABLE_ERRORS.contains(&code) {
                warn!(
                    code,
                    attempt = attempt + 1,
                    path = %path.display(),
                    "atomic write: non-retryable MoveFileExW failure"
                );
                break;
            }
            if attempt + 1 == INSTALL_ATTEMPTS {
                warn!(
                    code,
                    attempts = INSTALL_ATTEMPTS,
                    path = %path.display(),
                    "atomic write: MoveFileExW still failing after retries"
                );
                break;
            }
            self.backoff(attempt, code, "MoveFileExW");
        }

        cleanup_tmp(tmp);
        Err(RepoError::Write)
    }

    fn backoff(&self, attempt: usize, code: u32, api: &str) {
        let delay = self.retry_delays_ms[attempt];
        debug!(
            code,
            attempt = attempt + 1,
            delay_ms = delay,
            api,
            "atomic write: retrying"
        );
        if delay > 0 {
            std::thread::sleep(Duration::from_millis(delay));
        }
    }
}

/// Why `ReplaceFileW` did not install the new file.
enum Install {
    /// The target disappeared; `MoveFileExW` is the correct fallback.
    NotFound,
    /// A real (retryable or not) failure; abort the save.
    Failed,
}

impl AtomicWriter for Win32Writer {
    fn save(&self, path: &Path, bytes: &[u8]) -> Result<(), RepoError> {
        self.save_inner(path, bytes)
    }
}

fn write_tmp(tmp: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let file = File::create(tmp)?;
    let mut writer = BufWriter::new(file);
    writer.write_all(bytes)?;
    writer.flush()?;
    let file = writer.into_inner().map_err(std::io::Error::other)?;
    file.sync_all()?;
    drop(file);
    Ok(())
}

fn replace_file(path: &Path, tmp: &Path, bak: &Path) -> Result<(), u32> {
    let path = to_wide(path);
    let tmp = to_wide(tmp);
    let bak = to_wide(bak);
    unsafe {
        ReplaceFileW(
            PCWSTR(path.as_ptr()),
            PCWSTR(tmp.as_ptr()),
            PCWSTR(bak.as_ptr()),
            REPLACEFILE_IGNORE_MERGE_ERRORS,
            None,
            None,
        )
    }
    .map_err(|err| win32_code(&err))
}

fn move_file(tmp: &Path, path: &Path) -> Result<(), u32> {
    let tmp = to_wide(tmp);
    let path = to_wide(path);
    unsafe {
        MoveFileExW(
            PCWSTR(tmp.as_ptr()),
            PCWSTR(path.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    }
    .map_err(|err| win32_code(&err))
}

fn cleanup_tmp(tmp: &Path) {
    if let Err(err) = std::fs::remove_file(tmp) {
        if err.kind() != std::io::ErrorKind::NotFound {
            debug!(error = %err, tmp = %tmp.display(), "atomic write: could not remove tmp");
        }
    }
}

fn tmp_path(path: &Path) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(".tmp");
    PathBuf::from(os)
}

fn bak_path(path: &Path) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(".bak");
    PathBuf::from(os)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn read(path: &Path) -> String {
        fs::read_to_string(path).expect("read target")
    }

    fn fast_writer(policy: FailPolicy) -> Win32Writer {
        Win32Writer::with_policy(policy).with_retry_delays_ms([0, 0, 0])
    }

    #[test]
    fn writes_new_bytes_and_keeps_old_bytes_in_bak() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("library.json");
        fs::write(&path, "old").expect("seed");

        Win32Writer::new()
            .save(&path, b"new")
            .expect("save succeeds");

        assert_eq!(read(&path), "new");
        assert_eq!(read(&bak_path(&path)), "old");
        assert!(!tmp_path(&path).exists(), "tmp must be consumed");
    }

    #[test]
    fn writes_when_target_does_not_exist() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("state.json");

        Win32Writer::new()
            .save(&path, b"{\"version\":1}")
            .expect("save succeeds");

        assert_eq!(read(&path), "{\"version\":1}");
        assert!(!tmp_path(&path).exists());
        assert!(
            !bak_path(&path).exists(),
            "first save has nothing to back up"
        );
    }

    #[test]
    #[allow(clippy::permissions_set_readonly_false)] // Windows-only crate; restores the temp file for cleanup.
    fn read_only_target_fails_and_keeps_old_bytes() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("library.json");
        fs::write(&path, "old").expect("seed");
        let mut perms = fs::metadata(&path).expect("metadata").permissions();
        perms.set_readonly(true);
        fs::set_permissions(&path, perms).expect("mark read-only");

        let result = fast_writer(FailPolicy::none()).save(&path, b"new");

        assert!(matches!(result, Err(RepoError::Write)));
        assert_eq!(read(&path), "old");
        assert!(!tmp_path(&path).exists(), "failed save must remove tmp");

        let mut perms = fs::metadata(&path).expect("metadata").permissions();
        perms.set_readonly(false);
        fs::set_permissions(&path, perms).expect("restore permissions");
    }

    #[test]
    fn replace_retries_then_succeeds() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("library.json");
        fs::write(&path, "old").expect("seed");

        let writer = fast_writer(FailPolicy::fail_replaces(vec![5, 32]));
        writer.save(&path, b"new").expect("third attempt succeeds");

        assert_eq!(read(&path), "new");
        assert_eq!(read(&bak_path(&path)), "old");
        assert!(!tmp_path(&path).exists());
    }

    #[test]
    fn replace_three_retries_then_success_is_the_fourth_attempt() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("library.json");
        fs::write(&path, "old").expect("seed");

        let writer = fast_writer(FailPolicy::fail_replaces(vec![5, 5, 5]));
        writer.save(&path, b"new").expect("fourth attempt succeeds");

        assert_eq!(read(&path), "new");
    }

    #[test]
    fn permanent_replace_failure_returns_write() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("library.json");
        fs::write(&path, "old").expect("seed");

        let result = fast_writer(FailPolicy::always_fail_replaces(32)).save(&path, b"new");

        assert!(matches!(result, Err(RepoError::Write)));
        assert_eq!(read(&path), "old");
        assert!(!tmp_path(&path).exists(), "failed save must remove tmp");
    }

    #[test]
    fn missing_target_at_replace_time_falls_back_to_move() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("library.json");
        fs::write(&path, "old").expect("seed");

        // ERROR_FILE_NOT_FOUND from step 2 means the target vanished; step 3 wins.
        let writer = fast_writer(FailPolicy::always_fail_replaces(ERROR_FILE_NOT_FOUND_CODE));
        writer.save(&path, b"new").expect("move fallback succeeds");

        assert_eq!(read(&path), "new");
        assert!(!tmp_path(&path).exists());
    }

    #[test]
    fn move_retries_then_succeeds() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("library.json");

        let writer = fast_writer(FailPolicy::fail_moves(vec![5, 32]));
        writer.save(&path, b"new").expect("third attempt succeeds");

        assert_eq!(read(&path), "new");
        assert!(!tmp_path(&path).exists());
    }

    #[test]
    fn permanent_move_failure_returns_write_and_removes_tmp() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("library.json");

        let result = fast_writer(FailPolicy::always_fail_moves(32)).save(&path, b"new");

        assert!(matches!(result, Err(RepoError::Write)));
        assert!(!path.exists());
        assert!(!tmp_path(&path).exists());
    }

    #[test]
    fn non_retryable_errors_are_not_retried() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("library.json");
        fs::write(&path, "old").expect("seed");

        // Attempt 1 gets ERROR_INVALID_PARAMETER (87), attempt 2 would succeed;
        // the failure proves the replace loop stopped after the first attempt.
        let writer = fast_writer(FailPolicy::fail_replaces(vec![87, 0]));
        let result = writer.save(&path, b"new");

        assert!(matches!(result, Err(RepoError::Write)));
        assert_eq!(read(&path), "old");
    }

    #[test]
    fn tmp_write_failure_returns_write() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("library.json");

        let result = fast_writer(FailPolicy::fail_tmp_write(5)).save(&path, b"new");

        assert!(matches!(result, Err(RepoError::Write)));
        assert!(!path.exists());
        assert!(!tmp_path(&path).exists());
    }

    #[test]
    fn retry_schedule_is_exactly_twenty_forty_eighty() {
        assert_eq!(RETRY_DELAYS_MS, [20, 40, 80]);
        assert_eq!(INSTALL_ATTEMPTS, 4);
    }
}
