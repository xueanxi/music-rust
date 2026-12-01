//! Table-driven tests for the scanner pool and the filesystem walker; excluded
//! from coverage by file name.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crossbeam_channel::{unbounded, Receiver};
use tempfile::tempdir;

use super::*;
use crate::error::{MetaError, WalkError};
use crate::model::{Folder, FolderId, Track, TrackMeta, TrackProblem};

#[derive(Clone)]
enum MetaBehavior {
    Meta(TrackMeta),
    NoTag,
    Corrupt,
    Io(std::io::ErrorKind),
}

struct FakeWalker {
    items: Mutex<Option<Vec<Result<PathBuf, WalkError>>>>,
}

impl FakeWalker {
    fn new(items: Vec<Result<PathBuf, WalkError>>) -> Arc<Self> {
        Arc::new(Self {
            items: Mutex::new(Some(items)),
        })
    }
}

impl DirWalker for FakeWalker {
    fn walk(
        &self,
        _root: &Path,
    ) -> Box<dyn Iterator<Item = Result<PathBuf, WalkError>> + Send + '_> {
        let items = self.items.lock().unwrap().take().unwrap_or_default();
        Box::new(items.into_iter())
    }
}

/// Walker that blocks on a gate before yielding the first item, so a test can
/// cancel the scan deterministically.
struct GateWalker {
    gate: Mutex<Option<Receiver<()>>>,
    items: Vec<PathBuf>,
}

struct GatedIter {
    gate: Option<Receiver<()>>,
    items: std::vec::IntoIter<PathBuf>,
}

impl Iterator for GatedIter {
    type Item = Result<PathBuf, WalkError>;

    fn next(&mut self) -> Option<Self::Item> {
        if let Some(gate) = self.gate.take() {
            let _ = gate.recv();
        }
        self.items.next().map(Ok)
    }
}

impl DirWalker for GateWalker {
    fn walk(
        &self,
        _root: &Path,
    ) -> Box<dyn Iterator<Item = Result<PathBuf, WalkError>> + Send + '_> {
        Box::new(GatedIter {
            gate: self.gate.lock().unwrap().take(),
            items: self.items.clone().into_iter(),
        })
    }
}

struct FakeReader {
    entries: Mutex<HashMap<PathBuf, MetaBehavior>>,
    reads: AtomicUsize,
}

impl FakeReader {
    fn new(entries: Vec<(PathBuf, MetaBehavior)>) -> Arc<Self> {
        Arc::new(Self {
            entries: Mutex::new(entries.into_iter().collect()),
            reads: AtomicUsize::new(0),
        })
    }

    fn empty() -> Arc<Self> {
        Self::new(Vec::new())
    }
}

impl MetadataReader for FakeReader {
    fn read(&self, path: &Path) -> Result<TrackMeta, MetaError> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        let behavior = self
            .entries
            .lock()
            .unwrap()
            .get(path)
            .cloned()
            .unwrap_or(MetaBehavior::Meta(TrackMeta::default()));
        match behavior {
            MetaBehavior::Meta(meta) => Ok(meta),
            MetaBehavior::NoTag => Err(MetaError::NoTag),
            MetaBehavior::Corrupt => Err(MetaError::Corrupt("bad id3".to_string())),
            MetaBehavior::Io(kind) => Err(MetaError::Io(std::io::Error::from(kind))),
        }
    }

    fn size(&self, _path: &Path) -> Option<u64> {
        Some(4_000_000)
    }
}

/// Sets the cancel flag while a tag is being read.
struct CancelOnRead {
    flag: Arc<AtomicBool>,
}

impl MetadataReader for CancelOnRead {
    fn read(&self, _path: &Path) -> Result<TrackMeta, MetaError> {
        self.flag.store(true, Ordering::SeqCst);
        Ok(TrackMeta::default())
    }
}

fn folder() -> Folder {
    Folder {
        id: FolderId(r"c:\music".to_string()),
        path: r"C:\Music".to_string(),
        unavailable: false,
    }
}

