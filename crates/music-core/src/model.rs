//! Shared data model (architecture.md §4 and §9.1).
//!
//! Every field here is part of a cross-crate contract: change it only after the
//! specification has changed.

use std::time::Duration;

use serde::{Deserialize, Serialize};

/// Normalized path key (decisions.md §4.1). Index only; never use it to open a
/// file — [`Track::path`] is the path for that.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TrackId(pub String);

/// Normalized path key of an imported folder.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct FolderId(pub String);

/// Why a track cannot be played (or may not be readable).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackProblem {
    Missing,
    DecodeFailed,
    MetaUnreadable,
    PermissionDenied,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Track {
    pub id: TrackId,
    /// Original absolute path, used to open the file and for display.
    pub path: String,
    pub title: String,
    /// Empty means “unknown artist”.
    pub artist: String,
    pub album: String,
    pub duration_ms: Option<u64>,
    /// Size of the file on disk, in bytes. `None` for rows loaded from a
    /// pre-size `library.json` until the next successful scan, or when the
    /// file could not be stat'ed.
    #[serde(default)]
    pub size_bytes: Option<u64>,
    pub problem: Option<TrackProblem>,
    /// Insertion sequence; only used for “recently added” and stable ordering.
    pub added_seq: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Folder {
    pub id: FolderId,
    pub path: String,
    /// Root missing or unreadable; it never clears its tracks' `problem`.
    pub unavailable: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RepeatMode {
    Off,
    All,
    One,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlaybackState {
    Idle,
    Loading,
    Playing,
    Paused,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayerState {
    pub queue: Vec<TrackId>,
    pub current: Option<usize>,
    pub repeat: RepeatMode,
    pub shuffle: bool,
    /// `0..=100`.
    pub volume: u8,
    pub muted: bool,
    /// Restored as `0` on startup.
    pub position_ms: u64,
}

/// Tags read from a file. Any field may be absent; callers fall back to the
/// file name or “未知艺术家” (decisions.md T11).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrackMeta {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub duration: Option<Duration>,
}

/// Values the tag editor is allowed to change in the original file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrackTags {
    pub title: String,
    /// Empty clears the artist tag.
    pub artist: String,
}

/// Format of one decoded stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourceSpec {
    pub sample_rate: u32,
    pub channels: u16,
    pub duration: Option<Duration>,
}

/// Interleaved `f32` samples.
pub type AudioChunk = Box<[f32]>;

/// Events raised by an [`crate::ports::AudioSink`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioEvent {
    Underrun,
    DeviceInvalidated,
    DeviceChanged { sample_rate: u32 },
    Closed,
}

/// Persisted window geometry, in physical pixels (decisions.md P13.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowState {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    pub dpi: u32,
}

/// `library.json`, version 1 (architecture.md §9.1).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryFile {
    pub version: u32,
    pub folders: Vec<Folder>,
    /// Canonical order: ascending `id`.
    pub tracks: Vec<Track>,
    /// Most recently favorited first.
    pub favorites: Vec<TrackId>,
}

/// `state.json`, version 1 (architecture.md §9.1).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateFile {
    pub version: u32,
    pub queue: Vec<TrackId>,
    pub current: Option<usize>,
    pub repeat: RepeatMode,
    pub shuffle: bool,
    /// Recently played ids, most recent first, at most [`crate::HISTORY_CAP`].
    /// `default` keeps files written before P22 readable.
    #[serde(default)]
    pub history: Vec<TrackId>,
    pub volume: u8,
    pub muted: bool,
    pub position_ms: u64,
    pub sort_key: String,
    /// `"asc"` or `"desc"`.
    pub sort_dir: String,
    pub window: WindowState,
    pub maximized: bool,
}
