//! Library rules from architecture.md §4.2 and decisions.md P12.1/P19.

use std::path::PathBuf;

use super::*;
use crate::model::{Folder, LibraryFile, Track, TrackId, TrackProblem};
use crate::timeline::normalize_id;

fn folder_id(path: &str) -> FolderId {
    FolderId(normalize_id(Path::new(path)).0)
}

fn track(id: &str, title: &str) -> Track {
    Track {
        id: TrackId(id.to_string()),
        path: format!(r"C:\Music\{id}.mp3"),
        title: title.to_string(),
        artist: String::new(),
        album: String::new(),
        duration_ms: None,
        size_bytes: None,
        problem: None,
        added_seq: 0,
    }
}

fn library_with(folder: &str, ids: &[&str]) -> Library {
    let mut library = Library::new();
    library.add_folder(PathBuf::from(folder));
    library.apply_batch(
        &folder_id(folder),
        ids.iter().map(|id| track(id, id)).collect(),
    );
    library
}

#[test]
fn from_file_rebuilds_sequence_and_filters_favorites() {
    let file = LibraryFile {
        version: 1,
        folders: vec![Folder {
            id: folder_id(r"C:\Music"),
            path: r"C:\Music".to_string(),
            unavailable: false,
        }],
        tracks: vec![
            Track {
                added_seq: 5,
                ..track(r"c:\music\b.mp3", "B")
            },
            Track {
                added_seq: 2,
                ..track(r"c:\music\a.mp3", "A")
            },
            // Duplicate id: the first record wins.
            Track {
                title: "duplicate".to_string(),
                added_seq: 9,
                ..track(r"c:\music\a.mp3", "A")
            },
        ],
        favorites: vec![
            TrackId(r"c:\music\a.mp3".to_string()),
            TrackId(r"c:\music\missing.mp3".to_string()),
            TrackId(r"c:\music\a.mp3".to_string()),
        ],
    };

    let library = Library::from_file(file);
    assert_eq!(library.len(), 2, "duplicate track ids must collapse");
    assert_eq!(library.next_seq, 10, "next_seq is max(added_seq)+1");
    assert_eq!(
        library
            .track(&TrackId(r"c:\music\a.mp3".into()))
            .unwrap()
            .title,
        "A"
    );
    assert_eq!(library.favorites, vec![TrackId(r"c:\music\a.mp3".into())]);

    let roundtrip = library.to_file();
    assert_eq!(roundtrip.version, 1);
    assert_eq!(roundtrip.tracks.len(), 2);
    assert_eq!(roundtrip.folders, library.folders);
    assert_eq!(roundtrip.favorites, library.favorites);
}

#[test]
fn add_folder_merges_nested_records_in_both_directions() {
    let mut library = Library::new();
    let child = PathBuf::from(r"C:\Music\Sub");
    assert_eq!(library.add_folder(child.clone()), AddFolder::Added);
    assert_eq!(
        library.add_folder(child.clone()),
        AddFolder::AlreadyPresent,
        "exact duplicate"
    );

    let parent = PathBuf::from(r"C:\Music");
    assert_eq!(
        library.add_folder(parent.clone()),
        AddFolder::Merged,
        "new parent overlaps its registered child"
    );
    assert_eq!(
        library.folders.len(),
        2,
        "nested folder records are allowed"
    );
    assert_eq!(library.folders[1].id, folder_id(r"C:\Music"));

    assert_eq!(
        library.add_folder(PathBuf::from(r"C:\Music\Sub\Deeper")),
        AddFolder::Merged,
        "child of a registered parent"
    );
    assert_eq!(library.folders.len(), 3);

    assert_eq!(
        library.add_folder(PathBuf::from(r"D:\Other")),
        AddFolder::Added
    );
    assert_eq!(library.folders.len(), 4);
}

#[test]
fn add_folder_reactivates_an_unavailable_folder() {
    let mut library = Library::new();
    library.add_folder(PathBuf::from(r"C:\Music"));
    let id = folder_id(r"C:\Music");
    library.set_folder_unavailable(&id, true);
    assert!(library.folder(&id).unwrap().unavailable);

    assert_eq!(
        library.add_folder(PathBuf::from(r"C:\Music")),
        AddFolder::AlreadyPresent
    );
    assert!(!library.folder(&id).unwrap().unavailable);
}

