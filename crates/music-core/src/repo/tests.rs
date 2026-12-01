//! Table-driven tests for [`JsonRepo`]; excluded from coverage by file name.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tempfile::tempdir;

use super::*;
use crate::model::{Folder, FolderId, Track, TrackProblem};

#[derive(Clone, Copy)]
enum FailKind {
    Write,
    Io,
}

/// Deterministic writer: fails the first `fail_first` attempts, then writes.
struct TestWriter {
    attempts: AtomicUsize,
    fail_first: usize,
    kind: FailKind,
}

impl TestWriter {
    fn always_ok() -> Self {
        Self {
            attempts: AtomicUsize::new(0),
            fail_first: 0,
            kind: FailKind::Write,
        }
    }

    fn failing(fail_first: usize, kind: FailKind) -> Self {
        Self {
            attempts: AtomicUsize::new(0),
            fail_first,
            kind,
        }
    }
}

impl AtomicWriter for TestWriter {
    fn save(&self, path: &Path, bytes: &[u8]) -> Result<(), RepoError> {
        let attempt = self.attempts.fetch_add(1, Ordering::SeqCst);
        if attempt < self.fail_first {
            return Err(match self.kind {
                FailKind::Write => RepoError::Write,
                FailKind::Io => RepoError::Io(std::io::Error::other("denied")),
            });
        }
        std::fs::write(path, bytes).map_err(RepoError::Io)
    }
}

fn repo(dir: &Path) -> JsonRepo<TestWriter> {
    JsonRepo::new(dir, TestWriter::always_ok())
}

fn save_library(repo: &JsonRepo<TestWriter>, data: &LibraryFile) -> Result<(), RepoError> {
    LibraryRepo::save(repo, data)
}

fn load_library(repo: &JsonRepo<TestWriter>) -> Result<LibraryFile, RepoError> {
    LibraryRepo::load(repo)
}

fn save_state(repo: &JsonRepo<TestWriter>, data: &StateFile) -> Result<(), RepoError> {
    StateRepo::save(repo, data)
}

fn load_state(repo: &JsonRepo<TestWriter>) -> Result<StateFile, RepoError> {
    StateRepo::load(repo)
}

fn sample_track(name: &str) -> Track {
    Track {
        id: TrackId(format!(r"c:\music\{name}.mp3")),
        path: format!(r"C:\Music\{name}.mp3"),
        title: name.to_string(),
        artist: "artist".to_string(),
        album: "album".to_string(),
        duration_ms: Some(1_000),
        size_bytes: None,
        problem: None,
        added_seq: 1,
    }
}

fn sample_library() -> LibraryFile {
    LibraryFile {
        version: CURRENT_VERSION,
        folders: vec![Folder {
            id: FolderId(r"c:\music".to_string()),
            path: r"C:\Music".to_string(),
            unavailable: false,
        }],
        tracks: vec![sample_track("a"), sample_track("b")],
        favorites: vec![
            TrackId(r"c:\music\b.mp3".to_string()),
            TrackId(r"c:\music\a.mp3".to_string()),
        ],
    }
}

fn sample_state() -> StateFile {
    StateFile {
        version: CURRENT_VERSION,
        queue: vec![
            TrackId(r"c:\music\a.mp3".to_string()),
            TrackId(r"c:\music\b.mp3".to_string()),
        ],
        current: Some(1),
        repeat: RepeatMode::All,
        shuffle: true,
        history: Vec::new(),
        volume: 55,
        muted: true,
        position_ms: 0,
        sort_key: "artist".to_string(),
        sort_dir: "desc".to_string(),
        window: WindowState {
            x: 1,
            y: 2,
            w: 900,
            h: 600,
            dpi: 96,
        },
        maximized: true,
    }
}

fn write(dir: &Path, name: &str, body: &str) {
    std::fs::write(dir.join(name), body).expect("write fixture");
}

fn read(dir: &Path, name: &str) -> String {
    std::fs::read_to_string(dir.join(name)).expect("read fixture")
}

fn encoded<T: serde::Serialize>(data: &T) -> String {
    let mut text = serde_json::to_string_pretty(data).expect("serialize fixture");
    text.push('\n');
    text
}

