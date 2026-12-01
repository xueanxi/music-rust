//! Construction order from architecture.md §10.1: data dir → repositories →
//! library/state → player + transport → threads → backend → `App`.
//!
//! Nothing here creates a window; the host does that through eframe.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use crossbeam_channel::Sender;
use music_codec::{AudioTagWriter, AudioTags, Mp3Factory, WavFactory};
use music_core::{
    History, Library, LibraryRepo, PlayerCore, PlayerState, SourceFactory, StateFile, StateRepo,
    ThreadedScanner, ViewKind, WindowState,
};
use music_platform::{create_sink, Win32Writer, WmaFactory};
use tracing::{info, warn};

use crate::app::{App, SortDir, SortKey, UiState};
use crate::backend::{BackendChannels, HostRequest, LiveBackend};
use crate::config::AppConfig;
use crate::persist_thread::{self, Persisted};
use crate::playback_thread::{self, PlaybackHandle};
use crate::transport_real::RealTransport;

/// Everything `main` needs after construction.
pub struct Built {
    pub app: App,
    pub host_tx: Sender<HostRequest>,
    pub playback: PlaybackHandle,
    pub state: StateFile,
    pub data_dir: PathBuf,
    pub read_only: bool,
    pub config: AppConfig,
    pub instance: Option<music_platform::SingleInstance>,
}

/// Build the whole application graph. Errors are logged and degrade to a
/// smaller app rather than aborting: a corrupt state file must not prevent
/// playback of the library.
pub fn build(config: &AppConfig) -> Built {
    let (data_dir, read_only) = match &config.data_dir {
        Some(dir) => (dir.clone(), false),
        None => {
            // Read-only mode: keep everything in memory, point the writer at a
            // throwaway directory so no save can touch the user's data.
            let dir = std::env::temp_dir().join("music-rust-readonly");
            let _ = std::fs::create_dir_all(&dir);
            (dir, true)
        }
    };

    let repo = music_core::JsonRepo::new(&data_dir, Win32Writer::new());
    let library_file = match LibraryRepo::load(&repo) {
        Ok(file) => file,
        Err(err) => {
            warn!(%err, "could not load library; starting empty");
            music_core::LibraryFile {
                version: 1,
                folders: Vec::new(),
                tracks: Vec::new(),
                favorites: Vec::new(),
            }
        }
    };
    let mut state = match StateRepo::load(&repo) {
        Ok(file) => file,
        Err(err) => {
            warn!(%err, "could not load state; using defaults");
            default_state()
        }
    };
    if state.window.w == 0 || state.window.h == 0 {
        state.window = default_state().window;
    }

    let mut library = Library::from_file(library_file);
    // P20: drop queue ids whose tracks are gone.
    state.queue.retain(|id| library.track(id).is_some());
    state.current = match state.current {
        Some(index) if index < state.queue.len() => Some(index),
        _ if !state.queue.is_empty() => Some(0),
        _ => None,
    };

    let persisted = Persisted::new(library.to_file(), state.clone());
    let (persist, persist_errors) = persist_thread::spawn(repo, persisted);

    let player_state = PlayerState {
        queue: state.queue.clone(),
        current: state.current,
        repeat: state.repeat,
        shuffle: state.shuffle,
        volume: state.volume,
        muted: state.muted,
        position_ms: 0,
    };
    let mut core = PlayerCore::new(state.volume, state.muted);
    core.restore(&player_state);
    core.register_library(&library);

    // One list drives decoding and scanning: registering a factory here is all a new
    // container needs (the player, scanner and UI stay format-agnostic).
    let factories: Vec<Box<dyn SourceFactory>> = vec![
        Box::new(Mp3Factory::new()),
        Box::new(WavFactory::new()),
        Box::new(WmaFactory::new()),
    ];
    let extensions: Vec<&str> = factories
        .iter()
        .flat_map(|factory| factory.extensions().iter().copied())
        .collect();

    let audio = config.audio;
    let playback = playback_thread::spawn(core, move || {
        let sink = match create_sink(audio) {
            Ok(sink) => sink,
            Err(err) => {
                warn!(%err, "audio device unavailable; falling back to the null sink");
                create_sink(music_platform::AudioSinkKind::Null).expect("null sink cannot fail")
            }
        };
        Box::new(RealTransport::new(factories, sink))
    });

    let scanner = Arc::new(
        ThreadedScanner::new(
            Arc::new(music_core::FsWalker::with_extensions(&extensions)),
            Arc::new(AudioTags::new()),
            4,
        )
        .with_extensions(&extensions),
    );

    let (mut backend, BackendChannels { host_tx }) = LiveBackend::new(
        std::mem::take(&mut library),
        History::from_ids(state.history.clone()),
        player_state.clone(),
        playback.state.clone(),
        playback.position.clone(),
        scanner,
        Arc::new(AudioTagWriter::new()),
        persist,
        persist_errors,
        playback.events.clone(),
        data_dir.display().to_string(),
    );
    backend.start_all_scans();

    let ui = UiState {
        sort_key: SortKey::parse(&state.sort_key),
        sort_dir: SortDir::parse(&state.sort_dir),
        view: ViewKind::All,
        ..UiState::default()
    };
    let app = App::new(Box::new(backend), ui);

    info!(dir = %data_dir.display(), read_only, volume = state.volume, "application graph built");
    Built {
        app,
        host_tx,
        playback,
        state,
        data_dir,
        read_only,
        config: config.clone(),
        instance: None,
    }
}

/// Default `state.json` used when none exists.
pub fn default_state() -> StateFile {
    StateFile {
        version: 1,
        queue: Vec::new(),
        current: None,
        repeat: music_core::RepeatMode::Off,
        shuffle: false,
        history: Vec::new(),
        volume: 72,
        muted: false,
        position_ms: 0,
        sort_key: "title".to_owned(),
        sort_dir: "asc".to_owned(),
        window: WindowState {
            x: 0,
            y: 0,
            w: 900,
            h: 600,
            dpi: 96,
        },
        maximized: false,
    }
}

/// Poll interval for the E2E snapshot file (architecture.md §10.5).
pub const E2E_INTERVAL: Duration = Duration::from_millis(100);
