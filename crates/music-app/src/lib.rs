//! music-rust application: egui shell, wiring and platform glue.
//!
//! The backend half of the wiring (T08a) lives in [`config`],
//! [`transport_real`], [`playback_thread`], [`persist_thread`] and
//! [`scan_bridge`]. None of these modules may import egui/eframe; the UI shell
//! (T07/T08b) consumes them through [`playback_thread::PlaybackHandle`] and
//! [`persist_thread::PersistHandle`].
#![allow(unused_crate_dependencies)]
#![deny(unsafe_code)]

/// Name shown to the user (window title, taskbar, Alt-Tab).
///
/// `music-rust` is only the project name: the repository, the crate and the
/// `music-rust.exe` binary keep it, as do the data directory, the log file,
/// the single-instance mutex and the AppUserModelID. Renaming those would
/// orphan existing `library.json` / `state.json` and split the taskbar group.
pub const APP_NAME: &str = "迷你音乐";

pub mod app;
pub mod backend;
pub mod config;
pub mod host;
pub mod perf;
pub mod persist_thread;
pub mod playback_thread;
pub mod reveal;
pub mod scan_bridge;
pub mod song_id;
pub mod transport_real;
pub mod ui;
pub mod wiring;

#[cfg(any(test, feature = "test-support"))]
pub use app::FakeBackend;
pub use app::{App, AppBackend, EframeApp, SortDir, SortKey, UiRequest, UiState};
pub use backend::{BackendChannels, HostRequest, LiveBackend};
pub use config::AppConfig;
pub use persist_thread::PersistHandle;
pub use playback_thread::PlaybackHandle;
pub use scan_bridge::ScanBridge;
pub use transport_real::RealTransport;
