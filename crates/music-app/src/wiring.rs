//! Construction order from architecture.md §10.1: data dir → repositories →
//! library/state → player + transport → threads → backend → `App`.
//!
//! Nothing here creates a window; the host does that through eframe.

use std::path::{Path, PathBuf};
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
    migrate_window_once(&mut state, &data_dir, read_only, &repo);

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
            w: music_platform::DEFAULT_WINDOW_W as u32,
            h: music_platform::DEFAULT_WINDOW_H as u32,
            dpi: 96,
        },
        maximized: false,
    }
}

/// Poll interval for the E2E snapshot file (architecture.md §10.5).
pub const E2E_INTERVAL: Duration = Duration::from_millis(100);
/// Marker written once the pre-P25 default geometry has been replaced.
const WINDOW_GEOMETRY_MARKER: &str = ".window-720x480";

/// Shrink the saved window to the 720×480 default exactly once per data
/// directory (P25).
///
/// Changing only `DEFAULT_WINDOW_W/H` would do nothing for an existing profile:
/// `restore_rect` honours the saved rectangle. The marker makes the migration
/// once-only, so a later resize is saved and kept — the next launch sees the
/// marker and leaves the window alone.
fn migrate_window_once(
    state: &mut StateFile,
    data_dir: &Path,
    read_only: bool,
    repo: &dyn StateRepo,
) {
    let marker = data_dir.join(WINDOW_GEOMETRY_MARKER);
    if marker.exists() {
        return;
    }
    let scale = f64::from(state.window.dpi.max(96)) / 96.0;
    let w = (f64::from(music_platform::MIN_WINDOW_POINTS_W) * scale).round() as u32;
    let h = (f64::from(music_platform::MIN_WINDOW_POINTS_H) * scale).round() as u32;
    let changed = state.window.w != w || state.window.h != h;
    state.window.w = w;
    state.window.h = h;
    if !read_only {
        if changed {
            // Persist before the marker: if this process dies before the
            // debounced state push, the next launch must still see the new
            // geometry (otherwise the marker would keep the old large window).
            if let Err(err) = repo.save(state) {
                warn!(%err, "could not persist the migrated window; retrying next launch");
                return;
            }
        }
        if let Err(err) = std::fs::write(&marker, b"1\n") {
            warn!(%err, path = %marker.display(), "could not write window migration marker");
        }
    }
    info!(
        w = state.window.w,
        h = state.window.h,
        dpi = state.window.dpi,
        "window migrated to the 720x480 default"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved(w: u32, h: u32, dpi: u32) -> StateFile {
        let mut state = default_state();
        state.window = WindowState {
            x: 100,
            y: 100,
            w,
            h,
            dpi,
        };
        state
    }

    #[test]
    fn migration_shrinks_once_at_96_dpi() {
        let dir = tempfile::tempdir().unwrap();
        let repo = music_core::JsonRepo::new(dir.path(), Win32Writer::new());
        let mut state = saved(900, 600, 96);
        migrate_window_once(&mut state, dir.path(), false, &repo);
        assert_eq!((state.window.w, state.window.h), (720, 480));
        assert!(dir.path().join(WINDOW_GEOMETRY_MARKER).exists());
        let reloaded = StateRepo::load(&repo).unwrap();
        assert_eq!((reloaded.window.w, reloaded.window.h), (720, 480));
    }

    #[test]
    fn migration_in_read_only_keeps_the_shrink_in_memory_only() {
        let dir = tempfile::tempdir().unwrap();
        let repo = music_core::JsonRepo::new(dir.path(), Win32Writer::new());
        let mut state = saved(900, 600, 96);
        migrate_window_once(&mut state, dir.path(), true, &repo);
        assert_eq!((state.window.w, state.window.h), (720, 480));
        assert!(!dir.path().join(WINDOW_GEOMETRY_MARKER).exists());
    }

    #[test]
    fn an_already_default_window_still_gets_the_marker() {
        let dir = tempfile::tempdir().unwrap();
        let repo = music_core::JsonRepo::new(dir.path(), Win32Writer::new());
        let mut state = saved(720, 480, 96);
        migrate_window_once(&mut state, dir.path(), false, &repo);
        assert_eq!((state.window.w, state.window.h), (720, 480));
        assert!(dir.path().join(WINDOW_GEOMETRY_MARKER).exists());
    }

    #[test]
    fn migration_keeps_the_saved_geometry_after_the_marker_exists() {
        let dir = tempfile::tempdir().unwrap();
        let repo = music_core::JsonRepo::new(dir.path(), Win32Writer::new());
        let mut state = saved(1763, 1069, 192);
        migrate_window_once(&mut state, dir.path(), false, &repo);
        assert_eq!((state.window.w, state.window.h), (1440, 960));

        state.window.w = 1600;
        state.window.h = 1000;
        migrate_window_once(&mut state, dir.path(), false, &repo);
        assert_eq!((state.window.w, state.window.h), (1600, 1000));
    }
}
