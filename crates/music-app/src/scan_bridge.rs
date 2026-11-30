//! Scan messages → [`Library`] changes (architecture.md §3.5).
//!
//! The bridge owns the generation check (`ScanId`), the per-folder progress and
//! the "removed folder" guard. It never touches the disk and never starts a
//! scan; it only applies [`ScanMsg`]s that belong to the current generation.

use std::time::Instant;

use music_core::error::MetaError;
use music_core::model::FolderId;
use music_core::{Library, ScanId, ScanMsg, ScanProgress};

/// What the UI has to react to after [`ScanBridge::on_msg`].
#[derive(Debug)]
pub enum Effect {
    /// A scan session started; `progress.total` grew by one folder.
    Started,
    /// At least one batch changed the library.
    LibraryChanged,
    /// One folder could not be walked; its tracks keep their current problem.
    FolderFailed { folder: FolderId, error: MetaError },
    /// The folder scan ended; only `ok == true` ran the missing-file diff.
    ScanFinished { ok: bool, elapsed_ms: u64 },
}

/// Applies scan messages to the library while tracking one generation.
pub struct ScanBridge {
    current: Option<ScanId>,
    progress: ScanProgress,
    started_at: Instant,
    last_scan_ms: Option<u64>,
}

impl Default for ScanBridge {
    fn default() -> Self {
        Self::new()
    }
}

impl ScanBridge {
    pub fn new() -> Self {
        Self {
            current: None,
            progress: ScanProgress {
                scanning: false,
                done: 0,
                total: 0,
                failed_folders: 0,
            },
            started_at: Instant::now(),
            last_scan_ms: None,
        }
    }

    /// Adopt a new generation and reset the per-scan progress.
    pub fn begin(&mut self, id: ScanId) {
        self.current = Some(id);
        self.progress = ScanProgress {
            scanning: true,
            done: 0,
            total: 0,
            failed_folders: 0,
        };
        self.started_at = Instant::now();
    }

    pub fn current(&self) -> Option<ScanId> {
        self.current
    }

    pub fn progress(&self) -> ScanProgress {
        self.progress
    }

    pub fn last_scan_ms(&self) -> Option<u64> {
        self.last_scan_ms
    }

    /// Apply one message. `None` means the message was ignored: stale
    /// generation, removed folder, or a folder that no longer exists.
    pub fn on_msg(&mut self, library: &mut Library, msg: ScanMsg) -> Option<Effect> {
        let (id, folder) = match &msg {
            ScanMsg::Started { id, folder }
            | ScanMsg::Batch { id, folder, .. }
            | ScanMsg::FolderFailed { id, folder, .. }
            | ScanMsg::Finished { id, folder, .. } => (*id, folder.clone()),
        };
        if self.current != Some(id) {
            return None;
        }
        let folder_exists = library.folder(&folder).is_some();

        match msg {
            ScanMsg::Started { .. } => {
                if !folder_exists {
                    return None;
                }
                self.progress.scanning = true;
                self.progress.total = self.progress.total.saturating_add(1);
                Some(Effect::Started)
            }
            ScanMsg::Batch { tracks, .. } => {
                if !folder_exists {
                    return None;
                }
                library.apply_batch(&folder, tracks);
                Some(Effect::LibraryChanged)
            }
            ScanMsg::FolderFailed { error, .. } => {
                if !folder_exists {
                    return None;
                }
                self.progress.failed_folders = self.progress.failed_folders.saturating_add(1);
                Some(Effect::FolderFailed { folder, error })
            }
            ScanMsg::Finished { ok, .. } => {
                if !folder_exists {
                    // The folder was removed mid-scan: clear the seen set but
                    // never run the diff (no track can be re-added).
                    library.finish_scan(&folder, false);
                    return None;
                }
                library.finish_scan(&folder, ok);
                self.progress.done = self
                    .progress
                    .done
                    .saturating_add(1)
                    .min(self.progress.total);
                if self.progress.done >= self.progress.total {
                    self.progress.scanning = false;
                    let elapsed_ms =
                        u64::try_from(self.started_at.elapsed().as_millis()).unwrap_or(u64::MAX);
                    self.last_scan_ms = Some(elapsed_ms);
                }
                let elapsed_ms =
                    u64::try_from(self.started_at.elapsed().as_millis()).unwrap_or(u64::MAX);
                Some(Effect::ScanFinished { ok, elapsed_ms })
            }
        }
    }
}

#[cfg(test)]
mod tests;
