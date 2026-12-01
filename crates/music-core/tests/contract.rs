//! Contract tests: the persisted JSON must match architecture.md §9.1 exactly.

use music_core::{
    compare_tracks, normalize_id, E2eSnapshot, Folder, FolderId, LibraryFile, PlaybackState,
    RepeatMode, RowView, ScanProgress, StateFile, Track, TrackId, TrackProblem, ViewKind,
    WindowState,
};
use serde::Serialize;
use serde_json::json;
use std::cmp::Ordering;

const LIBRARY_GOLDEN: &str = include_str!("golden/library.json");
const STATE_GOLDEN: &str = include_str!("golden/state.json");
const TRACK_GOLDEN: &str = include_str!("golden/track.json");
const FOLDER_GOLDEN: &str = include_str!("golden/folder.json");

fn pretty<T: Serialize>(value: &T) -> String {
    let mut text = serde_json::to_string_pretty(value).expect("serialize");
    text.push('\n');
    text
}

fn sample_folder() -> Folder {
    Folder {
        id: FolderId(r"d:\music".to_string()),
        path: r"D:\Music".to_string(),
        unavailable: false,
    }
}

fn sample_track() -> Track {
    Track {
        id: TrackId(r"d:\music\a.mp3".to_string()),
        path: r"D:\Music\a.mp3".to_string(),
        title: "晴天".to_string(),
        artist: "周杰伦".to_string(),
        album: "叶惠美".to_string(),
        duration_ms: Some(269_000),
        size_bytes: Some(4_218_472),
        problem: None,
        added_seq: 17,
    }
}

fn sample_library() -> LibraryFile {
    LibraryFile {
        version: 1,
        folders: vec![sample_folder()],
        tracks: vec![sample_track()],
        favorites: vec![TrackId(r"d:\music\a.mp3".to_string())],
    }
}

fn sample_state() -> StateFile {
    StateFile {
        version: 1,
        queue: vec![TrackId(r"d:\music\a.mp3".to_string())],
        current: Some(0),
        repeat: RepeatMode::All,
        shuffle: false,
        history: Vec::new(),
        volume: 72,
        muted: false,
        position_ms: 0,
        sort_key: "title".to_string(),
        sort_dir: "asc".to_string(),
        window: WindowState {
            x: 200,
            y: 160,
            w: 900,
            h: 600,
            dpi: 96,
        },
        maximized: false,
    }
}

#[test]
fn track_json_matches_golden() {
    let track = sample_track();
    assert_eq!(pretty(&track), TRACK_GOLDEN);

    let parsed: Track = serde_json::from_str(TRACK_GOLDEN).expect("parse golden track");
    assert_eq!(parsed, track);
    assert_eq!(pretty(&parsed), TRACK_GOLDEN);
}

#[test]
fn folder_json_matches_golden() {
    let folder = sample_folder();
    assert_eq!(pretty(&folder), FOLDER_GOLDEN);

    let parsed: Folder = serde_json::from_str(FOLDER_GOLDEN).expect("parse golden folder");
    assert_eq!(parsed, folder);
    assert_eq!(pretty(&parsed), FOLDER_GOLDEN);
}

#[test]
fn library_json_matches_golden_and_documented_shape() {
    let library = sample_library();
    assert_eq!(pretty(&library), LIBRARY_GOLDEN);

    // The exact value from architecture.md §9.1, including key order-insensitive
    // shape, `null` options and lowercase enum strings.
    let documented = json!({
        "version": 1,
        "folders": [{ "id": "d:\\music", "path": "D:\\Music", "unavailable": false }],
        "tracks": [{
            "id": "d:\\music\\a.mp3", "path": "D:\\Music\\a.mp3",
            "title": "晴天", "artist": "周杰伦", "album": "叶惠美",
            "duration_ms": 269000, "size_bytes": 4218472, "problem": null, "added_seq": 17
        }],
        "favorites": ["d:\\music\\a.mp3"]
    });
    assert_eq!(
        serde_json::to_value(&library).expect("to value"),
        documented
    );

    let parsed: LibraryFile = serde_json::from_str(LIBRARY_GOLDEN).expect("parse golden library");
    assert_eq!(parsed, library);
    assert_eq!(pretty(&parsed), LIBRARY_GOLDEN);
}

#[test]
fn state_json_matches_golden_and_documented_shape() {
    let state = sample_state();
    assert_eq!(pretty(&state), STATE_GOLDEN);

    let documented = json!({
        "version": 1, "queue": ["d:\\music\\a.mp3"], "current": 0,
        "repeat": "all", "shuffle": false, "history": [], "volume": 72, "muted": false,
        "position_ms": 0, "sort_key": "title", "sort_dir": "asc",
        "window": { "x": 200, "y": 160, "w": 900, "h": 600, "dpi": 96 },
        "maximized": false
    });
    assert_eq!(serde_json::to_value(&state).expect("to value"), documented);

    let parsed: StateFile = serde_json::from_str(STATE_GOLDEN).expect("parse golden state");
    assert_eq!(parsed, state);
    assert_eq!(pretty(&parsed), STATE_GOLDEN);
}