fn meta(title: &str, artist: &str) -> TrackMeta {
    TrackMeta {
        title: Some(title.to_string()),
        artist: Some(artist.to_string()),
        album: Some("album".to_string()),
        duration: Some(Duration::from_millis(1_234)),
    }
}

fn paths(root: &Path, names: &[&str]) -> Vec<Result<PathBuf, WalkError>> {
    names.iter().map(|name| Ok(root.join(name))).collect()
}

fn run(
    walker: Arc<dyn DirWalker>,
    reader: Arc<dyn MetadataReader>,
    workers: usize,
    id: ScanId,
) -> Vec<ScanMsg> {
    let (tx, rx) = unbounded();
    let scanner = ThreadedScanner::new(walker, reader, workers);
    let _handle = scanner.start(id, &folder(), tx);
    rx.iter().collect()
}

fn tracks(messages: &[ScanMsg]) -> Vec<Track> {
    messages
        .iter()
        .filter_map(|message| match message {
            ScanMsg::Batch { tracks, .. } => Some(tracks.clone()),
            _ => None,
        })
        .flatten()
        .collect()
}

fn only_finished(messages: &[ScanMsg]) -> bool {
    matches!(messages.last(), Some(ScanMsg::Finished { ok: true, .. }))
}

#[test]
fn empty_folder_reports_started_then_finished_ok() {
    let messages = run(
        FakeWalker::new(Vec::new()),
        FakeReader::empty(),
        4,
        ScanId(7),
    );
    assert_eq!(messages.len(), 2);
    match &messages[0] {
        ScanMsg::Started { id, folder: failed } => {
            assert_eq!(*id, ScanId(7));
            assert_eq!(failed, &folder().id);
        }
        other => panic!("expected Started, got {other:?}"),
    }
    match &messages[1] {
        ScanMsg::Finished { id, ok, .. } => {
            assert_eq!(*id, ScanId(7));
            assert!(*ok);
        }
        other => panic!("expected Finished, got {other:?}"),
    }
}

#[test]
fn single_worker_batches_every_200_tracks() {
    let dir = tempdir().unwrap();
    let names: Vec<String> = (0..450).map(|index| format!("{index:03}.mp3")).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let messages = run(
        FakeWalker::new(paths(dir.path(), &refs)),
        FakeReader::empty(),
        1,
        ScanId(1),
    );

    let batches: Vec<usize> = messages
        .iter()
        .filter_map(|message| match message {
            ScanMsg::Batch { tracks, .. } => Some(tracks.len()),
            _ => None,
        })
        .collect();
    assert_eq!(batches, vec![BATCH_SIZE, BATCH_SIZE, 50]);
    assert_eq!(tracks(&messages).len(), 450);
    assert!(matches!(
        messages.last(),
        Some(ScanMsg::Finished { ok: true, .. })
    ));
}

#[test]
fn four_workers_deliver_every_track_once() {
    let dir = tempdir().unwrap();
    let names: Vec<String> = (0..450).map(|index| format!("{index:03}.mp3")).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let messages = run(
        FakeWalker::new(paths(dir.path(), &refs)),
        FakeReader::empty(),
        4,
        ScanId(2),
    );

    let tracks = tracks(&messages);
    assert_eq!(tracks.len(), 450);
    let mut ids: Vec<_> = tracks.iter().map(|track| track.id.clone()).collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 450);
    for message in &messages {
        if let ScanMsg::Batch { tracks, .. } = message {
            assert!(tracks.len() <= BATCH_SIZE);
        }
    }
    assert!(matches!(
        messages.last(),
        Some(ScanMsg::Finished { ok: true, .. })
    ));
}

#[test]
fn walk_errors_fail_the_folder_but_keep_the_walk_going() {
    let dir = tempdir().unwrap();
    let locked = dir.path().join("locked");
    let messages = run(
        FakeWalker::new(vec![
            Ok(dir.path().join("a.mp3")),
            Err(WalkError::PermissionDenied(locked)),
            Ok(dir.path().join("b.mp3")),
        ]),
        FakeReader::empty(),
        2,
        ScanId(3),
    );

    let failed: Vec<_> = messages
        .iter()
        .filter(|message| matches!(message, ScanMsg::FolderFailed { .. }))
        .collect();
    assert_eq!(failed.len(), 1);
    if let ScanMsg::FolderFailed { error, .. } = &failed[0] {
        assert!(error.to_string().contains("无法访问文件夹"));
    }
    assert_eq!(tracks(&messages).len(), 2);
    assert!(matches!(
        messages.last(),
        Some(ScanMsg::Finished { ok: false, .. })
    ));
}

