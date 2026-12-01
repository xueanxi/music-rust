//! Frozen message enums (architecture.md §5 and §10.5).

use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::error::MetaError;
use crate::model::{AudioEvent, FolderId, PlaybackState, RepeatMode, Track, TrackId, TrackProblem};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ScanId(pub u64);

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    SetQueue {
        items: Vec<TrackId>,
        start: usize,
    },
    Play,
    Pause,
    Toggle,
    Stop,
    Next,
    Prev,
    Seek(Duration),
    SetVolume(u8),
    ToggleMute,
    SetRepeat(RepeatMode),
    SetShuffle(bool),
    /// Remove `id` from the queue and release its decoder; the backend deletes
    /// the library row and the file after the `TrackDeleted` acknowledgement.
    DeleteTrack {
        id: TrackId,
    },
    /// Rewrite title/artist in the original file. The playback thread closes
    /// the decoder first when `id` is the current track, then acknowledges with
    /// [`PlaybackEvent::TrackTagsReady`] so the backend can write safely.
    UpdateTrackTags {
        id: TrackId,
        title: String,
        artist: String,
    },
    QueueMove {
        from: usize,
        to: usize,
    },
    QueueRemove {
        index: usize,
    },
    ImportFolders(Vec<PathBuf>),
    RemoveFolder(FolderId),
    RescanAll,
    CleanMissing,
    Shutdown,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PlaybackEvent {
    State(PlaybackState),
    /// Volume/mute changed; the payload is authoritative so the UI does not
    /// have to race the playback thread's snapshot publish.
    VolumeChanged {
        volume: u8,
        muted: bool,
    },
    /// Repeat/shuffle changed, with the same "payload is authoritative" rule as
    /// [`Self::VolumeChanged`]: the UI must not have to wait for the next track
    /// change (or a snapshot read) to repaint the two transport icons.
    ModeChanged {
        repeat: RepeatMode,
        shuffle: bool,
    },
    TrackChanged {
        id: TrackId,
        index: usize,
    },
    Position {
        position_ms: u64,
        duration_ms: Option<u64>,
    },
    TrackFailed {
        id: TrackId,
        problem: TrackProblem,
    },
    Audio(AudioEvent),
    /// Acknowledgement that `DeleteTrack` removed the queue entry and closed
    /// the decoder, so the file is no longer locked.
    TrackDeleted {
        id: TrackId,
    },
    /// Acknowledgement that `UpdateTrackTags` closed the decoder (when the
    /// track was current), so the backend may rewrite the file's tags.
    TrackTagsReady {
        id: TrackId,
        title: String,
        artist: String,
    },
    QueueChanged {
        len: usize,
        current: Option<usize>,
    },
}

#[derive(Debug)]
pub enum ScanMsg {
    Started {
        id: ScanId,
        folder: FolderId,
    },
    Batch {
        id: ScanId,
        folder: FolderId,
        tracks: Vec<Track>,
    },
    FolderFailed {
        id: ScanId,
        folder: FolderId,
        error: MetaError,
    },
    Finished {
        id: ScanId,
        folder: FolderId,
        ok: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveRequest {
    Library,
    State,
    Both,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ViewKind {
    All,
    Favorites,
    /// Recently played tracks, newest first (decisions.md P22).
    History,
    Queue,
}

/// One row of the song table, as exposed to tests through `E2eSnapshot`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RowView {
    pub title: String,
    pub artist: String,
    pub duration_text: String,
    pub missing: bool,
    pub problem: Option<TrackProblem>,
    pub favorite: bool,
    pub selected: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanProgress {
    pub scanning: bool,
    pub done: usize,
    pub total: usize,
    pub failed_folders: usize,
}

/// `MUSIC_E2E_DUMP` snapshot (architecture.md §10.5).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct E2eSnapshot {
    pub pid: u32,
    pub state: PlaybackState,
    pub position_ms: u64,
    pub duration_ms: Option<u64>,
    pub volume: u8,
    pub muted: bool,
    pub view: ViewKind,
    pub row_count: usize,
    pub rows: Vec<RowView>,
    pub scan: ScanProgress,
    /// Wall-clock milliseconds of the most recently completed scan.
    pub last_scan_ms: Option<u64>,
    pub window_rect: [i32; 4],
    pub data_dir: String,
    pub queue: Vec<TrackId>,
    pub current: Option<usize>,
    pub message: Option<String>,
}
