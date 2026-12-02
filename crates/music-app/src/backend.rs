//! Production [`AppBackend`]: owns the library, mirrors the player snapshot and
//! applies scan messages. Everything that is not UI lives here; the UI only
//! sees the read-only trait from `app.rs` plus `App::e2e_snapshot`.
//!
//! Commands flow **out** through `MusicApp::take_commands`; the few operations
//! the frozen `Command` enum cannot express (folder picker, favourites) arrive
//! as [`HostRequest`]s on a channel so the host never needs a `&mut` handle to
//! the backend.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender};
use music_core::{
    AudioEvent, FolderId, History, Library, LibraryFile, PlaybackEvent, PlayerState, Queue,
    RepeatMode, RepoError, SaveRequest, ScanHandle, ScanId, ScanMsg, ScanProgress, Scanner,
    StateFile, TagWriter, TrackId, TrackProblem, TrackTags, ViewKind, WindowState,
};
use tracing::{debug, warn};

use crate::app::AppBackend;
use crate::persist_thread::PersistHandle;
use crate::scan_bridge::{Effect, ScanBridge};

/// Operations the UI asks for that are not [`music_core::Command`]s.
#[derive(Debug)]
pub enum HostRequest {
    /// User picked one or more folders in the OS dialog.
    AddFolder(PathBuf),
    RemoveFolder(FolderId),
    RescanAll,
    CleanMissing,
    ToggleFavorite(TrackId),
    /// UI-owned persistence fields, pushed whenever they change.
    UiState {
        sort_key: String,
        sort_dir: String,
        window: WindowState,
        maximized: bool,
        view: ViewKind,
    },
    /// Cancel scans, save both files synchronously, then ack.
    Shutdown(Sender<()>),
}

/// Snapshot of UI-owned fields that live in `state.json`.
#[derive(Clone, Debug)]
struct UiSnapshot {
    sort_key: String,
    sort_dir: String,
    window: WindowState,
    maximized: bool,
    /// Persisted for state.json even though the backend never reads it back.
    #[allow(dead_code)]
    view: ViewKind,
}

impl Default for UiSnapshot {
    fn default() -> Self {
        Self {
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
            view: ViewKind::All,
        }
    }
}

/// The real backend handed to [`crate::app::App`].
pub struct LiveBackend {
    library: Library,
    /// Recently played ids (decisions.md P22), newest first.
    history: History,
    queue: Queue,
    player: PlayerState,
    position: Arc<AtomicU64>,
    bridge: ScanBridge,
    scan_rx: Receiver<ScanMsg>,
    scan_tx: Sender<ScanMsg>,
    scanner: Arc<dyn Scanner>,
    /// Writes edited title/artist back into the original file.
    tag_writer: Arc<dyn TagWriter>,
    active: HashMap<FolderId, ScanHandle>,
    events: Receiver<PlaybackEvent>,
    persist: PersistHandle,
    persist_errors: Receiver<RepoError>,
    host_rx: Receiver<HostRequest>,
    ui: UiSnapshot,
    message: Option<String>,
    /// Kept for diagnostics (E2E snapshots carry it from App instead).
    #[allow(dead_code)]
    data_dir: String,
    #[allow(dead_code)]
    player_state: Arc<RwLock<PlayerState>>,
}

/// Everything a caller needs to keep talking to a spawned backend.
pub struct BackendChannels {
    pub host_tx: Sender<HostRequest>,
}

