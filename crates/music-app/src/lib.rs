//! music-rust application: egui shell, wiring and platform glue.
#![allow(unused_crate_dependencies)]
#![deny(unsafe_code)]

pub mod app;
pub mod ui;

#[cfg(any(test, feature = "test-support"))]
pub use app::FakeBackend;
pub use app::{App, AppBackend, EframeApp, SortDir, SortKey, UiRequest, UiState};