#[test]
fn nested_tree_keeps_relative_directories_and_falls_back_to_stems() {
    let dir = tempdir().unwrap();
    let items = vec![
        Ok(dir.path().join("a").join("one.mp3")),
        Ok(dir.path().join("a").join("b").join("two.mp3")),
    ];
    let messages = run(FakeWalker::new(items), FakeReader::empty(), 1, ScanId(4));
    let mut titles: Vec<_> = tracks(&messages)
        .into_iter()
        .map(|track| track.title)
        .collect();
    titles.sort();
    assert_eq!(titles, vec!["one".to_string(), "two".to_string()]);
    assert!(only_finished(&messages));
}

#[test]
fn wav_entries_are_scanned_when_the_format_is_registered() {
    let dir = tempdir().unwrap();
    let items = vec![
        Ok(dir.path().join("a.wav")),
        Ok(dir.path().join("b.WAV")),
        Ok(dir.path().join("c.mp3")),
        Ok(dir.path().join("d.flac")),
    ];
    let (tx, rx) = unbounded();
    let scanner = ThreadedScanner::new(FakeWalker::new(items), FakeReader::empty(), 2)
        .with_extensions(&["mp3", "wav"]);
    let _handle = scanner.start(ScanId(21), &folder(), tx);
    let messages: Vec<ScanMsg> = rx.iter().collect();
    let tracks = tracks(&messages);
    assert_eq!(tracks.len(), 3);
    assert!(tracks.iter().any(|track| track.path.ends_with("a.wav")));
    assert!(tracks.iter().any(|track| track.path.ends_with("b.WAV")));
    assert!(tracks.iter().any(|track| track.path.ends_with("c.mp3")));
    assert!(only_finished(&messages));
    assert_eq!(scanner.extensions(), ["mp3", "wav"]);

    // Dots/whitespace/case are normalized; an empty list keeps the MP3 default.
    let normalized = ThreadedScanner::new(FakeWalker::new(Vec::new()), FakeReader::empty(), 1)
        .with_extensions(&[".WAV", " MP3 "]);
    assert_eq!(normalized.extensions(), ["wav", "mp3"]);
    let fallback = ThreadedScanner::new(FakeWalker::new(Vec::new()), FakeReader::empty(), 1)
        .with_extensions(&[]);
    assert_eq!(fallback.extensions(), ["mp3"]);
}

#[test]
fn non_mp3_entries_are_ignored_case_insensitively() {
    let dir = tempdir().unwrap();
    let items = vec![
        Ok(dir.path().join("a.jpg")),
        Ok(dir.path().join("b.MP3")),
        Ok(dir.path().join("c.mp3")),
        Ok(dir.path().join("no-extension")),
    ];
    let messages = run(FakeWalker::new(items), FakeReader::empty(), 2, ScanId(5));
    let tracks = tracks(&messages);
    assert_eq!(tracks.len(), 2);
    assert!(tracks.iter().any(|track| track.path.ends_with("b.MP3")));
    assert!(tracks.iter().any(|track| track.path.ends_with("c.mp3")));
    assert!(only_finished(&messages));
}

#[test]
fn bad_id3_still_becomes_a_row_with_meta_unreadable() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("12-bad-id3.mp3");
    let reader = FakeReader::new(vec![(path.clone(), MetaBehavior::Corrupt)]);
    let messages = run(FakeWalker::new(vec![Ok(path)]), reader, 1, ScanId(6));
    let tracks = tracks(&messages);
    assert_eq!(tracks.len(), 1);
    assert_eq!(tracks[0].title, "12-bad-id3");
    assert_eq!(tracks[0].artist, "");
    assert_eq!(tracks[0].problem, Some(TrackProblem::MetaUnreadable));
    assert!(only_finished(&messages));
}