impl LiveBackend {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        library: Library,
        history: History,
        player: PlayerState,
        player_state: Arc<RwLock<PlayerState>>,
        position: Arc<AtomicU64>,
        scanner: Arc<dyn Scanner>,
        tag_writer: Arc<dyn TagWriter>,
        persist: PersistHandle,
        persist_errors: Receiver<RepoError>,
        events: Receiver<PlaybackEvent>,
        data_dir: String,
    ) -> (Self, BackendChannels) {
        let (scan_tx, scan_rx_inner) = crossbeam_channel::bounded(512);
        let (host_tx, host_rx) = crossbeam_channel::unbounded();
        let queue = Queue::from_state(
            player.queue.clone(),
            player.current,
            player.repeat,
            player.shuffle,
        );
        let backend = Self {
            library,
            history,
            queue,
            player,
            position,
            bridge: ScanBridge::new(),
            scan_rx: scan_rx_inner,
            scan_tx,
            scanner,
            tag_writer,
            active: HashMap::new(),
            events,
            persist,
            persist_errors,
            host_rx,
            ui: UiSnapshot::default(),
            message: None,
            data_dir,
            player_state,
        };
        (backend, BackendChannels { host_tx })
    }

    /// Start one scan session for every folder in the library. Called once at
    /// startup, then again for `RescanAll` / when a folder is imported.
    pub fn start_all_scans(&mut self) {
        let folders = self.library.folders.clone();
        for folder in folders {
            self.start_scan(folder);
        }
    }

    fn start_scan(&mut self, folder: music_core::Folder) {
        let id = ScanId(self.bridge.current().map_or(1, |id| id.0 + 1));
        let handle = self.scanner.start(id, &folder, self.scan_tx.clone());
        self.bridge.begin(id);
        self.active.insert(folder.id.clone(), handle);
    }

    fn cancel_scans(&mut self) {
        for (_, handle) in self.active.drain() {
            handle.cancel.store(true, Ordering::SeqCst);
        }
    }

    fn save(&self, request: SaveRequest) {
        self.refresh_persisted();
        self.persist.request(request);
    }

    /// Copy the current library/state into the writer's shared buffer.
    fn refresh_persisted(&self) {
        let mut guard = self.persist.data().write().expect("persist lock");
        guard.library = self.library.to_file();
        guard.state = self.state_file();
    }

    fn state_file(&self) -> StateFile {
        StateFile {
            version: 1,
            queue: self.queue.items().to_vec(),
            current: self.queue.current_index(),
            repeat: self.queue.repeat(),
            shuffle: self.queue.shuffle(),
            history: self.history.ids().to_vec(),
            volume: self.player.volume,
            muted: self.player.muted,
            position_ms: 0,
            sort_key: self.ui.sort_key.clone(),
            sort_dir: self.ui.sort_dir.clone(),
            window: self.ui.window,
            maximized: self.ui.maximized,
        }
    }

    fn handle_host(&mut self, request: HostRequest) {
        match request {
            HostRequest::AddFolder(path) => {
                let outcome = self.library.add_folder(path);
                if outcome != music_core::AddFolder::AlreadyPresent {
                    self.save(SaveRequest::Library);
                }
                // Merging can touch a parent folder, so rescan them all: the
                // user action is rare and correctness beats the saved walk.
                self.start_all_scans();
            }
            HostRequest::RemoveFolder(id) => {
                let removed = self.library.remove_folder(&id);
                self.prune_history();
                self.active.remove(&id);
                if removed.is_empty() {
                    debug!(folder = %id.0, "removed folder had no tracks");
                }
                self.save(SaveRequest::Both);
            }
            HostRequest::RescanAll => {
                self.cancel_scans();
                self.start_all_scans();
            }
            HostRequest::CleanMissing => {
                let removed = self.library.clean_missing();
                self.prune_history();
                if !removed.is_empty() {
                    self.save(SaveRequest::Both);
                }
            }
            HostRequest::ToggleFavorite(id) => {
                self.library.toggle_favorite(&id);
                self.save(SaveRequest::Library);
            }
            HostRequest::UiState {
                sort_key,
                sort_dir,
                window,
                maximized,
                view,
            } => {
                self.ui = UiSnapshot {
                    sort_key,
                    sort_dir,
                    window,
                    maximized,
                    view,
                };
                self.save(SaveRequest::State);
            }
            HostRequest::Shutdown(ack) => {
                self.cancel_scans();
                self.refresh_persisted();
                self.persist.request(SaveRequest::Both);
                let _ = self.persist.flush();
                let _ = ack.send(());
            }
        }
    }

    fn apply_scan(&mut self, msg: ScanMsg) {
        let Some(effect) = self.bridge.on_msg(&mut self.library, msg) else {
            return;
        };
        match effect {
            Effect::Started | Effect::ScanFinished { .. } => {}
            Effect::LibraryChanged => {
                self.save(SaveRequest::Library);
            }
            Effect::FolderFailed { folder, error } => {
                self.message = Some(format!("文件夹无法访问：{}（{error}）", folder.0));
                warn!(folder = %folder.0, %error, "scan folder failed");
            }
        }
    }

    fn sync_player(&mut self, event: &PlaybackEvent) {
        match event {
            PlaybackEvent::VolumeChanged { volume, muted } => {
                self.player.volume = *volume;
                self.player.muted = *muted;
            }
            PlaybackEvent::ModeChanged { repeat, shuffle } => {
                self.player.repeat = *repeat;
                self.player.shuffle = *shuffle;
                // `self.queue` is what `state_file()` persists and what
                // `queue()` hands the UI, so it has to learn the new mode now
                // rather than at the next track change.
                self.queue.set_repeat(*repeat);
                self.queue.set_shuffle(*shuffle);
                self.save(SaveRequest::State);
            }
            PlaybackEvent::QueueChanged { .. } => {
                self.refresh_player_snapshot();
            }
            PlaybackEvent::TrackChanged { id, .. } => {
                // P22: a track enters the recency list as soon as the playback
                // thread has opened it, and moves to the front on every replay.
                self.history.record(id.clone());
                self.refresh_player_snapshot();
                self.save(SaveRequest::State);
            }
            PlaybackEvent::TrackDeleted { id } => {
                // Do not rely on QueueChanged surviving the event channel: the
                // deletion must persist the post-removal queue even if that
                // non-critical event was dropped.
                self.refresh_player_snapshot();
                self.delete_track(id);
            }
            PlaybackEvent::TrackTagsReady { id, title, artist } => {
                self.write_tags(id, title, artist);
            }
            PlaybackEvent::TrackFailed { id, problem } => {
                let name = self
                    .library
                    .track(id)
                    .map(|track| {
                        std::path::Path::new(&track.path)
                            .file_name()
                            .map(|name| name.to_string_lossy().into_owned())
                            .unwrap_or_else(|| track.title.clone())
                    })
                    .unwrap_or_else(|| id.0.clone());
                if *problem == TrackProblem::DecodeFailed {
                    self.library.set_problem(id, TrackProblem::DecodeFailed);
                }
                self.message = Some(format!("无法播放：{name}"));
                self.save(SaveRequest::Library);
            }
            PlaybackEvent::Audio(AudioEvent::DeviceInvalidated) => {
                self.message = Some("音频设备已断开".to_owned());
            }
            PlaybackEvent::Audio(AudioEvent::Underrun) => {
                debug!("audio underrun");
            }
            PlaybackEvent::Audio(AudioEvent::DeviceChanged { sample_rate }) => {
                debug!(sample_rate, "default audio device changed");
            }
            PlaybackEvent::Audio(AudioEvent::Closed) => {
                self.message = Some("音频设备已关闭".to_owned());
            }
            PlaybackEvent::State(_) | PlaybackEvent::Position { .. } => {}
        }
    }

    fn refresh_player_snapshot(&mut self) {
        if let Ok(snapshot) = self.player_state.read() {
            self.player = snapshot.clone();
            self.queue = Queue::from_state(
                self.player.queue.clone(),
                self.player.current,
                self.player.repeat,
                self.player.shuffle,
            );
        }
    }

    /// Reconcile the queue mirror with the published player snapshot when the
    /// lossy event channel has left it behind (see [`Self::drain_events`]).
    ///
    /// Only cheap comparisons run every frame; the clone-and-rebuild path is
    /// taken solely on divergence. `history` follows the same rule as
    /// `TrackChanged`, so a dropped event cannot cost a recency entry either.
    fn resync_player_snapshot(&mut self) {
        let Ok(snapshot) = self.player_state.read() else {
            return;
        };
        let published = snapshot
            .current
            .and_then(|index| snapshot.queue.get(index))
            .cloned();
        // Compared against the mirrored *snapshot*, not the deduped `Queue`:
        // the two are rebuilt from one another, so a duplicate id can never
        // make this disagree forever and force a clone on every frame.
        let mirrored = self
            .player
            .current
            .and_then(|index| self.player.queue.get(index))
            .cloned();
        let diverged = published != mirrored || snapshot.queue.len() != self.player.queue.len();
        if !diverged {
            return;
        }
        drop(snapshot);
        self.refresh_player_snapshot();
        if published.is_some() && published.as_ref() != mirrored.as_ref() {
            if let Some(id) = published {
                self.history.record(id);
            }
            // `TrackChanged` normally persists the new `current`; keep the
            // restore point (P13) correct when that event was the one dropped.
            self.save(SaveRequest::State);
        }
    }

    /// The playback thread has closed the decoder; write the new title/artist
    /// into the file, then update the library row and persist it. A failed
    /// write leaves the row exactly as it was so the list never claims a value
    /// the file does not contain.
    fn write_tags(&mut self, id: &TrackId, title: &str, artist: &str) {
        let Some(track) = self.library.track(id) else {
            return;
        };
        let path = std::path::PathBuf::from(&track.path);
        let fallback_name = track.title.clone();
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or(fallback_name);
        let tags = TrackTags {
            title: title.to_owned(),
            artist: artist.to_owned(),
        };
        match self.tag_writer.write(&path, &tags) {
            Ok(()) => {
                if let Some(track) = self.library.track_mut(id) {
                    track.title = tags.title;
                    track.artist = tags.artist;
                    // A fresh, valid tag repairs an unreadable one.
                    if track.problem == Some(TrackProblem::MetaUnreadable) {
                        track.problem = None;
                    }
                    // Rewriting a tag can move bytes around, so the size shown
                    // in the table must come from the file as it is now.
                    track.size_bytes = std::fs::metadata(&path).ok().map(|metadata| metadata.len());
                }
                self.save(SaveRequest::Library);
                self.message = Some(format!("已保存：{name}"));
            }
            Err(error) => {
                self.message = Some(format!("保存失败：{name}（{error}）"));
            }
        }
    }

    /// The playback thread has closed the decoder; now the file can be
    /// unlinked and the library row dropped. A locked/read-only file leaves
    /// the row visible so the user can retry after fixing permissions.
    fn delete_track(&mut self, id: &TrackId) {
        let Some(track) = self.library.track(id) else {
            return;
        };
        let path = std::path::PathBuf::from(&track.path);
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| track.title.clone());
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                self.message = Some(format!("删除失败：{name}（{error}）"));
                return;
            }
        }
        self.library.remove_track(id);
        self.prune_history();
        self.save(SaveRequest::Both);
        self.message = Some(format!("已删除：{name}"));
    }

    /// Drop history entries whose track left the library, so a removed folder or
    /// a deleted file cannot leave a row that the history view would have to
    /// filter out anyway (decisions.md P22).
    fn prune_history(&mut self) {
        let library = &self.library;
        self.history.retain(|id| library.track(id).is_some());
    }

    fn poll_persist_errors(&mut self) {
        while let Ok(error) = self.persist_errors.try_recv() {
            warn!(%error, "persist failed");
            self.message = Some(format!("保存失败：{error}"));
        }
    }
}

