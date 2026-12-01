//! Core domain contracts for music-rust.
//!
//! This crate must not depend on any UI or OS crate; see
//! `docs/architecture.md` §1.1 for the enforced allowlist. It holds the shared
//! model, ports, errors and messages, plus the pure library/queue/player logic.

#![allow(unused_crate_dependencies)]
#![deny(unsafe_code)]

pub mod error;
pub mod history;
pub mod library;
pub mod message;
pub mod model;
pub mod null_sink;
pub mod player;
pub mod ports;
pub mod queue;
pub mod repo;
pub mod scan;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
pub mod timeline;
pub mod volume;

pub use error::{
    AudioError, DecodeError, MetaError, RepoError, ScanError, TagWriteError, WalkError,
};
pub use history::{History, HISTORY_CAP};
pub use library::{AddFolder, Library};
pub use message::{
    Command, E2eSnapshot, PlaybackEvent, RowView, SaveRequest, ScanId, ScanMsg, ScanProgress,
    ViewKind,
};
pub use model::{
    AudioChunk, AudioEvent, Folder, FolderId, LibraryFile, PlaybackState, PlayerState, RepeatMode,
    SourceSpec, StateFile, Track, TrackId, TrackMeta, TrackProblem, TrackTags, WindowState,
};
pub use null_sink::NullSink;
pub use player::PlayerCore;
pub use ports::{
    AtomicWriter, AudioSink, AudioSource, ChunkStatus, Clock, DirWalker, LibraryRepo,
    MetadataReader, ScanHandle, Scanner, SourceFactory, StateRepo, TagWriter, Transport,
};
pub use queue::{EofAction, Queue};
pub use repo::JsonRepo;
pub use scan::{next_scan_id, FsWalker, ThreadedScanner};
#[cfg(any(test, feature = "test-support"))]
pub use test_support::{
    FakeAudioSource, FakeClock, FakeMetadataReader, FakeSourceFactory, FakeTransport, FakeWalker,
    MemoryRepo,
};
pub use timeline::{compare_tracks, normalize_id, path_for_open, sort_key};
pub use volume::{effective_gain, volume_to_gain, MAX_VOLUME};
