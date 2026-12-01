//! Port traits that decouple core logic from Windows, WASAPI and the file
//! system (architecture.md §3).
//!
//! This module contains declarations only: no method bodies, so it is the one
//! core file excluded from the 100 % coverage list.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossbeam_channel::Sender;

use crate::error::{AudioError, DecodeError, MetaError, RepoError, TagWriteError, WalkError};
use crate::message::{ScanId, ScanMsg};
use crate::model::{
    AudioChunk, AudioEvent, Folder, LibraryFile, SourceSpec, StateFile, TrackMeta, TrackTags,
};

/// One opened audio stream. The format is irrelevant to the player.
pub trait AudioSource: Send {
    fn spec(&self) -> SourceSpec;
    fn seek(&mut self, to: Duration) -> Result<(), DecodeError>;
    /// Rounds down to a frame boundary; returns the number of frames written
    /// (0 with `Eof` means the stream ended).
    fn next_chunk(&mut self, max_frames: usize) -> Result<(Vec<f32>, ChunkStatus), DecodeError>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChunkStatus {
    Data,
    Eof,
}

pub trait SourceFactory: Send + Sync {
    fn extensions(&self) -> &'static [&'static str];
    fn open(&self, path: &Path) -> Result<Box<dyn AudioSource>, DecodeError>;
}

/// The only decoder surface `PlayerCore` knows. Production: decoder + sink.
/// Tests: `FakeTransport`.
pub trait Transport: Send {
    fn open(&mut self, path: &Path, spec_hint: Option<Duration>)
        -> Result<SourceSpec, DecodeError>;
    fn seek(&mut self, to: Duration) -> Result<(), DecodeError>;
    /// Freeze the output position without dropping buffered audio. The default
    /// keeps transports written before this seam (T06a contract update) working.
    fn pause(&mut self) {}
    /// Continue from the frozen position.
    fn resume(&mut self) {}
    fn next_chunk(&mut self, max_frames: usize) -> Result<Option<AudioChunk>, DecodeError>;
    /// Hands the chunk back unchanged when the output queue is full.
    fn submit(&mut self, chunk: AudioChunk) -> Result<Option<AudioChunk>, AudioError>;
    fn flush(&mut self) -> Result<(), AudioError>;
    fn set_gain(&mut self, gain: f32);
    fn position(&self) -> Duration;
    fn poll_event(&mut self) -> Option<AudioEvent>;
    /// Drop the open source and its file handle without touching the mixer.
    /// `DeleteTrack` needs this on Windows: an open decoder keeps the file
    /// locked. Default no-op so test doubles stay small.
    fn close(&mut self) {}
    /// Final stop used by the playback thread on shutdown; default no-op so
    /// test doubles do not have to implement it.
    fn stop(&mut self) {}
}

pub trait AudioSink: Send {
    fn start(&mut self, spec: SourceSpec) -> Result<(), AudioError>;
    /// Non-blocking. When the internal queue (about 460 ms) is full it returns
    /// `Ok(Some(chunk))`, handing the data back to the caller.
    fn submit(&mut self, chunk: AudioChunk) -> Result<Option<AudioChunk>, AudioError>;
    /// Drops the internal queue and calls `IAudioClient::Reset`; the endpoint
    /// is not rebuilt. Used for seek and track changes.
    fn flush(&mut self) -> Result<(), AudioError>;
    fn set_gain(&mut self, gain: f32);
    /// Played duration from `IAudioClock`; frozen while paused and re-anchored
    /// across seeks.
    fn position(&self) -> Duration;
    fn poll_event(&mut self) -> Option<AudioEvent>;
    /// Reversible endpoint stop: buffered audio is dropped and `position`
    /// freezes, but the endpoint/thread stay alive so `resume` is cheap.
    /// Default is a no-op so test doubles stay small; real sinks must override.
    fn pause(&mut self) {}
    fn resume(&mut self) {}
    /// Final stop for a track change: drops the queue and re-anchors position.
    fn stop(&mut self);
}

pub trait DirWalker: Send + Sync {
    /// Directory errors are yielded as `Err` items and do not stop the walk.
    /// Symlinks and junctions are not followed.
    fn walk(&self, root: &Path)
        -> Box<dyn Iterator<Item = Result<PathBuf, WalkError>> + Send + '_>;
}

pub trait MetadataReader: Send + Sync {
    fn read(&self, path: &Path) -> Result<TrackMeta, MetaError>;

    /// Length estimate for a file whose tag could not be read (`NoTag`).
    /// Readers that do not parse the stream keep the `None` default.
    fn duration(&self, _path: &Path) -> Option<std::time::Duration> {
        None
    }

    /// Size of the file in bytes, stored on the row for the song table's size
    /// column. Readers without a filesystem view (test doubles) keep `None`.
    fn size(&self, _path: &Path) -> Option<u64> {
        None
    }
}

/// Writes edited title/artist back into the original file.
///
/// The implementation owns the per-format container details (ID3, RIFF INFO,
/// ASF); the backend only supplies the path and the two values. It must leave
/// the file untouched when it returns an error so the library row and the file
/// never disagree.
pub trait TagWriter: Send + Sync {
    fn write(&self, path: &Path, tags: &TrackTags) -> Result<(), TagWriteError>;
}

pub trait Clock: Send + Sync {
    fn now(&self) -> Instant;
}

pub trait Scanner: Send + Sync {
    fn start(&self, id: ScanId, folder: &Folder, tx: Sender<ScanMsg>) -> ScanHandle;
}

/// Cancellation token returned by [`Scanner::start`]. Set the flag to `true`
/// (via `handle.cancel.store(true, Ordering::SeqCst)`) to stop the session.
pub struct ScanHandle {
    pub cancel: Arc<AtomicBool>,
}

pub trait LibraryRepo: Send + Sync {
    fn load(&self) -> Result<LibraryFile, RepoError>;
    fn save(&self, data: &LibraryFile) -> Result<(), RepoError>;
}

pub trait StateRepo: Send + Sync {
    fn load(&self) -> Result<StateFile, RepoError>;
    fn save(&self, data: &StateFile) -> Result<(), RepoError>;
}

/// Filesystem side of the atomic write described in architecture.md §9.2.
pub trait AtomicWriter: Send + Sync {
    fn save(&self, path: &Path, bytes: &[u8]) -> Result<(), RepoError>;
}