fn archives(dir: &Path, stem: &str) -> Vec<String> {
    let prefix = format!("{stem}.corrupt-");
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .expect("read data dir")
        .flatten()
        .filter_map(|entry| entry.file_name().to_str().map(str::to_string))
        .filter(|name| name.starts_with(&prefix) && name.ends_with(".json"))
        .collect();
    names.sort();
    names
}

#[test]
fn library_save_round_trips_with_pretty_json_and_lf() {
    let dir = tempdir().unwrap();
    let repo = repo(dir.path());
    let library = sample_library();
    save_library(&repo, &library).expect("save");

    let bytes = std::fs::read(dir.path().join("library.json")).unwrap();
    let text = String::from_utf8(bytes).unwrap();
    assert!(text.ends_with('\n'));
    assert!(!text.contains('\r'), "JSON must use LF, not CRLF");
    assert!(text.contains("\"version\": 1"));
    assert_eq!(repo.w.attempts.load(Ordering::SeqCst), 1);

    assert_eq!(load_library(&repo).expect("load"), library);
}

#[test]
fn state_save_round_trips_and_filters_against_library() {
    let dir = tempdir().unwrap();
    let repo = repo(dir.path());
    save_library(&repo, &sample_library()).expect("save library");
    save_state(&repo, &sample_state()).expect("save state");
    assert!(read(dir.path(), "state.json").ends_with('\n'));
    assert_eq!(load_state(&repo).expect("load state"), sample_state());
}

#[test]
fn load_defaults_when_no_old_file_exists() {
    let dir = tempdir().unwrap();
    let repo = repo(dir.path());

    let library = load_library(&repo).expect("empty library");
    assert_eq!(library.version, CURRENT_VERSION);
    assert!(library.folders.is_empty());
    assert!(library.tracks.is_empty());
    assert!(library.favorites.is_empty());

    let state = load_state(&repo).expect("empty state");
    assert_eq!(state.version, CURRENT_VERSION);
    assert!(state.queue.is_empty());
    assert_eq!(state.current, None);
    assert_eq!(state.repeat, RepeatMode::Off);
    assert_eq!(state.volume, 72);
    assert_eq!(state.sort_key, "title");
    assert_eq!(state.sort_dir, "asc");
    assert_eq!(state.window.w, 900);
    assert!(!state.maximized);
}

#[test]
fn corrupt_main_falls_back_to_bak() {
    let dir = tempdir().unwrap();
    let repo = repo(dir.path());
    write(dir.path(), "library.json.bak", &encoded(&sample_library()));
    write(dir.path(), "library.json", "{ this is not json");

    assert_eq!(load_library(&repo).expect("bak fallback"), sample_library());
    // The corrupt main is kept until a successful save replaces it.
    assert!(archives(dir.path(), "library").is_empty());
}

#[test]
fn missing_main_uses_bak_then_defaults() {
    let dir = tempdir().unwrap();
    let repo = repo(dir.path());
    write(dir.path(), "library.json.bak", &encoded(&sample_library()));
    assert_eq!(load_library(&repo).expect("bak"), sample_library());

    std::fs::remove_file(dir.path().join("library.json.bak")).unwrap();
    assert_eq!(load_library(&repo).expect("default"), empty_library());
}

#[test]
fn double_corrupt_archives_and_keeps_three() {
    let dir = tempdir().unwrap();
    let repo = repo(dir.path());
    write(dir.path(), "library.json", "garbage");
    write(dir.path(), "library.json.bak", "also garbage");
    assert_eq!(load_library(&repo).expect("empty"), empty_library());
    assert_eq!(archives(dir.path(), "library").len(), 1);

    for _ in 0..4 {
        write(dir.path(), "library.json", "garbage again");
        assert_eq!(load_library(&repo).expect("empty"), empty_library());
    }
    assert_eq!(archives(dir.path(), "library").len(), MAX_ARCHIVES);
    assert!(
        dir.path().join("library.corrupt.old.json").exists(),
        "the fourth-oldest archive is renamed into the single prune slot"
    );
}

#[test]
fn second_corruption_in_the_same_second_gets_a_suffix() {
    let dir = tempdir().unwrap();
    let repo = repo(dir.path());
    let stamp = timestamp(SystemTime::now());
    let first = repo.archive_path_for("library", &stamp);
    std::fs::write(&first, "x").unwrap();
    let second = repo.archive_path_for("library", &stamp);
    assert_ne!(first, second);
    assert_eq!(
        second.file_name().unwrap().to_str().unwrap(),
        format!("library.corrupt-{stamp}-02.json")
    );
    std::fs::write(&second, "x").unwrap();
    let third = repo.archive_path_for("library", &stamp);
    assert_eq!(
        third.file_name().unwrap().to_str().unwrap(),
        format!("library.corrupt-{stamp}-03.json")
    );
}