#[test]
fn add_folder_handles_an_unresolvable_path() {
    let mut library = Library::new();
    assert_eq!(library.add_folder(PathBuf::new()), AddFolder::Added);
    assert_eq!(library.folders.len(), 1);
    assert_eq!(library.folders[0].id, FolderId(String::new()));
}

#[test]
fn remove_folder_keeps_tracks_still_covered_by_another_folder() {
    let mut library = Library::new();
    library.add_folder(PathBuf::from(r"C:\Music"));
    library.add_folder(PathBuf::from(r"C:\Music\Sub"));
    library.apply_batch(
        &folder_id(r"C:\Music"),
        vec![track(r"c:\music\a.mp3", "A"), track(r"c:\music\c.mp3", "C")],
    );
    library.apply_batch(
        &folder_id(r"C:\Music\Sub"),
        vec![track(r"c:\music\sub\b.mp3", "B")],
    );
    library.toggle_favorite(&TrackId(r"c:\music\a.mp3".into()));
    library.toggle_favorite(&TrackId(r"c:\music\sub\b.mp3".into()));

    let removed = library.remove_folder(&folder_id(r"C:\Music"));
    assert_eq!(
        removed,
        vec![
            TrackId(r"c:\music\a.mp3".into()),
            TrackId(r"c:\music\c.mp3".into())
        ],
        "nested folder tracks survive; uncovered tracks are removed"
    );
    assert_eq!(library.len(), 1);
    assert!(library
        .track(&TrackId(r"c:\music\sub\b.mp3".into()))
        .is_some());
    assert_eq!(
        library.favorites,
        vec![TrackId(r"c:\music\sub\b.mp3".into())],
        "favorites of removed tracks are dropped"
    );
}

#[test]
fn remove_folder_last_folder_drops_every_track() {
    let mut library = library_with(r"C:\Music", &[r"c:\music\a.mp3"]);
    let removed = library.remove_folder(&folder_id(r"C:\Music"));
    assert_eq!(removed.len(), 1);
    assert!(library.is_empty());
    assert!(library.folders.is_empty());
}

#[test]
fn remove_unknown_folder_is_a_noop() {
    let mut library = library_with(r"C:\Music", &[r"c:\music\a.mp3"]);
    assert!(library.remove_folder(&folder_id(r"D:\Nope")).is_empty());
    assert_eq!(library.len(), 1);
}

#[test]
fn apply_batch_assigns_sequence_and_refreshes_stored_metadata() {
    let mut library = Library::new();
    let folder = folder_id(r"C:\Music");
    library.add_folder(PathBuf::from(r"C:\Music"));

    library.apply_batch(
        &folder,
        vec![
            Track {
                added_seq: 99,
                size_bytes: Some(1_000),
                ..track(r"c:\music\a.mp3", "First")
            },
            track(r"c:\music\b.mp3", "B"),
        ],
    );
    assert_eq!(library.next_seq, 2);
    assert_eq!(
        library
            .track(&TrackId(r"c:\music\a.mp3".into()))
            .unwrap()
            .added_seq,
        0
    );
    assert_eq!(
        library
            .track(&TrackId(r"c:\music\b.mp3".into()))
            .unwrap()
            .added_seq,
        1
    );

    library.set_problem(&TrackId(r"c:\music\a.mp3".into()), TrackProblem::Missing);
    library.set_problem(
        &TrackId(r"c:\music\b.mp3".into()),
        TrackProblem::DecodeFailed,
    );
    library.apply_batch(
        &folder,
        vec![
            Track {
                title: "Renamed".to_string(),
                size_bytes: Some(2_000),
                ..track(r"c:\music\a.mp3", "First")
            },
            track(r"c:\music\b.mp3", "B"),
        ],
    );
    let a = library.track(&TrackId(r"c:\music\a.mp3".into())).unwrap();
    assert_eq!(
        a.title, "Renamed",
        "a rescan refreshes the stored text, keeping id and sequence"
    );
    assert_eq!(a.added_seq, 0, "the original sequence is preserved");
    assert_eq!(
        a.size_bytes,
        Some(2_000),
        "a rescan refreshes the stored file size"
    );
    assert_eq!(a.problem, None, "rediscovery clears Missing");
    assert_eq!(
        library
            .track(&TrackId(r"c:\music\b.mp3".into()))
            .unwrap()
            .problem,
        Some(TrackProblem::DecodeFailed),
        "DecodeFailed is never overwritten by a scan"
    );

    library.apply_batch(
        &folder,
        vec![Track {
            title: "filename fallback".to_string(),
            problem: Some(TrackProblem::MetaUnreadable),
            ..track(r"c:\music\a.mp3", "First")
        }],
    );
    assert_eq!(
        library
            .track(&TrackId(r"c:\music\a.mp3".into()))
            .unwrap()
            .title,
        "Renamed",
        "an unreadable tag must not replace text the file had before"
    );
}