#[test]
fn no_id3_is_not_a_failure_and_falls_back_to_the_file_stem() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("10-noid3.mp3");
    let reader = FakeReader::new(vec![(path.clone(), MetaBehavior::NoTag)]);
    let messages = run(FakeWalker::new(vec![Ok(path)]), reader, 1, ScanId(6));
    let tracks = tracks(&messages);
    assert_eq!(tracks[0].title, "10-noid3");
    assert_eq!(tracks[0].artist, "");
    assert_eq!(tracks[0].duration_ms, None);
    assert_eq!(tracks[0].problem, None);
    assert!(only_finished(&messages));
}

#[test]
fn empty_tag_title_falls_back_to_the_file_stem() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("empty-title.mp3");
    let behavior = MetaBehavior::Meta(TrackMeta {
        title: Some(String::new()),
        ..TrackMeta::default()
    });
    let reader = FakeReader::new(vec![(path.clone(), behavior)]);
    let messages = run(FakeWalker::new(vec![Ok(path)]), reader, 1, ScanId(6));
    assert_eq!(tracks(&messages)[0].title, "empty-title");
}

#[test]
fn tagged_metadata_is_copied_with_millisecond_duration() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("tagged.mp3");
    let reader = FakeReader::new(vec![(
        path.clone(),
        MetaBehavior::Meta(meta("晴天", "周杰伦")),
    )]);
    let messages = run(FakeWalker::new(vec![Ok(path)]), reader, 1, ScanId(6));
    let track = &tracks(&messages)[0];
    assert_eq!(track.title, "晴天");
    assert_eq!(track.artist, "周杰伦");
    assert_eq!(track.album, "album");
    assert_eq!(track.duration_ms, Some(1_234));
    assert_eq!(
        track.size_bytes,
        Some(4_000_000),
        "the reader's file size is copied onto the row"
    );
    assert_eq!(track.problem, None);
    assert_eq!(track.added_seq, 0);
}

#[test]
fn file_deleted_between_walk_and_read_is_skipped() {
    let dir = tempdir().unwrap();
    let gone = dir.path().join("gone.mp3");
    let kept = dir.path().join("kept.mp3");
    let reader = FakeReader::new(vec![
        (gone.clone(), MetaBehavior::Io(std::io::ErrorKind::NotFound)),
        (kept.clone(), MetaBehavior::Meta(meta("kept", "artist"))),
    ]);
    let messages = run(
        FakeWalker::new(vec![Ok(gone), Ok(kept)]),
        reader,
        2,
        ScanId(8),
    );
    let tracks = tracks(&messages);
    assert_eq!(tracks.len(), 1);
    assert_eq!(tracks[0].title, "kept");
    assert!(only_finished(&messages));
}

#[test]
fn unreadable_file_is_a_row_with_permission_denied() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("denied.mp3");
    let reader = FakeReader::new(vec![(
        path.clone(),
        MetaBehavior::Io(std::io::ErrorKind::PermissionDenied),
    )]);
    let messages = run(FakeWalker::new(vec![Ok(path)]), reader, 1, ScanId(9));
    let tracks = tracks(&messages);
    assert_eq!(tracks.len(), 1);
    assert_eq!(tracks[0].problem, Some(TrackProblem::PermissionDenied));
    assert!(only_finished(&messages));
}

#[test]
fn other_io_errors_are_rows_with_meta_unreadable() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("weird.mp3");
    let reader = FakeReader::new(vec![(
        path.clone(),
        MetaBehavior::Io(std::io::ErrorKind::Other),
    )]);
    let messages = run(FakeWalker::new(vec![Ok(path)]), reader, 1, ScanId(9));
    let tracks = tracks(&messages);
    assert_eq!(tracks[0].problem, Some(TrackProblem::MetaUnreadable));
    assert!(only_finished(&messages));
}