#[test]
fn version_too_high_is_rejected_without_touching_the_file() {
    let dir = tempdir().unwrap();
    let repo = repo(dir.path());
    let future = "{\"version\": 2, \"queue\": []}";
    write(dir.path(), "state.json", future);

    assert!(matches!(
        load_state(&repo),
        Err(RepoError::VersionUnsupported(2))
    ));
    assert_eq!(read(dir.path(), "state.json"), future);

    write(dir.path(), "library.json", "{\"version\": 2}");
    assert!(matches!(
        load_library(&repo),
        Err(RepoError::VersionUnsupported(2))
    ));
    assert_eq!(read(dir.path(), "library.json"), "{\"version\": 2}");
}

#[test]
fn future_bak_is_rejected_after_main_parse_failure() {
    let dir = tempdir().unwrap();
    let repo = repo(dir.path());
    write(dir.path(), "library.json", "garbage");
    write(dir.path(), "library.json.bak", "{\"version\": 7}");

    assert!(matches!(
        load_library(&repo),
        Err(RepoError::VersionUnsupported(7))
    ));
}

#[test]
fn missing_main_with_an_unusable_bak_starts_empty() {
    let dir = tempdir().unwrap();
    let repo = repo(dir.path());

    // A future `.bak` is still a read-only signal, never a reset.
    write(dir.path(), "library.json.bak", "{\"version\": 9}");
    assert!(matches!(
        load_library(&repo),
        Err(RepoError::VersionUnsupported(9))
    ));

    // Both files unusable and the main already gone: default library.
    write(dir.path(), "library.json.bak", "garbage");
    assert_eq!(load_library(&repo).expect("default"), empty_library());
}

#[test]
fn json_without_a_version_field_is_archived_as_corrupt() {
    let dir = tempdir().unwrap();
    let repo = repo(dir.path());
    write(dir.path(), "library.json", "{\"tracks\": []}");
    assert_eq!(load_library(&repo).expect("empty"), empty_library());
    assert_eq!(archives(dir.path(), "library").len(), 1);
}

#[test]
fn queue_drops_ids_missing_from_the_library_and_keeps_current_track() {
    let dir = tempdir().unwrap();
    let repo = repo(dir.path());
    save_library(&repo, &sample_library()).expect("library");

    let mut state = sample_state();
    state.queue = vec![
        TrackId(r"c:\music\a.mp3".to_string()),
        TrackId(r"c:\music\missing.mp3".to_string()),
        TrackId(r"c:\music\b.mp3".to_string()),
        TrackId(r"c:\music\a.mp3".to_string()),
    ];
    state.current = Some(1); // the missing track
    save_state(&repo, &state).expect("state");
    let loaded = load_state(&repo).expect("filtered");
    assert_eq!(
        loaded.queue,
        vec![
            TrackId(r"c:\music\a.mp3".to_string()),
            TrackId(r"c:\music\b.mp3".to_string()),
        ]
    );
    assert_eq!(loaded.current, None, "the removed track was current");

    state.current = Some(2); // b
    save_state(&repo, &state).expect("state");
    assert_eq!(load_state(&repo).expect("filtered").current, Some(1));

    state.current = Some(99); // out of range
    save_state(&repo, &state).expect("state");
    assert_eq!(load_state(&repo).expect("filtered").current, None);
}

#[test]
fn queue_is_kept_when_the_library_cannot_be_read() {
    let dir = tempdir().unwrap();
    let repo = repo(dir.path());
    let mut state = sample_state();
    state.queue = vec![TrackId(r"c:\music\x.mp3".to_string())];
    state.current = Some(0);
    save_state(&repo, &state).expect("state");

    // No library.json at all.
    assert_eq!(load_state(&repo).expect("state"), state);

    // A future-version library is also "cannot tell", not "empty library".
    write(dir.path(), "library.json", "{\"version\": 2}");
    assert_eq!(load_state(&repo).expect("state"), state);
}