#[test]
fn finish_scan_diffs_only_after_a_successful_scan() {
    let mut library = Library::new();
    let folder = folder_id(r"C:\Music");
    library.add_folder(PathBuf::from(r"C:\Music"));
    library.apply_batch(
        &folder,
        vec![
            track(r"c:\music\a.mp3", "A"),
            track(r"c:\music\b.mp3", "B"),
            track(r"c:\music\d.mp3", "D"),
            track(r"d:\outside\c.mp3", "C"),
        ],
    );
    library.set_problem(
        &TrackId(r"c:\music\b.mp3".into()),
        TrackProblem::DecodeFailed,
    );

    library.finish_scan(&folder, false);
    for id in ["a", "d"] {
        assert_eq!(
            library
                .track(&TrackId(format!(r"c:\music\{id}.mp3")))
                .unwrap()
                .problem,
            None,
            "ok=false must not diff ({id})"
        );
    }
    assert_eq!(
        library
            .track(&TrackId(r"c:\music\b.mp3".into()))
            .unwrap()
            .problem,
        Some(TrackProblem::DecodeFailed),
        "ok=false leaves existing problems untouched"
    );

    library.apply_batch(&folder, vec![track(r"c:\music\a.mp3", "A")]);
    library.finish_scan(&folder, true);
    assert_eq!(
        library
            .track(&TrackId(r"c:\music\a.mp3".into()))
            .unwrap()
            .problem,
        None,
        "seen tracks are clean"
    );
    assert_eq!(
        library
            .track(&TrackId(r"c:\music\b.mp3".into()))
            .unwrap()
            .problem,
        Some(TrackProblem::DecodeFailed),
        "a scan never overwrites DecodeFailed"
    );
    assert_eq!(
        library
            .track(&TrackId(r"c:\music\d.mp3".into()))
            .unwrap()
            .problem,
        Some(TrackProblem::Missing)
    );
    assert_eq!(
        library
            .track(&TrackId(r"d:\outside\c.mp3".into()))
            .unwrap()
            .problem,
        None,
        "tracks outside the scanned folder are untouched"
    );

    // Rediscovery clears Missing again.
    library.apply_batch(&folder, vec![track(r"c:\music\d.mp3", "D")]);
    assert_eq!(
        library
            .track(&TrackId(r"c:\music\d.mp3".into()))
            .unwrap()
            .problem,
        None
    );
}

#[test]
fn finish_scan_with_no_batches_marks_the_whole_folder_missing() {
    let mut library = library_with(r"C:\Music", &[r"c:\music\a.mp3"]);
    let folder = folder_id(r"C:\Music");
    library.finish_scan(&folder, false);
    library.apply_batch(&folder, Vec::new());
    library.finish_scan(&folder, true);
    assert_eq!(
        library
            .track(&TrackId(r"c:\music\a.mp3".into()))
            .unwrap()
            .problem,
        Some(TrackProblem::Missing)
    );
}