impl AppBackend for LiveBackend {
    fn library(&self) -> &Library {
        &self.library
    }

    fn queue(&self) -> &Queue {
        &self.queue
    }

    fn history(&self) -> &[TrackId] {
        self.history.ids()
    }

    fn player(&self) -> &PlayerState {
        &self.player
    }

    fn position(&self) -> Duration {
        Duration::from_millis(self.position.load(Ordering::Relaxed))
    }

    fn scan_progress(&self) -> ScanProgress {
        self.bridge.progress()
    }

    fn message(&self) -> Option<String> {
        self.message.clone()
    }

    fn last_scan_ms(&self) -> Option<u64> {
        self.bridge.last_scan_ms()
    }

    fn drain_events(&mut self) -> Vec<PlaybackEvent> {
        let mut out = Vec::new();
        while let Ok(event) = self.events.try_recv() {
            self.sync_player(&event);
            out.push(event);
        }
        // `TrackChanged`/`QueueChanged` are not critical, so a full event
        // channel drops them. A stale `current` makes 「定位当前歌曲」 jump to the
        // *previous* track, so the mirror is reconciled against the published
        // snapshot after every drain instead of trusting the channel.
        self.resync_player_snapshot();
        self.poll_persist_errors();
        self.poll_host();
        out
    }