#[test]
fn favorites_are_filtered_to_known_tracks_and_deduplicated() {
    let dir = tempdir().unwrap();
    let repo = repo(dir.path());
    let mut library = sample_library();
    library.favorites = vec![
        TrackId(r"c:\music\b.mp3".to_string()),
        TrackId(r"c:\music\stale.mp3".to_string()),
        TrackId(r"c:\music\a.mp3".to_string()),
        TrackId(r"c:\music\b.mp3".to_string()),
    ];
    save_library(&repo, &library).expect("save");
    let loaded = load_library(&repo).expect("load");
    assert_eq!(
        loaded.favorites,
        vec![
            TrackId(r"c:\music\b.mp3".to_string()),
            TrackId(r"c:\music\a.mp3".to_string()),
        ]
    );
}

#[test]
fn history_is_filtered_to_known_tracks_and_deduplicated() {
    let dir = tempdir().unwrap();
    let repo = repo(dir.path());
    save_library(&repo, &sample_library()).expect("library");

    let mut state = sample_state();
    state.history = vec![
        TrackId(r"c:\music\b.mp3".to_string()),
        TrackId(r"c:\music\stale.mp3".to_string()),
        TrackId(r"c:\music\a.mp3".to_string()),
        TrackId(r"c:\music\b.mp3".to_string()),
    ];
    save_state(&repo, &state).expect("state");
    let loaded = load_state(&repo).expect("filtered");
    assert_eq!(
        loaded.history,
        vec![
            TrackId(r"c:\music\b.mp3".to_string()),
            TrackId(r"c:\music\a.mp3".to_string()),
        ]
    );
}

#[test]
fn history_is_capped_when_loading() {
    let dir = tempdir().unwrap();
    let repo = repo(dir.path());
    let mut library = sample_library();
    library.tracks = (0..(crate::HISTORY_CAP + 25))
        .map(|index| sample_track(&format!("t{index:03}")))
        .collect();
    save_library(&repo, &library).expect("library");

    let mut state = sample_state();
    state.history = library
        .tracks
        .iter()
        .map(|track| track.id.clone())
        .collect();
    save_state(&repo, &state).expect("state");
    let loaded = load_state(&repo).expect("capped");
    assert_eq!(loaded.history.len(), crate::HISTORY_CAP);
    assert_eq!(loaded.history[0].0, r"c:\music\t000.mp3");
}

#[test]
fn state_written_before_history_existed_still_loads() {
    let dir = tempdir().unwrap();
    let repo = repo(dir.path());
    save_library(&repo, &sample_library()).expect("library");
    // Exactly the v1 shape from architecture.md §9.1, with no `history` key.
    write(
        dir.path(),
        "state.json",
        r#"{"version":1,"queue":[],"current":null,"repeat":"off","shuffle":false,"volume":40,"muted":false,"position_ms":0,"sort_key":"title","sort_dir":"asc","window":{"x":0,"y":0,"w":900,"h":600,"dpi":96},"maximized":false}"#,
    );
    let loaded = load_state(&repo).expect("old state loads");
    assert!(loaded.history.is_empty());
    assert_eq!(loaded.volume, 40);
}

#[test]
fn load_reports_io_errors_instead_of_resetting() {
    let dir = tempdir().unwrap();
    let repo = repo(dir.path());
    std::fs::create_dir(dir.path().join("library.json")).unwrap();
    assert!(matches!(load_library(&repo), Err(RepoError::Io(_))));

    // A corrupt main with an unreadable `.bak` is an I/O error, not a reset.
    std::fs::remove_dir(dir.path().join("library.json")).unwrap();
    write(dir.path(), "library.json", "garbage");
    std::fs::create_dir(dir.path().join("library.json.bak")).unwrap();
    assert!(matches!(load_library(&repo), Err(RepoError::Io(_))));
}

#[test]
fn tmp_leftovers_are_ignored() {
    let dir = tempdir().unwrap();
    let repo = repo(dir.path());
    write(dir.path(), "library.json.tmp", "partial");
    assert_eq!(load_library(&repo).expect("default"), empty_library());

    save_library(&repo, &sample_library()).expect("save");
    write(dir.path(), "library.json.tmp", "stale partial");
    assert_eq!(load_library(&repo).expect("main"), sample_library());
}