#[test]
fn toggle_favorite_keeps_most_recent_first() {
    let mut library = library_with(r"C:\Music", &[r"c:\music\a.mp3", r"c:\music\b.mp3"]);
    let a = TrackId(r"c:\music\a.mp3".into());
    let b = TrackId(r"c:\music\b.mp3".into());

    library.toggle_favorite(&TrackId(r"c:\music\nope.mp3".into()));
    assert!(library.favorites.is_empty(), "unknown ids are ignored");

    library.toggle_favorite(&a);
    assert_eq!(library.favorites, vec![a.clone()]);
    library.toggle_favorite(&b);
    assert_eq!(library.favorites, vec![b.clone(), a.clone()]);
    library.toggle_favorite(&a);
    assert_eq!(library.favorites, vec![b.clone()], "toggling off removes a");
    library.toggle_favorite(&a);
    assert_eq!(library.favorites, vec![a.clone(), b.clone()]);
    assert!(library.is_favorite(&a));
    assert!(library.is_favorite(&b));
}

#[test]
fn clean_missing_removes_records_and_favorites_only() {
    let mut library = library_with(r"C:\Music", &[r"c:\music\a.mp3", r"c:\music\b.mp3"]);
    let a = TrackId(r"c:\music\a.mp3".into());
    let b = TrackId(r"c:\music\b.mp3".into());
    library.set_problem(&a, TrackProblem::Missing);
    library.set_problem(&b, TrackProblem::DecodeFailed);
    library.toggle_favorite(&a);
    library.toggle_favorite(&b);

    assert_eq!(library.clean_missing(), vec![a.clone()]);
    assert!(library.track(&a).is_none());
    assert!(library.track(&b).is_some());
    assert_eq!(library.favorites, vec![b]);
}

#[test]
fn accessors_and_problem_setters_behave() {
    let mut library = library_with(r"C:\Music", &[r"c:\music\a.mp3"]);
    let id = TrackId(r"c:\music\a.mp3".into());
    let folder = folder_id(r"C:\Music");

    assert!(library.track_mut(&id).is_some());
    library.track_mut(&id).unwrap().title = "Changed".to_string();
    assert_eq!(library.track(&id).unwrap().title, "Changed");
    assert!(library.track_mut(&TrackId("nope".into())).is_none());

    library.set_problem(&TrackId("nope".into()), TrackProblem::Missing);
    library.set_problem(&id, TrackProblem::MetaUnreadable);
    assert_eq!(
        library.track(&id).unwrap().problem,
        Some(TrackProblem::MetaUnreadable)
    );

    library.set_folder_unavailable(&folder, true);
    assert!(library.folder(&folder).unwrap().unavailable);
    library.set_folder_unavailable(&folder, false);
    assert!(!library.folder(&folder).unwrap().unavailable);
    assert!(library.folder(&folder_id(r"D:\Nope")).is_none());
    assert_eq!(library.len(), 1);
    assert!(!library.is_empty());
}

#[test]
fn library_file_conversions_match() {
    let library = library_with(r"C:\Music", &[r"c:\music\a.mp3"]);
    let file = LibraryFile::from(&library);
    let rebuilt = Library::from(file);
    assert_eq!(rebuilt.tracks, library.tracks);
    assert_eq!(rebuilt.folders, library.folders);
    assert_eq!(rebuilt.favorites, library.favorites);
    assert_eq!(rebuilt.next_seq, library.next_seq);
}

#[test]
fn set_folder_unavailable_ignores_unknown_ids() {
    let mut library = library_with(r"C:\Music", &[r"c:\music\a.mp3"]);
    library.set_folder_unavailable(&folder_id(r"D:\Nope"), true);
    assert!(library.folder(&folder_id(r"D:\Nope")).is_none());
}

#[test]
fn finish_scan_treats_a_track_id_equal_to_the_folder_as_inside() {
    let mut library = Library::new();
    let folder = FolderId("c:".to_string());
    library.folders.push(Folder {
        id: folder.clone(),
        path: "C:".to_string(),
        unavailable: false,
    });
    library.tracks.insert(
        TrackId("c:".to_string()),
        Track {
            id: TrackId("c:".to_string()),
            path: "C:".to_string(),
            title: "Root".to_string(),
            artist: String::new(),
            album: String::new(),
            duration_ms: None,
            size_bytes: None,
            problem: None,
            added_seq: 0,
        },
    );
    library.finish_scan(&folder, true);
    assert_eq!(
        library.tracks.values().next().unwrap().problem,
        Some(TrackProblem::Missing)
    );
}
