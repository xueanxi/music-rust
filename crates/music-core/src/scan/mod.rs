//! Scan orchestration: walk → metadata → batches (architecture.md §3.5,
//! decisions.md T10/T11).
//!
//! [`ThreadedScanner`] owns no IO itself; the [`DirWalker`] and
//! [`MetadataReader`] ports are injected. Workers are scoped threads joined
//! before `Finished` is sent, so a test that drains the returned channel also
//! knows every scan thread has ended.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use crossbeam_channel::{unbounded, Receiver, Sender};

use crate::error::{MetaError, WalkError};
use crate::message::{ScanId, ScanMsg};
use crate::model::{Folder, FolderId, Track, TrackMeta, TrackProblem};
use crate::ports::{DirWalker, MetadataReader, ScanHandle, Scanner};
use crate::timeline::normalize_id;

pub mod walker;

pub use walker::FsWalker;

/// Number of tracks per [`ScanMsg::Batch`].
pub const BATCH_SIZE: usize = 200;

/// Default worker count for the scan pool (architecture.md §7).
pub const SCAN_WORKERS: usize = 4;

/// Folder scan pool: one coordinator thread plus `workers` metadata threads.
pub struct ThreadedScanner {
    walker: Arc<dyn DirWalker>,
    reader: Arc<dyn MetadataReader>,
    workers: usize,
    extensions: Vec<String>,
}

impl ThreadedScanner {
    pub fn new(
        walker: Arc<dyn DirWalker>,
        reader: Arc<dyn MetadataReader>,
        workers: usize,
    ) -> Self {
        Self {
            walker,
            reader,
            workers: workers.max(1),
            extensions: vec!["mp3".to_owned()],
        }
    }

    /// Container extensions this scanner should index, without the dot.
    ///
    /// The codec owns the real list (`SourceFactory::extensions`); `music-app` feeds it in so
    /// adding a format never touches `music-core`. Defaults to MP3 for the core test suite.
    pub fn with_extensions(mut self, extensions: &[&str]) -> Self {
        let normalized: Vec<String> = extensions
            .iter()
            .map(|extension| {
                extension
                    .trim()
                    .trim_start_matches('.')
                    .to_ascii_lowercase()
            })
            .filter(|extension| !extension.is_empty())
            .collect();
        if !normalized.is_empty() {
            self.extensions = normalized;
        }
        self
    }

    pub fn extensions(&self) -> &[String] {
        &self.extensions
    }

    pub fn workers(&self) -> usize {
        self.workers
    }
}

/// Allocate the next generation handed to [`Scanner::start`]. Callers keep the
/// counter and discard messages whose id is not the current one.
pub fn next_scan_id(counter: &AtomicU64) -> ScanId {
    ScanId(counter.fetch_add(1, Ordering::SeqCst) + 1)
}