#[test]
fn ids_are_transparent_strings() {
    let track_id = TrackId("d:\\music\\a.mp3".to_string());
    let folder_id = FolderId("d:\\music".to_string());
    assert_eq!(
        serde_json::to_string(&track_id).unwrap(),
        r#""d:\\music\\a.mp3""#
    );
    assert_eq!(serde_json::to_string(&folder_id).unwrap(), r#""d:\\music""#);
    assert_eq!(
        serde_json::from_str::<TrackId>(r#""a""#).unwrap(),
        TrackId("a".to_string())
    );
}

#[test]
fn options_are_null_not_missing_fields() {
    let mut track = sample_track();
    track.problem = Some(TrackProblem::DecodeFailed);
    track.duration_ms = None;
    track.size_bytes = None;
    let value = serde_json::to_value(&track).expect("to value");
    let object = value.as_object().expect("track object");
    assert!(object.contains_key("duration_ms"));
    assert!(object["duration_ms"].is_null());
    assert!(object.contains_key("size_bytes"));
    assert!(object["size_bytes"].is_null());
    assert_eq!(object["problem"], json!("decode_failed"));

    let mut state = sample_state();
    state.current = None;
    let value = serde_json::to_value(&state).expect("to value");
    let object = value.as_object().expect("state object");
    assert!(object.contains_key("current"));
    assert!(object["current"].is_null());
}

#[test]
fn enums_use_the_documented_lowercase_wire_format() {
    for (mode, wire) in [
        (RepeatMode::Off, r#""off""#),
        (RepeatMode::All, r#""all""#),
        (RepeatMode::One, r#""one""#),
    ] {
        assert_eq!(serde_json::to_string(&mode).unwrap(), wire);
    }
    for (view, wire) in [
        (ViewKind::All, r#""all""#),
        (ViewKind::Favorites, r#""favorites""#),
        (ViewKind::History, r#""history""#),
        (ViewKind::Queue, r#""queue""#),
    ] {
        assert_eq!(serde_json::to_string(&view).unwrap(), wire);
    }
    assert_eq!(
        serde_json::to_string(&TrackProblem::MetaUnreadable).unwrap(),
        r#""meta_unreadable""#
    );
}

#[test]
fn e2e_snapshot_carries_row_problem_and_last_scan_ms() {
    let snapshot = E2eSnapshot {
        pid: 42,
        state: PlaybackState::Idle,
        position_ms: 0,
        duration_ms: None,
        volume: 72,
        muted: false,
        view: ViewKind::All,
        row_count: 1,
        rows: vec![RowView {
            title: "晴天".to_string(),
            artist: "周杰伦".to_string(),
            duration_text: "4:29".to_string(),
            missing: false,
            problem: Some(TrackProblem::MetaUnreadable),
            favorite: true,
            selected: true,
        }],
        scan: ScanProgress {
            scanning: false,
            done: 1,
            total: 1,
            failed_folders: 0,
        },
        last_scan_ms: Some(1_234),
        window_rect: [-3000, 0, 900, 600],
        data_dir: r"D:\data".to_string(),
        queue: vec![TrackId(r"d:\music\a.mp3".to_string())],
        current: Some(0),
        message: None,
    };

    let value = serde_json::to_value(&snapshot).expect("to value");
    assert_eq!(value["rows"][0]["problem"], json!("meta_unreadable"));
    assert_eq!(value["last_scan_ms"], json!(1_234));
    assert!(value.as_object().unwrap().contains_key("last_scan_ms"));

    let parsed: E2eSnapshot = serde_json::from_value(value).expect("round trip");
    assert_eq!(parsed, snapshot);
}

#[test]
fn sort_dir_strings_match_the_total_order() {
    let mut first = sample_track();
    let mut second = sample_track();
    second.id = TrackId(r"d:\music\b.mp3".to_string());
    second.title = "稻香".to_string();
    first.title = "晴天".to_string();

    assert_eq!(
        compare_tracks(&first, &second, "title", "asc"),
        Ordering::Less
    );
    assert_eq!(
        compare_tracks(&first, &second, "title", "desc"),
        Ordering::Greater
    );
    assert_eq!(
        normalize_id(std::path::Path::new(r"D:\Music\B.mp3")).0,
        r"d:\music\b.mp3"
    );
}