#[test]
fn truncated_file_is_indexed_normally_without_a_problem() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("11-truncated.mp3");
    let behavior = MetaBehavior::Meta(TrackMeta {
        title: Some("11-truncated".to_string()),
        duration: None,
        ..TrackMeta::default()
    });
    let reader = FakeReader::new(vec![(path.clone(), behavior)]);
    let messages = run(FakeWalker::new(vec![Ok(path)]), reader, 1, ScanId(10));
    let tracks = tracks(&messages);
    assert_eq!(tracks.len(), 1);
    assert_eq!(tracks[0].problem, None);
    assert_eq!(tracks[0].duration_ms, None);
    assert!(only_finished(&messages));
}

#[test]
fn long_paths_keep_the_original_string_and_a_lowercase_id() {
    let dir = tempdir().unwrap();
    let long_name = format!("{}.mp3", "x".repeat(120));
    let path = dir.path().join(&long_name);
    let messages = run(
        FakeWalker::new(vec![Ok(path.clone())]),
        FakeReader::empty(),
        1,
        ScanId(10),
    );
    let track = &tracks(&messages)[0];
    assert_eq!(track.path, path.to_string_lossy());
    assert!(track.id.0.ends_with(&long_name.to_lowercase()));
    assert!(only_finished(&messages));
}

#[test]
fn verbatim_prefixes_are_stripped_from_the_persisted_path() {
    let drive = track_from_meta(
        Path::new(r"\\?\C:\Music\a.mp3"),
        TrackMeta::default(),
        None,
        None,
    );
    assert_eq!(drive.path, r"C:\Music\a.mp3");
    let unc = track_from_meta(
        Path::new(r"\\?\UNC\server\share\a.mp3"),
        TrackMeta::default(),
        None,
        None,
    );
    assert_eq!(unc.path, r"\\server\share\a.mp3");
}

#[test]
fn cancel_before_the_first_item_sends_no_more_messages() {
    let dir = tempdir().unwrap();
    let (release_tx, release_rx) = unbounded();
    let walker = Arc::new(GateWalker {
        gate: Mutex::new(Some(release_rx)),
        items: vec![dir.path().join("a.mp3"), dir.path().join("b.mp3")],
    });
    let reader = FakeReader::empty();
    let (tx, rx) = unbounded();
    let scanner = ThreadedScanner::new(walker, reader, SCAN_WORKERS);
    let handle = scanner.start(ScanId(11), &folder(), tx);

    assert!(matches!(rx.recv().unwrap(), ScanMsg::Started { .. }));
    handle.cancel.store(true, Ordering::SeqCst);
    release_tx.send(()).unwrap();

    let mut rest = Vec::new();
    while let Ok(message) = rx.recv_timeout(Duration::from_secs(2)) {
        rest.push(message);
    }
    assert!(rest.is_empty(), "cancelled scan sent {rest:?}");
}

#[test]
fn start_with_closed_channel_returns_a_quiet_handle() {
    let (tx, rx) = unbounded::<ScanMsg>();
    drop(rx);
    let scanner = ThreadedScanner::new(FakeWalker::new(Vec::new()), FakeReader::empty(), 4);
    let handle = scanner.start(ScanId(12), &folder(), tx);
    assert!(!handle.cancel.load(Ordering::SeqCst));
}

#[test]
fn next_scan_id_starts_at_one_and_increments() {
    let counter = AtomicU64::new(0);
    assert_eq!(next_scan_id(&counter), ScanId(1));
    assert_eq!(next_scan_id(&counter), ScanId(2));
    assert_eq!(next_scan_id(&counter), ScanId(3));
}

#[test]
fn worker_count_is_clamped_to_at_least_one() {
    let scanner = ThreadedScanner::new(FakeWalker::new(Vec::new()), FakeReader::empty(), 0);
    assert_eq!(scanner.workers(), 1);
    let scanner = ThreadedScanner::new(
        FakeWalker::new(Vec::new()),
        FakeReader::empty(),
        SCAN_WORKERS,
    );
    assert_eq!(scanner.workers(), SCAN_WORKERS);
}