impl Scanner for ThreadedScanner {
    fn start(&self, id: ScanId, folder: &Folder, tx: Sender<ScanMsg>) -> ScanHandle {
        let cancel = Arc::new(AtomicBool::new(false));
        if tx
            .send(ScanMsg::Started {
                id,
                folder: folder.id.clone(),
            })
            .is_err()
        {
            return ScanHandle { cancel };
        }

        let walker = Arc::clone(&self.walker);
        let reader = Arc::clone(&self.reader);
        let workers = self.workers;
        let extensions = self.extensions.clone();
        let root = PathBuf::from(&folder.path);
        let folder_id = folder.id.clone();
        let flag = Arc::clone(&cancel);
        std::thread::Builder::new()
            .name(format!("scan-{}", id.0))
            .spawn(move || {
                run_scan(
                    walker, reader, workers, extensions, root, id, folder_id, tx, flag,
                )
            })
            .expect("spawn scan thread");
        ScanHandle { cancel }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_scan(
    walker: Arc<dyn DirWalker>,
    reader: Arc<dyn MetadataReader>,
    workers: usize,
    extensions: Vec<String>,
    root: PathBuf,
    id: ScanId,
    folder: FolderId,
    tx: Sender<ScanMsg>,
    cancel: Arc<AtomicBool>,
) {
    let (paths_tx, paths_rx) = unbounded::<PathBuf>();
    let mut failed = false;

    std::thread::scope(|scope| {
        for _ in 0..workers {
            let reader = Arc::clone(&reader);
            let paths = paths_rx.clone();
            let tx = tx.clone();
            let folder = folder.clone();
            let cancel = Arc::clone(&cancel);
            scope.spawn(move || worker_loop(reader, paths, tx, id, folder, cancel));
        }
        drop(paths_rx);

        for item in walker.walk(&root) {
            if cancel.load(Ordering::SeqCst) {
                break;
            }
            match item {
                Ok(path) => {
                    if !is_supported(&path, &extensions) {
                        continue;
                    }
                    if paths_tx.send(path).is_err() {
                        break;
                    }
                }
                Err(error) => {
                    failed = true;
                    let message = ScanMsg::FolderFailed {
                        id,
                        folder: folder.clone(),
                        error: walk_error_to_meta(error),
                    };
                    if tx.send(message).is_err() {
                        break;
                    }
                }
            }
        }
        drop(paths_tx);
    });

    if cancel.load(Ordering::SeqCst) {
        return;
    }
    let _ = tx.send(ScanMsg::Finished {
        id,
        folder,
        ok: !failed,
    });
}

fn worker_loop(
    reader: Arc<dyn MetadataReader>,
    paths: Receiver<PathBuf>,
    tx: Sender<ScanMsg>,
    id: ScanId,
    folder: FolderId,
    cancel: Arc<AtomicBool>,
) {
    let mut batch: Vec<Track> = Vec::with_capacity(BATCH_SIZE);
    while let Ok(path) = paths.recv() {
        if cancel.load(Ordering::SeqCst) {
            return;
        }
        if let Some(track) = read_track(reader.as_ref(), &path) {
            batch.push(track);
        }
        if batch.len() >= BATCH_SIZE {
            let tracks = std::mem::take(&mut batch);
            let message = ScanMsg::Batch {
                id,
                folder: folder.clone(),
                tracks,
            };
            if tx.send(message).is_err() {
                return;
            }
        }
    }

    if !batch.is_empty() && !cancel.load(Ordering::SeqCst) {
        let _ = tx.send(ScanMsg::Batch {
            id,
            folder,
            tracks: batch,
        });
    }
}

/// One library row from one file: metadata failures never drop the row (T11).
fn read_track(reader: &dyn MetadataReader, path: &Path) -> Option<Track> {
    let size_bytes = reader.size(path);
    match reader.read(path) {
        Ok(meta) => Some(track_from_meta(path, meta, None, size_bytes)),
        Err(MetaError::NoTag) => {
            let meta = TrackMeta {
                duration: reader.duration(path),
                ..TrackMeta::default()
            };
            Some(track_from_meta(path, meta, None, size_bytes))
        }
        Err(MetaError::Corrupt(_)) => Some(track_from_meta(
            path,
            TrackMeta::default(),
            Some(TrackProblem::MetaUnreadable),
            size_bytes,
        )),
        Err(MetaError::Io(error)) => match error.kind() {
            // The file disappeared between the walk and the tag read; there is
            // nothing to index and nothing to remember.
            std::io::ErrorKind::NotFound => None,
            std::io::ErrorKind::PermissionDenied => Some(track_from_meta(
                path,
                TrackMeta::default(),
                Some(TrackProblem::PermissionDenied),
                size_bytes,
            )),
            _ => Some(track_from_meta(
                path,
                TrackMeta::default(),
                Some(TrackProblem::MetaUnreadable),
                size_bytes,
            )),
        },
    }
}

fn track_from_meta(
    path: &Path,
    meta: TrackMeta,
    problem: Option<TrackProblem>,
    size_bytes: Option<u64>,
) -> Track {
    let stem = path
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    let title = meta
        .title
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| stem.to_string());
    Track {
        id: normalize_id(path),
        path: display_path(path),
        title,
        artist: meta.artist.unwrap_or_default(),
        album: meta.album.unwrap_or_default(),
        duration_ms: meta
            .duration
            .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)),
        size_bytes,
        problem,
        added_seq: 0,
    }
}

/// Drop the `\?\` prefix the walker adds for long roots, so the persisted
/// path looks like the one the user picked; `timeline::path_for_open` puts the
/// prefix back when opening (decisions.md §4.1).
fn display_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix("\\\\?\\UNC\\") {
        return format!("\\\\{rest}");
    }
    if let Some(rest) = text.strip_prefix("\\\\?\\") {
        return rest.to_string();
    }
    text.into_owned()
}

fn is_supported(path: &Path, extensions: &[String]) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            extensions
                .iter()
                .any(|candidate| candidate.eq_ignore_ascii_case(extension))
        })
}

fn walk_error_to_meta(error: WalkError) -> MetaError {
    MetaError::Io(std::io::Error::other(error.to_string()))
}

#[cfg(test)]
mod tests;