#[test]
fn save_retries_and_succeeds_after_two_failures() {
    let dir = tempdir().unwrap();
    let repo = JsonRepo::new(dir.path(), TestWriter::failing(2, FailKind::Write));
    save_library(&repo, &sample_library()).expect("third attempt wins");
    assert_eq!(repo.w.attempts.load(Ordering::SeqCst), SAVE_ATTEMPTS);
}

#[test]
fn save_reports_write_after_three_failures() {
    for kind in [FailKind::Write, FailKind::Io] {
        let dir = tempdir().unwrap();
        let repo = JsonRepo::new(dir.path(), TestWriter::failing(usize::MAX, kind));
        assert!(matches!(
            save_library(&repo, &sample_library()),
            Err(RepoError::Write)
        ));
        assert_eq!(repo.w.attempts.load(Ordering::SeqCst), SAVE_ATTEMPTS);
        assert!(!dir.path().join("library.json").exists());
    }
}

#[cfg(windows)]
#[test]
#[allow(clippy::permissions_set_readonly_false)]
fn read_only_target_reports_write_after_retries() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("library.json");
    std::fs::write(&path, "old").unwrap();
    let mut permissions = std::fs::metadata(&path).unwrap().permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(&path, permissions).unwrap();

    let repo = repo(dir.path());
    assert!(matches!(
        save_library(&repo, &sample_library()),
        Err(RepoError::Write)
    ));
    assert_eq!(repo.w.attempts.load(Ordering::SeqCst), SAVE_ATTEMPTS);

    let mut permissions = std::fs::metadata(&path).unwrap().permissions();
    permissions.set_readonly(false);
    std::fs::set_permissions(&path, permissions).unwrap();
}

#[test]
fn corrupt_state_is_archived_under_its_own_prefix() {
    let dir = tempdir().unwrap();
    let repo = repo(dir.path());
    write(dir.path(), "state.json", "not json");
    assert_eq!(load_state(&repo).expect("default"), empty_state());
    assert_eq!(archives(dir.path(), "state").len(), 1);
}

#[test]
fn archive_is_a_noop_when_there_is_nothing_to_move() {
    let dir = tempdir().unwrap();
    let repo = repo(dir.path());
    repo.archive("library");
    assert!(archives(dir.path(), "library").is_empty());

    let missing = JsonRepo::new(dir.path().join("nope"), TestWriter::always_ok());
    missing.prune_archives("library");
    assert!(missing.archive_names("library").is_empty());
}

#[test]
fn prune_keeps_the_newest_three_archives() {
    let dir = tempdir().unwrap();
    let repo = repo(dir.path());
    for index in 1..=5 {
        write(
            dir.path(),
            &format!("library.corrupt-20260101-00000{index}.json"),
            "old",
        );
    }
    repo.prune_archives("library");
    assert_eq!(
        archives(dir.path(), "library"),
        vec![
            "library.corrupt-20260101-000003.json".to_string(),
            "library.corrupt-20260101-000004.json".to_string(),
            "library.corrupt-20260101-000005.json".to_string(),
        ]
    );
    assert!(dir.path().join("library.corrupt.old.json").exists());
}

#[test]
fn timestamp_is_utc_and_zero_padded() {
    assert_eq!(timestamp(UNIX_EPOCH), "19700101-000000");
    let leap_day = UNIX_EPOCH + Duration::from_secs(1_709_210_096);
    assert_eq!(timestamp(leap_day), "20240229-123456");
    let before_epoch = UNIX_EPOCH - Duration::from_secs(5);
    assert_eq!(timestamp(before_epoch), "19700101-000000");
}

#[test]
fn problem_tracks_round_trip_without_losing_the_problem() {
    let dir = tempdir().unwrap();
    let repo = repo(dir.path());
    let mut library = sample_library();
    library.tracks[0].problem = Some(TrackProblem::MetaUnreadable);
    library.tracks[0].duration_ms = None;
    save_library(&repo, &library).expect("save");
    assert_eq!(load_library(&repo).expect("load"), library);
}

#[test]
fn paths_are_built_under_the_data_directory() {
    let dir = tempdir().unwrap();
    let repo = repo(dir.path());
    assert_eq!(repo.dir(), dir.path());
    assert_eq!(repo.library_path(), dir.path().join("library.json"));
    assert_eq!(repo.state_path(), dir.path().join("state.json"));
    assert_eq!(
        repo.bak_path("state"),
        PathBuf::from(dir.path()).join("state.json.bak")
    );
}