#[test]
fn run_scan_without_workers_drops_paths_and_still_finishes() {
    let dir = tempdir().unwrap();
    let (tx, rx) = unbounded();
    run_scan(
        FakeWalker::new(vec![Ok(dir.path().join("a.mp3"))]),
        FakeReader::empty(),
        0,
        vec!["mp3".to_owned()],
        dir.path().to_path_buf(),
        ScanId(13),
        folder().id,
        tx,
        Arc::new(AtomicBool::new(false)),
    );
    let messages: Vec<_> = rx.try_iter().collect();
    assert!(only_finished(&messages));
}

#[test]
fn run_scan_with_a_closed_channel_stops_on_a_walk_error() {
    let (tx, rx) = unbounded::<ScanMsg>();
    drop(rx);
    let dir = tempdir().unwrap();
    run_scan(
        FakeWalker::new(vec![Err(WalkError::TooLong(dir.path().to_path_buf()))]),
        FakeReader::empty(),
        1,
        vec!["mp3".to_owned()],
        dir.path().to_path_buf(),
        ScanId(14),
        folder().id,
        tx,
        Arc::new(AtomicBool::new(false)),
    );
}

#[test]
fn run_scan_cancelled_before_the_walk_sends_nothing() {
    let dir = tempdir().unwrap();
    let (tx, rx) = unbounded();
    run_scan(
        FakeWalker::new(vec![Ok(dir.path().join("a.mp3"))]),
        FakeReader::empty(),
        1,
        vec!["mp3".to_owned()],
        dir.path().to_path_buf(),
        ScanId(15),
        folder().id,
        tx,
        Arc::new(AtomicBool::new(true)),
    );
    assert!(rx.try_iter().next().is_none());
}

#[test]
fn worker_loop_flushes_a_partial_batch() {
    let dir = tempdir().unwrap();
    let (paths_tx, paths_rx) = unbounded();
    paths_tx.send(dir.path().join("a.mp3")).unwrap();
    paths_tx.send(dir.path().join("b.mp3")).unwrap();
    drop(paths_tx);
    let (tx, rx) = unbounded();
    worker_loop(
        FakeReader::empty(),
        paths_rx,
        tx,
        ScanId(16),
        folder().id,
        Arc::new(AtomicBool::new(false)),
    );
    let tracks = tracks(&rx.try_iter().collect::<Vec<_>>());
    assert_eq!(tracks.len(), 2);
}

#[test]
fn worker_loop_with_no_paths_sends_nothing() {
    let (paths_tx, paths_rx) = unbounded();
    drop(paths_tx);
    let (tx, rx) = unbounded();
    worker_loop(
        FakeReader::empty(),
        paths_rx,
        tx,
        ScanId(16),
        folder().id,
        Arc::new(AtomicBool::new(false)),
    );
    assert!(rx.try_iter().next().is_none());
}

#[test]
fn worker_loop_returns_when_cancelled() {
    let dir = tempdir().unwrap();
    let (paths_tx, paths_rx) = unbounded();
    paths_tx.send(dir.path().join("a.mp3")).unwrap();
    let (tx, rx) = unbounded();
    worker_loop(
        FakeReader::empty(),
        paths_rx,
        tx,
        ScanId(17),
        folder().id,
        Arc::new(AtomicBool::new(true)),
    );
    assert!(rx.try_iter().next().is_none());
    drop(paths_tx);
}

#[test]
fn worker_loop_returns_when_the_result_channel_is_closed() {
    let dir = tempdir().unwrap();
    let (paths_tx, paths_rx) = unbounded();
    for index in 0..BATCH_SIZE {
        paths_tx
            .send(dir.path().join(format!("{index}.mp3")))
            .unwrap();
    }
    drop(paths_tx);
    let (tx, rx) = unbounded();
    drop(rx);
    worker_loop(
        FakeReader::empty(),
        paths_rx,
        tx,
        ScanId(18),
        folder().id,
        Arc::new(AtomicBool::new(false)),
    );
}

