//! Core domain contracts for music-rust.
//!
//! This crate must not depend on any UI or OS crate; see
//! `docs/architecture.md` §1.1 for the enforced allowlist. It holds only the
//! shared model, ports, errors and messages: library/queue/player/repo/scan
//! behaviour lives in T03/T04.
#![allow(unused_crate_dependencies)]
#![deny(unsafe_code)]

pub mod error;
pub mod message;
pub mod model;
pub mod ports;
pub mod repo;
pub mod scan;
pub mod timeline;
pub mod volume;

pub use error::{AudioError, DecodeError, MetaError, RepoError, ScanError, WalkError};
pub use message::{
    Command, E2eSnapshot, PlaybackEvent, RowView, SaveRequest, ScanId, ScanMsg, ScanProgress,
    ViewKind,
};
pub use model::{
    AudioChunk, AudioEvent, Folder, FolderId, LibraryFile, PlaybackState, PlayerState, RepeatMode,
    SourceSpec, StateFile, Track, TrackId, TrackMeta, TrackProblem, WindowState,
};
pub use ports::{
    AtomicWriter, AudioSink, AudioSource, ChunkStatus, Clock, DirWalker, LibraryRepo,
    MetadataReader, ScanHandle, Scanner, SourceFactory, StateRepo, Transport,
};
pub use repo::JsonRepo;
pub use scan::{next_scan_id, FsWalker, ThreadedScanner};
pub use timeline::{compare_tracks, normalize_id, path_for_open, sort_key};
pub use volume::{effective_gain, volume_to_gain, MAX_VOLUME};
