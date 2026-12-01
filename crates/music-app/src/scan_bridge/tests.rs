use std::path::PathBuf;

use music_core::error::MetaError;
use music_core::model::{FolderId, Track, TrackProblem};
use music_core::{normalize_id, Library, ScanId, ScanMsg};

use super::{Effect, ScanBridge};

fn library_with_folder(path: &str) -> (Library, FolderId) {
    let mut library = Library::new();
    library.add_folder(PathBuf::from(path));
    let folder = library.folders[0].id.clone();
    (library, folder)
}

fn track(path: &str) -> Track {
    Track {
        id: normalize_id(PathBuf::from(path).as_path()),
        path: path.to_owned(),
        title: path.rsplit('\\').next().unwrap_or(path).to_owned(),
        artist: String::new(),
        album: String::new(),
        duration_ms: None,
        size_bytes: Some(1_000),
        problem: None,
        added_seq: 0,
    }
}

#[test]
fn stale_generation_messages_are_ignored() {
    let (mut library, folder) = library_with_folder(r"C:\Music");
    let mut bridge = ScanBridge::new();
    bridge.begin(ScanId(2));

    let stale = ScanMsg::Batch {
        id: ScanId(1),
        folder: folder.clone(),
        tracks: vec![track(r"C:\Music\a.mp3")],
    };
    assert!(bridge.on_msg(&mut library, stale).is_none());
    assert_eq!(library.len(), 0);

    let current = ScanMsg::Batch {
        id: ScanId(2),
        folder,
        tracks: vec![track(r"C:\Music\a.mp3")],
    };
    assert!(matches!(
        bridge.on_msg(&mut library, current),
        Some(Effect::LibraryChanged)
    ));
    assert_eq!(library.len(), 1);
}

#[test]
fn failed_finish_never_marks_missing_but_the_next_success_does() {
    let (mut library, folder) = library_with_folder(r"C:\Music");
    let a = normalize_id(PathBuf::from(r"C:\Music\a.mp3").as_path());
    let b = normalize_id(PathBuf::from(r"C:\Music\b.mp3").as_path());
    let mut bridge = ScanBridge::new();

    bridge.begin(ScanId(1));
    assert!(bridge
        .on_msg(
            &mut library,
            ScanMsg::Batch {
                id: ScanId(1),
                folder: folder.clone(),
                tracks: vec![track(r"C:\Music\a.mp3"), track(r"C:\Music\b.mp3")],
            },
        )
        .is_some());
    assert!(bridge
        .on_msg(
            &mut library,
            ScanMsg::Finished {
                id: ScanId(1),
                folder: folder.clone(),
                ok: false,
            },
        )
        .is_some());
    assert_eq!(
        library.track(&b).expect("b").problem,
        None,
        "ok=false must not diff"
    );
    assert_eq!(library.track(&a).expect("a").problem, None);

    bridge.begin(ScanId(2));
    assert!(bridge
        .on_msg(
            &mut library,
            ScanMsg::Batch {
                id: ScanId(2),
                folder: folder.clone(),
                tracks: vec![track(r"C:\Music\a.mp3")],
            },
        )
        .is_some());
    assert!(bridge
        .on_msg(
            &mut library,
            ScanMsg::Finished {
                id: ScanId(2),
                folder,
                ok: true,
            },
        )
        .is_some());
    assert_eq!(
        library.track(&b).expect("b").problem,
        Some(TrackProblem::Missing),
        "a successful scan marks vanished files"
    );
    assert_eq!(library.track(&a).expect("a").problem, None);
}

#[test]
fn messages_for_a_removed_folder_are_ignored() {
    let (mut library, folder) = library_with_folder(r"C:\Music");
    let mut bridge = ScanBridge::new();
    bridge.begin(ScanId(1));
    assert!(bridge
        .on_msg(
            &mut library,
            ScanMsg::Batch {
                id: ScanId(1),
                folder: folder.clone(),
                tracks: vec![track(r"C:\Music\a.mp3")],
            },
        )
        .is_some());
    assert_eq!(library.len(), 1);

    library.remove_folder(&folder);
    assert_eq!(library.len(), 0);

    let late_batch = ScanMsg::Batch {
        id: ScanId(1),
        folder: folder.clone(),
        tracks: vec![track(r"C:\Music\a.mp3")],
    };
    assert!(bridge.on_msg(&mut library, late_batch).is_none());
    assert_eq!(library.len(), 0, "a removed folder must not come back");

    let late_finish = ScanMsg::Finished {
        id: ScanId(1),
        folder,
        ok: true,
    };
    assert!(bridge.on_msg(&mut library, late_finish).is_none());
    assert_eq!(library.len(), 0);
}

#[test]
fn started_and_finished_track_progress_and_last_scan_time() {
    let (mut library, folder) = library_with_folder(r"C:\Music");
    let mut bridge = ScanBridge::new();
    bridge.begin(ScanId(7));

    assert!(matches!(
        bridge.on_msg(
            &mut library,
            ScanMsg::Started {
                id: ScanId(7),
                folder: folder.clone(),
            }
        ),
        Some(Effect::Started)
    ));
    assert_eq!(bridge.progress().total, 1);
    assert!(bridge.progress().scanning);

    assert!(matches!(
        bridge.on_msg(
            &mut library,
            ScanMsg::Batch {
                id: ScanId(7),
                folder: folder.clone(),
                tracks: vec![track(r"C:\Music\a.mp3")],
            }
        ),
        Some(Effect::LibraryChanged)
    ));
    assert!(matches!(
        bridge.on_msg(
            &mut library,
            ScanMsg::Finished {
                id: ScanId(7),
                folder,
                ok: true,
            }
        ),
        Some(Effect::ScanFinished { ok: true, .. })
    ));
    assert_eq!(bridge.progress().done, 1);
    assert!(!bridge.progress().scanning);
    assert!(bridge.last_scan_ms().is_some());
}

#[test]
fn folder_failure_counts_but_does_not_change_tracks() {
    let (mut library, folder) = library_with_folder(r"C:\Music");
    let mut bridge = ScanBridge::new();
    bridge.begin(ScanId(3));
    assert!(bridge
        .on_msg(
            &mut library,
            ScanMsg::Started {
                id: ScanId(3),
                folder: folder.clone(),
            }
        )
        .is_some());

    let effect = bridge.on_msg(
        &mut library,
        ScanMsg::FolderFailed {
            id: ScanId(3),
            folder: folder.clone(),
            error: MetaError::Corrupt("bad".to_owned()),
        },
    );
    assert!(matches!(
        effect,
        Some(Effect::FolderFailed { folder: failed, .. }) if failed == folder
    ));
    assert_eq!(bridge.progress().failed_folders, 1);
    assert_eq!(library.len(), 0);
}