#[test]
fn worker_loop_discards_a_partial_batch_when_cancelled_during_reading() {
    let dir = tempdir().unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    let (paths_tx, paths_rx) = unbounded();
    paths_tx.send(dir.path().join("a.mp3")).unwrap();
    drop(paths_tx);
    let (tx, rx) = unbounded();
    worker_loop(
        Arc::new(CancelOnRead {
            flag: Arc::clone(&cancel),
        }),
        paths_rx,
        tx,
        ScanId(19),
        folder().id,
        cancel,
    );
    assert!(rx.try_iter().next().is_none());
}

// ---- FsWalker -----------------------------------------------------------------

fn walk_files(walker: &FsWalker, root: &Path) -> Vec<PathBuf> {
    walker.walk(root).filter_map(Result::ok).collect()
}

#[test]
fn fs_walker_empty_directory_yields_nothing() {
    let dir = tempdir().unwrap();
    assert!(walk_files(&FsWalker::new(), dir.path()).is_empty());
}

#[test]
fn fs_walker_recurses_and_filters_extensions() {
    let dir = tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("a").join("b")).unwrap();
    std::fs::write(dir.path().join("a").join("b").join("c.mp3"), b"x").unwrap();
    std::fs::write(dir.path().join("d.mp3"), b"x").unwrap();
    std::fs::write(dir.path().join("e.txt"), b"x").unwrap();
    std::fs::write(dir.path().join("F.MP3"), b"x").unwrap();

    let mut names: Vec<String> = walk_files(&FsWalker::new(), dir.path())
        .into_iter()
        .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, vec!["F.MP3", "c.mp3", "d.mp3"]);
}

#[test]
fn fs_walker_can_index_wav_when_configured() {
    let dir = tempdir().unwrap();
    std::fs::write(dir.path().join("a.wav"), b"x").unwrap();
    std::fs::write(dir.path().join("b.mp3"), b"x").unwrap();
    std::fs::write(dir.path().join("c.txt"), b"x").unwrap();

    let wav_only: Vec<String> = walk_files(&FsWalker::with_extensions(&["wav"]), dir.path())
        .into_iter()
        .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(wav_only, vec!["a.wav"]);

    let default: Vec<String> = walk_files(&FsWalker::new(), dir.path())
        .into_iter()
        .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(default, vec!["b.mp3"], "default stays MP3-only");
}

#[test]
fn fs_walker_missing_root_yields_an_error_without_panicking() {
    let dir = tempdir().unwrap();
    let items: Vec<_> = FsWalker::new().walk(&dir.path().join("missing")).collect();
    assert!(!items.is_empty());
    assert!(items.iter().all(Result::is_err));
}

#[test]
fn fs_walker_survives_the_root_disappearing_mid_walk() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("root");
    std::fs::create_dir_all(root.join("sub")).unwrap();
    std::fs::write(root.join("sub").join("a.mp3"), b"x").unwrap();
    let walker = FsWalker::new();
    let mut iter = walker.walk(&root);
    let _ = iter.next();
    std::fs::remove_dir_all(&root).unwrap();
    for item in iter {
        let _ = item;
    }
}

#[cfg(windows)]
#[test]
fn fs_walker_reports_an_unreadable_directory_and_keeps_going() {
    use std::process::Command;

    let dir = tempdir().unwrap();
    let locked = dir.path().join("locked");
    std::fs::create_dir_all(&locked).unwrap();
    std::fs::write(locked.join("hidden.mp3"), b"x").unwrap();
    std::fs::write(dir.path().join("ok.mp3"), b"x").unwrap();

    let Ok(user) = std::env::var("USERNAME") else {
        return;
    };
    let deny = Command::new("icacls")
        .arg(&locked)
        .arg("/deny")
        .arg(format!("{user}:(OI)(CI)(RD)"))
        .output();
    if !matches!(&deny, Ok(output) if output.status.success()) {
        return;
    }
    let _guard = DenyGuard {
        path: locked.clone(),
        user,
    };

    let items: Vec<_> = FsWalker::new().walk(dir.path()).collect();
    assert!(
        items.iter().any(Result::is_err),
        "an unreadable directory must surface as an error item"
    );
    assert!(
        items
            .iter()
            .filter_map(|item| item.as_ref().ok())
            .any(|path| path.ends_with("ok.mp3")),
        "siblings after the unreadable directory are still yielded"
    );
}