    fn drain_scan(&mut self) -> Vec<ScanMsg> {
        // One batch is 200 rows; cap the work per frame (architecture §7).
        // The messages are applied here; the UI only needs the resulting
        // library/progress, which it reads through the other accessors.
        for _ in 0..4 {
            let Ok(msg) = self.scan_rx.try_recv() else {
                break;
            };
            self.apply_scan(msg);
        }
        Vec::new()
    }
}

impl LiveBackend {
    fn poll_host(&mut self) {
        while let Ok(request) = self.host_rx.try_recv() {
            self.handle_host(request);
        }
    }
}

/// Build the `LibraryFile` the backend persists.
pub fn library_file(library: &Library) -> LibraryFile {
    library.to_file()
}

/// Convert a stored `StateFile` into the runtime [`PlayerState`] (position is
/// forced to zero per decisions P16).
pub fn player_from_state(state: &StateFile) -> PlayerState {
    PlayerState {
        queue: state.queue.clone(),
        current: state.current,
        repeat: state.repeat,
        shuffle: state.shuffle,
        volume: state.volume,
        muted: state.muted,
        position_ms: 0,
    }
}

/// Convenience for the wiring: `RepeatMode` round-trip guard.
pub fn repeat_of(state: &StateFile) -> RepeatMode {
    state.repeat
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;

    use super::*;
    use crate::persist_thread::{self, Persisted};
    use music_core::JsonRepo;

    #[derive(Default)]
    struct FakeTagWriter {
        calls: std::sync::Mutex<Vec<(std::path::PathBuf, TrackTags)>>,
        fail: bool,
    }

    impl TagWriter for FakeTagWriter {
        fn write(
            &self,
            path: &std::path::Path,
            tags: &TrackTags,
        ) -> Result<(), music_core::TagWriteError> {
            self.calls
                .lock()
                .expect("writer lock")
                .push((path.to_path_buf(), tags.clone()));
            if self.fail {
                Err(music_core::TagWriteError::Corrupt("测试失败".to_owned()))
            } else {
                Ok(())
            }
        }
    }

    struct IdleScanner;

    impl Scanner for IdleScanner {
        fn start(
            &self,
            _id: ScanId,
            _folder: &music_core::Folder,
            _tx: Sender<ScanMsg>,
        ) -> ScanHandle {
            ScanHandle {
                cancel: Arc::new(AtomicBool::new(false)),
            }
        }
    }

    fn state_file(volume: u8, muted: bool) -> StateFile {
        StateFile {
            version: 1,
            queue: Vec::new(),
            current: None,
            repeat: RepeatMode::Off,
            shuffle: false,
            history: Vec::new(),
            volume,
            muted,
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

    fn backend_with_host(
        library: Library,
        history: History,
        player: PlayerState,
        dir: &std::path::Path,
    ) -> (LiveBackend, Sender<PlaybackEvent>, Sender<HostRequest>) {
        backend_with_writer(
            library,
            history,
            player,
            dir,
            Arc::new(FakeTagWriter::default()),
        )
    }

    fn backend_with_writer(
        library: Library,
        history: History,
        player: PlayerState,
        dir: &std::path::Path,
        tag_writer: Arc<dyn TagWriter>,
    ) -> (LiveBackend, Sender<PlaybackEvent>, Sender<HostRequest>) {
        let (backend, events, host, _lock) =
            backend_with_player_lock(library, history, player, dir, tag_writer);
        (backend, events, host)
    }

    /// Same as [`backend_with_writer`], but also hands back the published
    /// snapshot the playback thread writes to.
    fn backend_with_player_lock(
        library: Library,
        history: History,
        player: PlayerState,
        dir: &std::path::Path,
        tag_writer: Arc<dyn TagWriter>,
    ) -> (
        LiveBackend,
        Sender<PlaybackEvent>,
        Sender<HostRequest>,
        Arc<RwLock<PlayerState>>,
    ) {
        let (persist, persist_errors) = persist_thread::spawn(
            JsonRepo::new(dir, music_platform::Win32Writer::default()),
            Persisted::new(
                LibraryFile {
                    version: 1,
                    folders: Vec::new(),
                    tracks: Vec::new(),
                    favorites: Vec::new(),
                },
                state_file(70, false),
            ),
        );
        let (events, event_rx) = crossbeam_channel::bounded(8);
        let player_state = Arc::new(RwLock::new(player.clone()));
        let (backend, channels) = LiveBackend::new(
            library,
            history,
            player,
            Arc::clone(&player_state),
            Arc::new(AtomicU64::new(0)),
            Arc::new(IdleScanner),
            tag_writer,
            persist,
            persist_errors,
            event_rx,
            "C:/tmp".to_owned(),
        );
        (backend, events, channels.host_tx, player_state)
    }

    fn backend_for(
        library: Library,
        player: PlayerState,
        dir: &std::path::Path,
    ) -> (LiveBackend, Sender<PlaybackEvent>) {
        let (backend, events, _host) = backend_with_host(library, History::new(), player, dir);
        (backend, events)
    }

    fn idle_player() -> PlayerState {
        PlayerState {
            queue: Vec::new(),
            current: None,
            repeat: RepeatMode::Off,
            shuffle: false,
            volume: 70,
            muted: false,
            position_ms: 0,
        }
    }

    fn track_at(id: &TrackId, path: &std::path::Path) -> music_core::Track {
        music_core::Track {
            id: id.clone(),
            path: path.to_string_lossy().into_owned(),
            title: "待删除".to_owned(),
            artist: "测试".to_owned(),
            album: String::new(),
            duration_ms: Some(180_000),
            size_bytes: None,
            problem: None,
            added_seq: 1,
        }
    }

    /// `TrackChanged` is not a critical event, so a full channel drops it. The
    /// queue mirror must still follow the published snapshot: otherwise
    /// 「定位当前歌曲」 targets the previous track and the list jumps to the
    /// wrong row.
    #[test]
    fn a_dropped_track_change_does_not_leave_the_queue_mirror_on_the_previous_track() {
        let dir = tempfile::tempdir().expect("tempdir");
        let ids: Vec<TrackId> = ["a", "b"].map(|name| TrackId(name.to_owned())).to_vec();
        let mut library = Library::new();
        for id in &ids {
            let path = dir.path().join(format!("{}.mp3", id.0));
            library.tracks.insert(id.clone(), track_at(id, &path));
        }
        let mut player = idle_player();
        player.queue = ids.clone();
        player.current = Some(0);
        let (mut backend, events, _host, published) = backend_with_player_lock(
            library,
            History::new(),
            player,
            dir.path(),
            Arc::new(FakeTagWriter::default()),
        );

        // The playback thread already opened track 1 and published that, but
        // only a position tick reached the UI.
        published.write().expect("lock").current = Some(1);
        events
            .send(PlaybackEvent::Position {
                position_ms: 200,
                duration_ms: Some(180_000),
            })
            .expect("send position");

        backend.drain_events();

        assert_eq!(
            backend.queue().current_id(),
            Some(&ids[1]),
            "the mirror must follow the published snapshot even without TrackChanged"
        );
        assert_eq!(
            backend.history().first(),
            Some(&ids[1]),
            "a lost TrackChanged must not cost the recency entry either"
        );
    }

    #[test]
    fn track_deleted_event_unlinks_the_file_and_drops_library_and_favorite() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("gone.mp3");
        std::fs::write(&file, b"not really audio").expect("fixture");
        let id = TrackId("gone".to_owned());
        let mut library = Library::new();
        library.tracks.insert(id.clone(), track_at(&id, &file));
        library.toggle_favorite(&id);
        let player = PlayerState {
            queue: vec![id.clone()],
            current: Some(0),
            repeat: RepeatMode::Off,
            shuffle: false,
            volume: 70,
            muted: false,
            position_ms: 0,
        };
        let (mut backend, events) = backend_for(library, player, dir.path());

        events
            .send(PlaybackEvent::TrackDeleted { id: id.clone() })
            .expect("send delete ack");
        backend.drain_events();

        assert!(!file.exists(), "the file must be unlinked");
        assert!(backend.library().track(&id).is_none());
        assert!(!backend.library().favorites.contains(&id));
        assert!(
            backend
                .message()
                .is_some_and(|message| message.starts_with("已删除：")),
            "message was {:?}",
            backend.message()
        );
        assert!(backend.persist.shutdown(Duration::from_secs(1)));
    }

    #[test]
    fn a_failed_unlink_keeps_the_library_row_and_reports_the_error() {
        let dir = tempfile::tempdir().expect("tempdir");
        let blocked = dir.path().join("blocked");
        std::fs::create_dir(&blocked).expect("directory");
        let id = TrackId("blocked".to_owned());
        let mut library = Library::new();
        library.tracks.insert(id.clone(), track_at(&id, &blocked));
        let player = PlayerState {
            queue: Vec::new(),
            current: None,
            repeat: RepeatMode::Off,
            shuffle: false,
            volume: 70,
            muted: false,
            position_ms: 0,
        };
        let (mut backend, events) = backend_for(library, player, dir.path());

        events
            .send(PlaybackEvent::TrackDeleted { id: id.clone() })
            .expect("send delete ack");
        backend.drain_events();

        assert!(
            blocked.is_dir(),
            "a directory must not be removed as a file"
        );
        assert!(backend.library().track(&id).is_some());
        assert!(
            backend
                .message()
                .is_some_and(|message| message.starts_with("删除失败：")),
            "message was {:?}",
            backend.message()
        );
        assert!(backend.persist.shutdown(Duration::from_secs(1)));
    }

    #[test]
    fn volume_events_refresh_the_cached_player_snapshot() {
        let dir = tempfile::tempdir().expect("tempdir");
        let persisted = Persisted::new(
            LibraryFile {
                version: 1,
                folders: Vec::new(),
                tracks: Vec::new(),
                favorites: Vec::new(),
            },
            state_file(70, false),
        );
        let (persist, persist_errors) = persist_thread::spawn(
            JsonRepo::new(dir.path(), music_platform::Win32Writer::default()),
            persisted,
        );
        let player = PlayerState {
            queue: Vec::new(),
            current: None,
            repeat: RepeatMode::Off,
            shuffle: false,
            volume: 70,
            muted: false,
            position_ms: 0,
        };
        let (events, event_rx) = crossbeam_channel::bounded(8);
        let (mut backend, _) = LiveBackend::new(
            Library::new(),
            History::new(),
            player.clone(),
            Arc::new(RwLock::new(player)),
            Arc::new(AtomicU64::new(0)),
            Arc::new(IdleScanner),
            Arc::new(FakeTagWriter::default()),
            persist,
            persist_errors,
            event_rx,
            "C:/tmp".to_owned(),
        );

        events
            .send(PlaybackEvent::VolumeChanged {
                volume: 84,
                muted: true,
            })
            .expect("send volume event");
        backend.drain_events();

        assert_eq!(backend.player().volume, 84);
        assert!(backend.player().muted);
        assert!(backend.persist.shutdown(Duration::from_secs(1)));
    }

    #[test]
    fn tag_ack_writes_the_file_then_updates_library_and_persists() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("song.mp3");
        std::fs::write(&file, b"not really audio").expect("fixture");
        let id = TrackId("song".to_owned());
        let mut library = Library::new();
        let mut track = track_at(&id, &file);
        track.title = "旧标题".to_owned();
        track.artist = "旧艺术家".to_owned();
        track.problem = Some(TrackProblem::MetaUnreadable);
        library.tracks.insert(id.clone(), track);

        let writer = Arc::new(FakeTagWriter::default());
        let (mut backend, _events, _host) = backend_with_writer(
            library,
            History::new(),
            idle_player(),
            dir.path(),
            writer.clone(),
        );

        backend.sync_player(&PlaybackEvent::TrackTagsReady {
            id: id.clone(),
            title: "新标题".to_owned(),
            artist: "新艺术家".to_owned(),
        });

        let track = backend.library().track(&id).expect("row");
        assert_eq!(track.title, "新标题");
        assert_eq!(track.artist, "新艺术家");
        assert_eq!(
            track.problem, None,
            "a fresh, valid tag repairs MetaUnreadable"
        );
        assert_eq!(
            track.size_bytes,
            std::fs::metadata(&file).ok().map(|metadata| metadata.len()),
            "a successful tag write refreshes the displayed size"
        );
        assert_eq!(backend.message().as_deref(), Some("已保存：song.mp3"));

        let calls = writer.calls.lock().expect("writer lock");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, file);
        assert_eq!(calls[0].1.title, "新标题");
        assert_eq!(calls[0].1.artist, "新艺术家");
        drop(calls);

        let data = backend.persist.data().read().expect("persist lock");
        let saved = data
            .library
            .tracks
            .iter()
            .find(|track| track.id == id)
            .expect("persisted row");
        assert_eq!(saved.title, "新标题");
        assert_eq!(saved.artist, "新艺术家");
        drop(data);
        assert!(backend.persist.shutdown(Duration::from_secs(1)));
    }

    #[test]
    fn real_writer_updates_the_mp3_on_disk_and_in_the_library() {
        use music_core::ports::MetadataReader;

        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("song.mp3");
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/lib/01-qingtian.mp3");
        std::fs::copy(fixture, &file).expect("copy fixture");
        let id = TrackId("song".to_owned());
        let mut library = Library::new();
        let mut track = track_at(&id, &file);
        track.title = "晴天".to_owned();
        track.artist = "周杰伦".to_owned();
        library.tracks.insert(id.clone(), track);

        let (mut backend, _events, _host) = backend_with_writer(
            library,
            History::new(),
            idle_player(),
            dir.path(),
            Arc::new(music_codec::AudioTagWriter::new()),
        );

        backend.sync_player(&PlaybackEvent::TrackTagsReady {
            id: id.clone(),
            title: "磁盘新标题".to_owned(),
            artist: "磁盘新艺术家".to_owned(),
        });

        let meta = music_codec::Id3Reader.read(&file).expect("read back file");
        assert_eq!(meta.title.as_deref(), Some("磁盘新标题"));
        assert_eq!(meta.artist.as_deref(), Some("磁盘新艺术家"));
        let track = backend.library().track(&id).expect("row");
        assert_eq!(track.title, "磁盘新标题");
        assert_eq!(track.artist, "磁盘新艺术家");
        assert!(backend.persist.shutdown(Duration::from_secs(1)));
    }

    #[test]
    fn failed_tag_write_keeps_the_row_and_reports_the_error() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("locked.mp3");
        std::fs::write(&file, b"not really audio").expect("fixture");
        let id = TrackId("locked".to_owned());
        let mut library = Library::new();
        let mut track = track_at(&id, &file);
        track.title = "旧标题".to_owned();
        track.artist = "旧艺术家".to_owned();
        track.problem = Some(TrackProblem::MetaUnreadable);
        library.tracks.insert(id.clone(), track);

        let writer = Arc::new(FakeTagWriter {
            fail: true,
            ..FakeTagWriter::default()
        });
        let (mut backend, _events, _host) = backend_with_writer(
            library,
            History::new(),
            idle_player(),
            dir.path(),
            writer.clone(),
        );

        backend.sync_player(&PlaybackEvent::TrackTagsReady {
            id: id.clone(),
            title: "新标题".to_owned(),
            artist: "新艺术家".to_owned(),
        });

        let track = backend.library().track(&id).expect("row");
        assert_eq!(
            track.title, "旧标题",
            "a failed write must not move the row"
        );
        assert_eq!(track.artist, "旧艺术家");
        assert_eq!(track.problem, Some(TrackProblem::MetaUnreadable));
        let message = backend.message().expect("message");
        assert!(message.starts_with("保存失败：locked.mp3（"), "{message}");
        assert_eq!(writer.calls.lock().expect("writer lock").len(), 1);
        assert!(backend.persist.shutdown(Duration::from_secs(1)));
    }

    #[test]
    fn mode_events_reach_the_ui_cache_and_the_saved_state() {
        let dir = tempfile::tempdir().expect("tempdir");
        let persisted = Persisted::new(
            LibraryFile {
                version: 1,
                folders: Vec::new(),
                tracks: Vec::new(),
                favorites: Vec::new(),
            },
            state_file(70, false),
        );
        let (persist, persist_errors) = persist_thread::spawn(
            JsonRepo::new(dir.path(), music_platform::Win32Writer::default()),
            persisted,
        );
        let player = PlayerState {
            queue: Vec::new(),
            current: None,
            repeat: RepeatMode::Off,
            shuffle: false,
            volume: 70,
            muted: false,
            position_ms: 0,
        };
        let (events, event_rx) = crossbeam_channel::bounded(8);
        let (mut backend, _) = LiveBackend::new(
            Library::new(),
            History::new(),
            player.clone(),
            Arc::new(RwLock::new(player)),
            Arc::new(AtomicU64::new(0)),
            Arc::new(IdleScanner),
            Arc::new(FakeTagWriter::default()),
            persist,
            persist_errors,
            event_rx,
            "C:/tmp".to_owned(),
        );

        events
            .send(PlaybackEvent::ModeChanged {
                repeat: RepeatMode::One,
                shuffle: true,
            })
            .expect("send mode event");
        backend.drain_events();

        // What the transport icons read.
        assert_eq!(backend.player().repeat, RepeatMode::One);
        assert!(backend.player().shuffle);
        // What `state.json` and `queue()` read: before the event the app-side
        // queue kept the old mode, so toggling without a track change was lost.
        assert_eq!(backend.queue().repeat(), RepeatMode::One);
        assert!(backend.queue().shuffle());
        assert_eq!(backend.state_file().repeat, RepeatMode::One);
        assert!(backend.state_file().shuffle);

        assert!(backend.persist.shutdown(Duration::from_secs(1)));
    }

    #[test]
    fn player_from_state_zeroes_the_position() {
        let state = StateFile {
            version: 1,
            queue: vec![TrackId("a".into())],
            current: Some(0),
            repeat: RepeatMode::All,
            shuffle: true,
            history: Vec::new(),
            volume: 42,
            muted: true,
            position_ms: 123_456,
            sort_key: "title".into(),
            sort_dir: "asc".into(),
            window: WindowState {
                x: 1,
                y: 2,
                w: 900,
                h: 600,
                dpi: 96,
            },
            maximized: false,
        };
        let player = player_from_state(&state);
        assert_eq!(player.position_ms, 0);
        assert_eq!(player.volume, 42);
        assert!(player.muted);
        assert_eq!(repeat_of(&state), RepeatMode::All);
    }

    #[test]
    fn ui_snapshot_defaults_match_the_window_spec() {
        let ui = UiSnapshot::default();
        assert_eq!(ui.window.w, 900);
        assert_eq!(ui.window.h, 600);
        assert_eq!(ui.view, ViewKind::All);
    }

    #[test]
    fn library_file_round_trips() {
        let library = Library::new();
        let file = library_file(&library);
        assert_eq!(file.version, 1);
        assert!(file.tracks.is_empty());
    }

    #[test]
    fn playing_a_track_records_it_newest_first_and_persists_it() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut library = Library::new();
        for name in ["a", "b"] {
            let id = TrackId(name.to_owned());
            library.tracks.insert(
                id.clone(),
                track_at(&id, &dir.path().join(format!("{name}.mp3"))),
            );
        }
        let (mut backend, events) = backend_for(library, idle_player(), dir.path());

        let a = TrackId("a".to_owned());
        let b = TrackId("b".to_owned());
        events
            .send(PlaybackEvent::TrackChanged {
                id: a.clone(),
                index: 0,
            })
            .expect("send a");
        events
            .send(PlaybackEvent::TrackChanged {
                id: b.clone(),
                index: 1,
            })
            .expect("send b");
        backend.drain_events();

        assert_eq!(backend.history(), &[b.clone(), a.clone()]);
        assert_eq!(backend.state_file().history, vec![b.clone(), a.clone()]);

        // Replaying the older track moves it back to the front, no duplicate.
        events
            .send(PlaybackEvent::TrackChanged {
                id: a.clone(),
                index: 0,
            })
            .expect("replay a");
        backend.drain_events();
        assert_eq!(backend.history(), &[a.clone(), b.clone()]);
        assert_eq!(backend.state_file().history, vec![a, b]);
    }

    #[test]
    fn deleting_a_track_drops_its_history_entry() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("gone.mp3");
        std::fs::write(&file, b"not really audio").expect("fixture");
        let id = TrackId("gone".to_owned());
        let mut library = Library::new();
        library.tracks.insert(id.clone(), track_at(&id, &file));
        let (mut backend, events, _host) = backend_with_host(
            library,
            History::from_ids(vec![id.clone()]),
            idle_player(),
            dir.path(),
        );

        events
            .send(PlaybackEvent::TrackDeleted { id: id.clone() })
            .expect("send delete ack");
        backend.drain_events();

        assert!(backend.history().is_empty(), "history kept a deleted track");
        assert_eq!(backend.state_file().history, Vec::new());
    }

    #[test]
    fn removing_a_folder_drops_its_history_entries() {
        let dir = tempfile::tempdir().expect("tempdir");
        let folder = FolderId(r"c:\music".to_owned());
        let id = TrackId(r"c:\music\a.mp3".to_owned());
        let mut library = Library::new();
        library.folders.push(music_core::Folder {
            id: folder.clone(),
            path: r"C:\Music".to_owned(),
            unavailable: false,
        });
        library
            .tracks
            .insert(id.clone(), track_at(&id, &dir.path().join("a.mp3")));
        let (mut backend, _events, host) = backend_with_host(
            library,
            History::from_ids(vec![id]),
            idle_player(),
            dir.path(),
        );

        host.send(HostRequest::RemoveFolder(folder))
            .expect("send remove folder");
        backend.drain_events();

        assert!(
            backend.history().is_empty(),
            "history kept a removed folder"
        );
        assert!(backend.library().folders.is_empty());
    }

    #[test]
    fn cleaning_missing_tracks_drops_their_history_entries() {
        let dir = tempfile::tempdir().expect("tempdir");
        let id = TrackId(r"c:\music\missing.mp3".to_owned());
        let mut library = Library::new();
        library
            .tracks
            .insert(id.clone(), track_at(&id, &dir.path().join("missing.mp3")));
        library.set_problem(&id, TrackProblem::Missing);
        let (mut backend, _events, host) = backend_with_host(
            library,
            History::from_ids(vec![id]),
            idle_player(),
            dir.path(),
        );

        host.send(HostRequest::CleanMissing).expect("send clean");
        backend.drain_events();

        assert!(backend.history().is_empty(), "history kept a cleaned track");
    }
}