#[cfg(windows)]
struct DenyGuard {
    path: PathBuf,
    user: String,
}

#[cfg(windows)]
impl Drop for DenyGuard {
    fn drop(&mut self) {
        let _ = std::process::Command::new("icacls")
            .arg(&self.path)
            .arg("/remove:d")
            .arg(&self.user)
            .output();
    }
}

#[cfg(windows)]
#[test]
fn fs_walker_does_not_follow_junctions() {
    use std::process::Command;

    let dir = tempdir().unwrap();
    let root = dir.path().join("root");
    std::fs::create_dir_all(root.join("sub")).unwrap();
    std::fs::write(root.join("sub").join("a.mp3"), b"x").unwrap();
    let junction = root.join("sub").join("loop");
    let made = Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&junction)
        .arg(&root)
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false);
    if !made {
        return;
    }

    let items: Vec<_> = FsWalker::new().walk(&root).collect();
    assert_eq!(items.iter().filter(|item| item.is_ok()).count(), 1);
    assert!(items.iter().all(Result::is_ok));
    let _ = std::fs::remove_dir(&junction);
}

#[cfg(windows)]
#[test]
fn fs_walker_handles_a_root_longer_than_max_path() {
    let dir = tempdir().unwrap();
    let long = dir.path().join("x".repeat(150)).join("y".repeat(150));
    let verbatim = PathBuf::from(format!(r"\\?\{}", long.display()));
    std::fs::create_dir_all(&verbatim).unwrap();
    std::fs::write(verbatim.join("long.mp3"), b"x").unwrap();

    let items = walk_files(&FsWalker::new(), &long);
    assert!(
        items
            .iter()
            .any(|path| path.to_string_lossy().ends_with("long.mp3")),
        "found {:?}",
        items
    );
    let _ = std::fs::remove_dir_all(&verbatim);
}

// ---- FsWalker helpers ---------------------------------------------------------

#[test]
fn long_root_only_prefixes_paths_past_max_path() {
    use super::walker::long_root;

    assert_eq!(long_root(Path::new(r"C:\Music")), Path::new(r"C:\Music"));
    assert_eq!(
        long_root(Path::new(r"\\?\C:\Music")),
        Path::new(r"\\?\C:\Music")
    );

    let drive = format!(r"C:\{}", "a".repeat(300));
    assert_eq!(
        long_root(Path::new(&drive)),
        Path::new(&format!(r"\\?\{drive}"))
    );

    let unc = format!(r"\\server\share\{}", "a".repeat(300));
    assert_eq!(
        long_root(Path::new(&unc)),
        Path::new(&format!(r"\\?\UNC\server\share\{}", "a".repeat(300)))
    );
}

#[test]
fn every_walk_error_arm_is_classified() {
    use super::walker::{classify, is_too_long};

    let root = Path::new(r"C:\Music");
    assert!(matches!(
        classify(root, None, false, Some(std::io::Error::from(std::io::ErrorKind::PermissionDenied))),
        WalkError::PermissionDenied(path) if path == root
    ));
    assert!(matches!(
        classify(
            root,
            Some(PathBuf::from("x")),
            false,
            Some(std::io::Error::from_raw_os_error(206))
        ),
        WalkError::TooLong(path) if path == Path::new("x")
    ));
    assert!(matches!(
        classify(root, Some(PathBuf::from("loop")), true, None),
        WalkError::LinkLoop(path) if path == Path::new("loop")
    ));
    assert!(matches!(
        classify(root, None, false, None),
        WalkError::Io(path, _) if path == root
    ));
    assert!(matches!(
        classify(root, None, false, Some(std::io::Error::from(std::io::ErrorKind::NotFound))),
        WalkError::Io(path, _) if path == root
    ));
    assert!(is_too_long(&std::io::Error::from_raw_os_error(206)));
    assert!(is_too_long(&std::io::Error::from_raw_os_error(36)));
    assert!(!is_too_long(&std::io::Error::from(
        std::io::ErrorKind::NotFound
    )));
}
