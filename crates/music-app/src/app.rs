//! The pure-UI shell (`docs/architecture.md` §2.3).
//!
//! [`App`] owns the UI state, a read-only [`AppBackend`] and the outgoing
//! command queue. It never touches the filesystem, threads, the network or
//! eframe: kittest constructs it directly and calls [`App::ui`] per frame.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use music_core::{
    compare_tracks, sort_key, Command, Library, PlaybackEvent, PlaybackState, PlayerState, Queue,
    RepeatMode, ScanMsg, ScanProgress, Track, TrackId, TrackProblem, ViewKind,
};
#[cfg(any(test, feature = "test-support"))]
use music_core::{Folder, FolderId};

use crate::ui::dialogs::{Dialog, TrackEdit};
use crate::ui::table::{self, Empty, Row, TableAction, TableOutput};
use crate::ui::toast::Toast;
use crate::ui::{dialogs, sidebar, theme, toast, topbar, transport};

/// Column the table is sorted by (`state.json` stores the lowercase string).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SortKey {
    #[default]
    Title,
    Artist,
    Size,
    Duration,
}

impl SortKey {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Title => "title",
            Self::Artist => "artist",
            Self::Size => "size",
            Self::Duration => "duration",
        }
    }

    /// Unknown keys fall back to the default column, like `compare_tracks`.
    pub fn parse(text: &str) -> Self {
        match text {
            "artist" => Self::Artist,
            "size" => Self::Size,
            "duration" => Self::Duration,
            _ => Self::Title,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SortDir {
    #[default]
    Asc,
    Desc,
}

impl SortDir {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Asc => "asc",
            Self::Desc => "desc",
        }
    }

    pub fn parse(text: &str) -> Self {
        if text.eq_ignore_ascii_case("desc") {
            Self::Desc
        } else {
            Self::Asc
        }
    }

    pub fn flipped(self) -> Self {
        match self {
            Self::Asc => Self::Desc,
            Self::Desc => Self::Asc,
        }
    }
}

/// Everything the shell remembers between frames. No OS or channel types.
#[derive(Clone, Debug)]
pub struct UiState {
    pub view: ViewKind,
    /// Raw text in the search box.
    pub search: String,
    /// Search text the table is actually filtered by (120 ms debounce, ui.md §5.2).
    pub search_applied: String,
    pub search_changed_at: Option<f64>,
    pub selected: Option<TrackId>,
    pub sort_key: SortKey,
    pub sort_dir: SortDir,
    /// Editing/popover flags.
    pub editing_search: bool,
    pub folders_open: bool,
    pub dialog: Option<Dialog>,
    /// Open right-click tag editor, if any.
    pub editor: Option<TrackEdit>,
    /// Track whose audio is currently being identified by the host worker.
    pub identifying: Option<TrackId>,
    pub toast: Option<Toast>,
    /// Drag preview for the progress bar; `None` when not dragging.
    pub seek_preview_ms: Option<u64>,
    /// Playback state last reported by [`PlaybackEvent::State`].
    pub playback: PlaybackState,
    /// Last backend message, so an identical message is not re-toasted.
    pub last_message: Option<String>,
    /// One-shot request to switch to the queue and reveal the current row.
    pub locate_current: bool,
    /// One-shot request to scroll the current row into view and highlight it
    /// after the playing track changed, without changing the view or search.
    pub follow_current: bool,
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            view: ViewKind::All,
            search: String::new(),
            search_applied: String::new(),
            search_changed_at: None,
            selected: None,
            sort_key: SortKey::Title,
            sort_dir: SortDir::Asc,
            editing_search: false,
            folders_open: false,
            dialog: None,
            editor: None,
            identifying: None,
            toast: None,
            seek_preview_ms: None,
            playback: PlaybackState::Idle,
            last_message: None,
            locate_current: false,
            follow_current: false,
        }
    }
}

impl UiState {
    pub const SEARCH_DEBOUNCE: f64 = 0.120;

    pub fn with_sort(mut self, key: SortKey, dir: SortDir) -> Self {
        self.sort_key = key;
        self.sort_dir = dir;
        self
    }

    /// Apply the debounced search text once it has been stable for 120 ms.
    pub fn tick_search(&mut self, now: f64) {
        if self.search == self.search_applied {
            self.search_changed_at = None;
            return;
        }
        match self.search_changed_at {
            Some(changed_at) if now - changed_at >= Self::SEARCH_DEBOUNCE => {
                self.search_applied.clone_from(&self.search);
                self.search_changed_at = None;
            }
            Some(_) => {}
            None => self.search_changed_at = Some(now),
        }
    }
}

/// Actions that are not [`Command`]s: opening the OS folder picker, revealing
/// a file in Explorer and toggling a favourite. `Command` is frozen (§5) and
/// has no variant for them, so T08 drains these from [`App::take_requests`]
/// instead.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UiRequest {
    AddFolder,
    ToggleFavorite(TrackId),
    /// Upload this track to the song-identification service.
    IdentifySong {
        id: TrackId,
        path: String,
    },
    /// Open the file's folder in Explorer and select the file there.
    RevealTrack {
        path: String,
    },
}

/// Read-only view of the model plus the two event drains (§2.3, verbatim).
pub trait AppBackend: Send {
    fn library(&self) -> &Library;
    fn queue(&self) -> &Queue;
    /// Recently played ids, newest first (decisions.md P22).
    fn history(&self) -> &[TrackId];
    fn player(&self) -> &PlayerState;
    fn position(&self) -> Duration;
    fn scan_progress(&self) -> ScanProgress;
    fn message(&self) -> Option<String>;
    /// Wall time of the most recent completed scan (E2E snapshot only).
    fn last_scan_ms(&self) -> Option<u64> {
        None
    }
    /// Events pushed by the playback thread; the UI drains them every frame.
    fn drain_events(&mut self) -> Vec<PlaybackEvent>;
    fn drain_scan(&mut self) -> Vec<ScanMsg>;
}

pub struct App {
    backend: Box<dyn AppBackend>,
    state: UiState,
    commands: Vec<Command>,
    requests: Vec<UiRequest>,
    /// Optimistic favourite flips until the backend reflects them.
    favorites: BTreeMap<TrackId, bool>,
}

impl App {
    pub fn new(backend: Box<dyn AppBackend>, initial: UiState) -> Self {
        Self {
            backend,
            state: initial,
            commands: Vec::new(),
            requests: Vec::new(),
            favorites: BTreeMap::new(),
        }
    }

    pub fn state(&self) -> &UiState {
        &self.state
    }

    pub fn state_mut(&mut self) -> &mut UiState {
        &mut self.state
    }

    pub fn backend(&self) -> &dyn AppBackend {
        &*self.backend
    }

    /// The only command exit (`architecture.md` §2.3): T08 forwards these.
    pub fn take_commands(&mut self) -> Vec<Command> {
        std::mem::take(&mut self.commands)
    }

    pub fn take_requests(&mut self) -> Vec<UiRequest> {
        std::mem::take(&mut self.requests)
    }

    pub fn push_command(&mut self, command: Command) {
        self.commands.push(command);
    }

    pub fn push_request(&mut self, request: UiRequest) {
        self.requests.push(request);
    }

    /// Consume the host worker's answer. A successful identification becomes a
    /// normal queued tag update so the playback/backend handshake stays unchanged.
    pub fn finish_identification(
        &mut self,
        id: TrackId,
        result: Result<(String, String), String>,
        now: f64,
    ) {
        if self.state.identifying.as_ref() != Some(&id) {
            return;
        }
        self.state.identifying = None;
        match result {
            Ok((title, artist)) => {
                self.show_toast(format!("识别成功：{title} - {artist}，正在保存"), now);
                self.push_command(Command::UpdateTrackTags { id, title, artist });
            }
            Err(error) => {
                self.show_toast(format!("识别失败：{error}"), now);
            }
        }
    }

    /// Report that the shell could not reveal a file (host-side call).
    pub fn reveal_failed(&mut self, path: &str, now: f64) {
        let name = name_of(path).unwrap_or_else(|| path.to_owned());
        self.show_toast(format!("无法打开文件夹：{name}"), now);
    }

    /// Frame entry point. Pure UI: no eframe, no OS handles.
    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let now = ctx.input(|input| input.time);
        self.pump_backend(now);
        self.prune_favorites();
        self.state.tick_search(now);
        self.handle_global_keys(&ctx, ui);

        let App {
            backend,
            state,
            commands,
            requests,
            favorites,
        } = self;
        let library = backend.library();
        let queue = backend.queue();
        let history = backend.history();
        let player = backend.player();
        let scan = backend.scan_progress();
        let position = backend.position();

        // The locate button lives in the transport, which is drawn before the
        // table but after `rows` was computed. Consume the request here (next
        // frame) so the table sees queue rows and can scroll in the same pass.
        let reveal_current = std::mem::take(&mut state.locate_current);
        // Track changes ask for the same one-shot reveal, but without the
        // locate button's view switch or search reset. The current row is
        // highlighted below once it is known to be in the visible rows.
        let follow_current = std::mem::take(&mut state.follow_current);
        if reveal_current {
            state.view = ViewKind::Queue;
            state.search.clear();
            state.search_applied.clear();
            state.search_changed_at = None;
        }
        let rows = collect_rows(library, history, queue, state, favorites);
        // Resolve the reveal target by id, never by the playback index: the
        // queue view drops rows whose track left the library (removed folder,
        // deleted file, cleaned-up missing entry) while the queue itself keeps
        // them, so index and row position are not interchangeable.
        let target = queue
            .current_id()
            .and_then(|id| rows.iter().position(|row| row.id == id));
        let scroll_to = if reveal_current {
            // A locate must always land somewhere deterministic. With no target
            // row, falling through would leave the table at the *previous*
            // view's scroll offset, which reads as "jumped to some other song";
            // show the queue from the top instead.
            Some(target.unwrap_or(0))
        } else if follow_current {
            target
        } else {
            None
        };
        if reveal_current {
            // Highlight only a row that is really there; otherwise the table
            // would keep a phantom selection from the old view.
            state.selected = target.map(|index| rows[index].id.clone());
        } else if follow_current && scroll_to.is_some() {
            // A followed track gets the same highlight as the locate target, but
            // only when its row is actually in the current view and filter.
            state.selected = queue.current_id().cloned();
        }
        let empty = empty_state(state, &rows);

        // 1. Transport gets the whole window width at the bottom.
        egui::Panel::bottom("transport")
            .exact_size(theme::TRANSPORT_H)
            .frame(transport::bar_frame())
            .show(ui, |ui| {
                ui.set_height(theme::TRANSPORT_H);
                let current = queue
                    .current_id()
                    .and_then(|id| library.track(id))
                    .and_then(|track| track.duration_ms);
                let out = transport::show(
                    ui,
                    state,
                    player,
                    state.playback,
                    position.as_millis() as u64,
                    current,
                );
                if out.prev {
                    commands.push(Command::Prev);
                }
                if out.toggle {
                    commands.push(Command::Toggle);
                }
                if out.next {
                    commands.push(Command::Next);
                }
                if out.repeat {
                    let next = match player.repeat {
                        RepeatMode::Off => RepeatMode::All,
                        RepeatMode::All => RepeatMode::One,
                        RepeatMode::One => RepeatMode::Off,
                    };
                    commands.push(Command::SetRepeat(next));
                }
                if out.shuffle {
                    commands.push(Command::SetShuffle(!player.shuffle));
                }
                if out.mute {
                    commands.push(Command::ToggleMute);
                }
                if let Some(volume) = out.volume {
                    commands.push(Command::SetVolume(volume));
                }
                if out.locate {
                    if queue.current_id().is_some() {
                        state.locate_current = true;
                    } else {
                        state.toast = Some(Toast::new("当前没有正在播放的歌曲", now));
                    }
                }
                if let Some(ms) = out.seek {
                    commands.push(Command::Seek(Duration::from_millis(ms)));
                }
            });

        // 2. Toast sits directly above the transport.
        if state.toast.as_ref().is_some_and(|toast| toast.visible(now)) {
            egui::Panel::bottom("toast")
                .exact_size(theme::TOAST_H)
                .frame(theme::panel_frame(theme::TOAST_BG))
                .show(ui, |ui| {
                    ui.set_height(theme::TOAST_H);
                    toast::show(ui, &mut state.toast, now);
                });
        }

        // 3. Sidebar spans from the top to the toast.
        egui::Panel::left("sidebar")
            .exact_size(theme::SIDEBAR_W)
            .frame(theme::sidebar_frame())
            .show(ui, |ui| {
                if let Some(view) = sidebar::show(ui, state) {
                    state.view = view;
                    state.search.clear();
                    state.search_applied.clear();
                    state.search_changed_at = None;
                    state.selected = None;
                }
            });

        // 4. Top bar spans the remaining width.
        let mut topbar_out = topbar::TopbarOutput::default();
        egui::Panel::top("topbar")
            .exact_size(theme::TOPBAR_H)
            .frame(
                egui::Frame::new()
                    .fill(theme::WINDOW_BG)
                    .inner_margin(egui::Margin {
                        left: theme::GAP_L as i8,
                        right: theme::GAP_L as i8,
                        top: theme::GAP_M as i8,
                        bottom: theme::GAP_M as i8,
                    }),
            )
            .show(ui, |ui| {
                topbar_out = topbar::show(ui, state, library, scan, rows.len());
            });
        if topbar_out.add_folder {
            requests.push(UiRequest::AddFolder);
        }
        if topbar_out.rescan {
            commands.push(Command::RescanAll);
        }

        // 5. The table fills what is left.
        let mut table_out = TableOutput::default();
        egui::CentralPanel::no_frame()
            .frame(
                egui::Frame::new()
                    .fill(theme::WINDOW_BG)
                    .inner_margin(egui::Margin {
                        left: theme::GAP_L as i8,
                        right: theme::GAP_L as i8,
                        top: 0,
                        bottom: 0,
                    }),
            )
            .show(ui, |ui| {
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .accessibility_label("歌曲列表")
                        .accessibility_role(egui::Role::List),
                    |ui| {
                        table_out = table::show(
                            ui,
                            &rows,
                            state.selected.as_ref(),
                            state.sort_key,
                            state.sort_dir,
                            sorts_columns(state.view),
                            empty,
                            scroll_to,
                        );
                    },
                );
            });

        if let Some(key) = table_out.sort {
            if key == state.sort_key {
                state.sort_dir = state.sort_dir.flipped();
            } else {
                state.sort_key = key;
                state.sort_dir = SortDir::Asc;
            }
        }
        if table_out.add_folder {
            requests.push(UiRequest::AddFolder);
        }
        if let Some(action) = table_out.action {
            apply_table_action(action, &rows, state, commands, requests, favorites, now);
        }

        // 6. Modals are drawn above everything.
        let open = state.dialog.clone();
        if let Some(action) = dialogs::show(&ctx, &mut state.dialog) {
            if action == dialogs::DialogAction::Confirm {
                match open {
                    Some(Dialog::RemoveFolder { id, .. }) => {
                        commands.push(Command::RemoveFolder(id));
                    }
                    Some(Dialog::CleanMissing { .. }) => {
                        commands.push(Command::CleanMissing);
                    }
                    Some(Dialog::DeleteTrack { id, .. }) => {
                        commands.push(Command::DeleteTrack { id });
                    }
                    None => {}
                }
            }
        }
        if let Some(dialogs::EditorAction::Save { id, title, artist }) =
            dialogs::show_editor(&ctx, &mut state.editor)
        {
            commands.push(Command::UpdateTrackTags { id, title, artist });
        }
    }

    /// Playback state last reported by the backend.
    pub fn playback(&self) -> PlaybackState {
        self.state.playback
    }

    /// True when the first scan finished and at least one row is visible.
    pub fn ready_to_autoplay(&self) -> bool {
        !self.backend.scan_progress().scanning && !self.visible_ids().is_empty()
    }

    /// Current playhead (backend hint; updated every frame).
    pub fn position(&self) -> Duration {
        self.backend.position()
    }

    /// Ids of the rows currently visible, in view order (E2E autoplay uses the
    /// same order the table shows).
    pub fn visible_ids(&self) -> Vec<music_core::TrackId> {
        collect_rows(
            self.backend.library(),
            self.backend.history(),
            self.backend.queue(),
            &self.state,
            &self.favorites,
        )
        .into_iter()
        .map(|row| row.id.clone())
        .collect()
    }

    /// Build the `MUSIC_E2E_DUMP` snapshot (architecture.md §10.5). `window_rect`
    /// is physical pixels, `[left, top, right, bottom]`.
    pub fn e2e_snapshot(
        &self,
        pid: u32,
        window_rect: [i32; 4],
        data_dir: String,
    ) -> music_core::E2eSnapshot {
        let library = self.backend.library();
        let rows = collect_rows(
            library,
            self.backend.history(),
            self.backend.queue(),
            &self.state,
            &self.favorites,
        );
        let views = rows
            .iter()
            .take(200)
            .map(|row| music_core::RowView {
                title: row.title.to_owned(),
                artist: row.artist.to_owned(),
                duration_text: row.duration_text(),
                missing: row.missing,
                favorite: row.favorite,
                selected: self.state.selected.as_ref() == Some(row.id),
                problem: library.track(row.id).and_then(|track| track.problem),
            })
            .collect::<Vec<_>>();
        let current = self.backend.queue().current_id().cloned();
        let duration_ms = current
            .as_ref()
            .and_then(|id| library.track(id))
            .and_then(|track| track.duration_ms);
        let player = self.backend.player();
        music_core::E2eSnapshot {
            pid,
            state: self.state.playback,
            position_ms: self.backend.position().as_millis() as u64,
            duration_ms,
            volume: player.volume,
            muted: player.muted,
            view: self.state.view,
            row_count: rows.len(),
            rows: views,
            scan: self.backend.scan_progress(),
            window_rect,
            data_dir,
            queue: player.queue.clone(),
            current: player.current,
            message: self.state.toast.as_ref().map(|toast| toast.text.clone()),
            last_scan_ms: self.backend.last_scan_ms(),
        }
    }

    /// Consume the final `UiState`/`Shutdown` queued by the host even though
    /// the closing frame will not run another UI tick. `drain_events` ends with
    /// `poll_host`, which performs the synchronous persist flush.
    pub fn pump_backend_for_shutdown(&mut self) {
        let _ = self.backend.drain_events();
    }

    fn pump_backend(&mut self, now: f64) {
        let events = self.backend.drain_events();
        for event in events {
            match event {
                PlaybackEvent::State(playback) => self.state.playback = playback,
                // A new track started (double-click, next/prev, auto-advance).
                // Reveal and highlight it once; the user can scroll away later.
                PlaybackEvent::TrackChanged { .. } => self.state.follow_current = true,
                PlaybackEvent::TrackFailed { id, .. } => {
                    let name = self
                        .backend
                        .library()
                        .track(&id)
                        .map(track_file_name)
                        .unwrap_or_else(|| id.0.clone());
                    self.show_toast(format!("无法播放：{name}，已跳到下一首"), now);
                }
                PlaybackEvent::Audio(music_core::AudioEvent::DeviceInvalidated) => {
                    self.show_toast("音频设备已断开".to_owned(), now);
                }
                _ => {}
            }
        }
        let _ = self.backend.drain_scan();

        if let Some(message) = self.backend.message() {
            if self.state.last_message.as_deref() != Some(message.as_str()) {
                self.state.last_message = Some(message.clone());
                self.show_toast(message, now);
            }
        }
    }

    fn show_toast(&mut self, text: String, now: f64) {
        self.state.toast = Some(Toast::new(text, now));
    }

    /// Drop optimistic flips the backend has caught up with.
    fn prune_favorites(&mut self) {
        let library = self.backend.library();
        self.favorites
            .retain(|id, value| library.is_favorite(id) != *value);
    }

    fn handle_global_keys(&mut self, ctx: &egui::Context, ui: &egui::Ui) {
        if self.state.dialog.is_some() || self.state.editor.is_some() {
            return;
        }
        if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            self.state.folders_open = false;
            self.state.seek_preview_ms = None;
        }

        // Text fields keep their arrow keys for caret movement. Everywhere
        // else the arrows are transport shortcuts; consuming them here also
        // stops the table and the volume slider from reacting to the same
        // press (↑/↓ used to move the table selection).
        if !(ctx.text_edit_focused() || self.state.editing_search) {
            let (up, down, left, right) = ctx.input_mut(|input| {
                (
                    input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                    input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                    input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft),
                    input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight),
                )
            });
            if up || down {
                let volume = self.backend.player().volume;
                let next = stepped_volume(volume, up);
                if next != volume {
                    self.commands.push(Command::SetVolume(next));
                }
            }
            if left {
                self.commands.push(Command::Prev);
            }
            if right {
                self.commands.push(Command::Next);
            }
        }

        let wants_text = ctx.egui_wants_keyboard_input() || self.state.editing_search;
        if !wants_text && ui.input(|input| input.key_pressed(egui::Key::Space)) {
            self.commands.push(Command::Toggle);
        }
    }
}

fn empty_state(state: &UiState, rows: &[Row<'_>]) -> Empty {
    if rows.is_empty() && !state.search_applied.trim().is_empty() {
        return Empty::Search;
    }
    match state.view {
        ViewKind::All => Empty::All,
        ViewKind::Favorites => Empty::Favorites,
        ViewKind::History => Empty::History,
        ViewKind::Queue => Empty::Queue,
    }
}

/// Column sorting only makes sense for the library views: the queue and the
/// recency list have an order of their own (`docs/ui.md` §5.2, P22).
fn sorts_columns(view: ViewKind) -> bool {
    matches!(view, ViewKind::All | ViewKind::Favorites)
}

fn collect_rows<'a>(
    library: &'a Library,
    history: &[TrackId],
    queue: &Queue,
    state: &UiState,
    favorites: &BTreeMap<TrackId, bool>,
) -> Vec<Row<'a>> {
    let is_favorite = |id: &TrackId| {
        favorites
            .get(id)
            .copied()
            .unwrap_or_else(|| library.is_favorite(id))
    };
    let mut tracks: Vec<&'a Track> = match state.view {
        ViewKind::All => library.tracks.values().collect(),
        ViewKind::Favorites => library
            .tracks
            .values()
            .filter(|track| is_favorite(&track.id))
            .collect(),
        ViewKind::History => history.iter().filter_map(|id| library.track(id)).collect(),
        ViewKind::Queue => queue
            .items()
            .iter()
            .filter_map(|id| library.track(id))
            .collect(),
    };

    let needle = sort_key(state.search_applied.trim());
    if !needle.is_empty() {
        tracks.retain(|track| {
            sort_key(&track.title).contains(&needle)
                || sort_key(&track.artist).contains(&needle)
                || sort_key(&track.album).contains(&needle)
        });
    }
    if sorts_columns(state.view) {
        tracks
            .sort_by(|a, b| compare_tracks(a, b, state.sort_key.as_str(), state.sort_dir.as_str()));
    }

    tracks
        .into_iter()
        .map(|track| Row {
            id: &track.id,
            path: &track.path,
            title: &track.title,
            artist: &track.artist,
            duration_ms: track.duration_ms,
            size_bytes: track.size_bytes,
            missing: track.problem == Some(TrackProblem::Missing),
            failed: matches!(
                track.problem,
                Some(TrackProblem::DecodeFailed | TrackProblem::MetaUnreadable)
            ),
            favorite: is_favorite(&track.id),
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn apply_table_action(
    action: TableAction,
    rows: &[Row<'_>],
    state: &mut UiState,
    commands: &mut Vec<Command>,
    requests: &mut Vec<UiRequest>,
    favorites: &mut BTreeMap<TrackId, bool>,
    now: f64,
) {
    let Some(row) = rows.get(match action {
        TableAction::Select(index)
        | TableAction::Activate(index)
        | TableAction::ToggleFavorite(index)
        | TableAction::Delete(index)
        | TableAction::Edit(index)
        | TableAction::Identify(index)
        | TableAction::Reveal(index) => index,
    }) else {
        return;
    };
    match action {
        TableAction::Select(_) => {
            state.selected = Some(row.id.clone());
        }
        TableAction::ToggleFavorite(_) => {
            let next = !row.favorite;
            favorites.insert(row.id.clone(), next);
            requests.push(UiRequest::ToggleFavorite(row.id.clone()));
        }
        TableAction::Delete(_) => {
            state.dialog = Some(Dialog::DeleteTrack {
                id: row.id.clone(),
                title: row.title.to_owned(),
            });
        }
        TableAction::Edit(_) => {
            state.selected = Some(row.id.clone());
            if row.missing {
                state.toast = Some(Toast::new(format!("该文件已缺失：{}", file_name(row)), now));
                return;
            }
            state.editor = Some(TrackEdit::new(
                row.id.clone(),
                file_name(row),
                row.title.to_owned(),
                row.artist.to_owned(),
            ));
        }
        TableAction::Identify(_) => {
            state.selected = Some(row.id.clone());
            if row.missing {
                state.toast = Some(Toast::new(format!("该文件已缺失：{}", file_name(row)), now));
                return;
            }
            if state.identifying.is_some() {
                state.toast = Some(Toast::new("已有歌曲正在识别，请稍候".to_owned(), now));
                return;
            }
            state.identifying = Some(row.id.clone());
            state.toast = Some(Toast::new(format!("正在识别：{}", file_name(row)), now));
            requests.push(UiRequest::IdentifySong {
                id: row.id.clone(),
                path: row.path.to_owned(),
            });
        }
        TableAction::Reveal(_) => {
            state.selected = Some(row.id.clone());
            if row.missing {
                state.toast = Some(Toast::new(format!("该文件已缺失：{}", file_name(row)), now));
                return;
            }
            requests.push(UiRequest::RevealTrack {
                path: row.path.to_owned(),
            });
        }
        TableAction::Activate(index) => {
            if row.missing {
                state.toast = Some(Toast::new(format!("该文件已缺失：{}", file_name(row)), now));
                return;
            }
            if row.failed {
                state.toast = Some(Toast::new(format!("无法播放：{}", file_name(row)), now));
                return;
            }
            let items: Vec<TrackId> = rows.iter().map(|row| row.id.clone()).collect();
            state.selected = Some(row.id.clone());
            commands.push(Command::SetQueue {
                items,
                start: index,
            });
            commands.push(Command::Play);
        }
    }
}

fn name_of(path: &str) -> Option<String> {
    Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
}

fn file_name(row: &Row<'_>) -> String {
    name_of(row.path).unwrap_or_else(|| row.title.to_owned())
}

fn track_file_name(track: &Track) -> String {
    Path::new(&track.path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| track.title.clone())
}

/// One arrow press: ±5, clamped to the player's 0–100 range (`docs/ui.md` §5).
const VOLUME_STEP: u8 = 5;

fn stepped_volume(volume: u8, up: bool) -> u8 {
    if up {
        volume
            .saturating_add(VOLUME_STEP)
            .min(music_core::MAX_VOLUME)
    } else {
        volume.saturating_sub(VOLUME_STEP)
    }
}

/// eframe adapter: forwarding plus repaint throttling (§2.3).
pub struct EframeApp {
    inner: App,
}

impl EframeApp {
    pub fn new(app: App) -> Self {
        Self { inner: app }
    }

    pub fn inner(&self) -> &App {
        &self.inner
    }

    pub fn inner_mut(&mut self) -> &mut App {
        &mut self.inner
    }
}

impl eframe::App for EframeApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.inner.ui(ui);
        let interval = match self.inner.playback() {
            PlaybackState::Playing | PlaybackState::Loading => Duration::from_millis(16),
            _ => Duration::from_millis(500),
        };
        ui.ctx().request_repaint_after(interval);
    }
}

// ---------------------------------------------------------------------------
// Fake backend (feature `test-support`)
// ---------------------------------------------------------------------------

/// In-memory [`AppBackend`] used by `tests/ui_shell.rs`; no files, no threads.
#[cfg(any(test, feature = "test-support"))]
pub struct FakeBackend {
    library: Library,
    history: Vec<TrackId>,
    queue: Queue,
    player: PlayerState,
    position: Duration,
    scan: ScanProgress,
    message: Option<String>,
    events: Vec<PlaybackEvent>,
    scans: Vec<ScanMsg>,
}

#[cfg(any(test, feature = "test-support"))]
const SAMPLE: [(&str, &str, u64); 13] = [
    ("晴天", "周杰伦", 269),
    ("夜空中最亮的星", "逃跑计划", 252),
    ("稻香", "周杰伦", 223),
    ("富士山下", "陈奕迅", 259),
    ("起风了", "买辣椒也用券", 311),
    ("演员", "薛之谦", 261),
    ("成都", "赵雷", 328),
    ("光年之外", "邓紫棋", 235),
    ("平凡之路", "朴树", 302),
    ("海阔天空", "Beyond", 325),
    ("红豆", "王菲", 276),
    ("岁月神偷", "金玟岐", 285),
    ("旧梦", "", 0),
];

#[cfg(any(test, feature = "test-support"))]
impl FakeBackend {
    pub fn empty() -> Self {
        Self {
            library: Library::new(),
            history: Vec::new(),
            queue: Queue::new(),
            player: PlayerState {
                queue: Vec::new(),
                current: None,
                repeat: RepeatMode::Off,
                shuffle: false,
                volume: 70,
                muted: false,
                position_ms: 0,
            },
            position: Duration::ZERO,
            scan: ScanProgress {
                scanning: false,
                done: 0,
                total: 0,
                failed_folders: 0,
            },
            message: None,
            events: vec![PlaybackEvent::State(PlaybackState::Paused)],
            scans: Vec::new(),
        }
    }

    /// Two folders and thirteen tracks, the last one missing.
    pub fn sample() -> Self {
        let mut backend = Self::empty();
        backend.add_folders();
        for (index, (title, artist, seconds)) in SAMPLE.iter().enumerate() {
            let missing = index + 1 == SAMPLE.len();
            let track = fake_track(index, title, artist, *seconds, missing);
            backend.library.tracks.insert(track.id.clone(), track);
        }
        let ids: Vec<TrackId> = backend
            .library
            .tracks
            .values()
            .take(3)
            .map(|track| track.id.clone())
            .collect();
        backend.queue = Queue::from_state(ids.clone(), Some(0), RepeatMode::Off, false);
        backend.player.queue = ids.clone();
        backend.player.current = Some(0);
        backend.player.position_ms = 83_000;
        backend.history = ids;
        backend.position = Duration::from_millis(83_000);
        backend
    }

    pub fn with_tracks(count: usize) -> Self {
        let mut backend = Self::empty();
        backend.add_folders();
        for index in 0..count {
            let (title, artist, seconds) = SAMPLE[index % SAMPLE.len()];
            let track = fake_track(index, title, artist, seconds, false);
            backend.library.tracks.insert(track.id.clone(), track);
        }
        let ids: Vec<TrackId> = backend
            .library
            .tracks
            .values()
            .take(3)
            .map(|track| track.id.clone())
            .collect();
        backend.queue = Queue::from_state(ids.clone(), Some(0), RepeatMode::Off, false);
        backend.player.queue = ids;
        backend.player.current = Some(0);
        backend
    }

    /// `count` uniquely titled tracks, all queued, playing `current`.
    pub fn with_unique_queue(count: usize, current: usize) -> Self {
        let mut backend = Self::empty();
        backend.add_folders();
        for index in 0..count {
            let title = format!("曲目{index:03}");
            let track = fake_track(index, &title, "测试", 180, false);
            backend.library.tracks.insert(track.id.clone(), track);
        }
        let ids: Vec<TrackId> = backend.library.tracks.keys().cloned().collect();
        let current = current.min(ids.len().saturating_sub(1));
        backend.queue = Queue::from_state(
            ids.clone(),
            (!ids.is_empty()).then_some(current),
            RepeatMode::Off,
            false,
        );
        backend.player.queue = ids;
        backend.player.current = (!backend.player.queue.is_empty()).then_some(current);
        backend.player.position_ms = 0;
        backend.position = Duration::ZERO;
        backend
    }

    /// Mark the first track with `title` as a favorite so the Favorites view
    /// has a row to exercise.
    pub fn with_favorite(mut self, title: &str) -> Self {
        let id = self
            .library
            .tracks
            .values()
            .find(|track| track.title == title)
            .map(|track| track.id.clone());
        if let Some(id) = id {
            self.library.toggle_favorite(&id);
        }
        self
    }

    /// Replace the recency list, newest first (P22).
    pub fn with_history(mut self, ids: Vec<TrackId>) -> Self {
        self.history = ids;
        self
    }

    pub fn with_message(mut self, message: impl Into<String>) -> Self {
        self.message = Some(message.into());
        self
    }

    pub fn push_event(&mut self, event: PlaybackEvent) {
        self.events.push(event);
    }

    pub fn library_mut(&mut self) -> &mut Library {
        &mut self.library
    }

    pub fn player_mut(&mut self) -> &mut PlayerState {
        &mut self.player
    }

    pub fn set_position(&mut self, position: Duration) {
        self.position = position;
    }

    fn add_folders(&mut self) {
        self.library.folders.push(Folder {
            id: FolderId(r"d:\music".to_owned()),
            path: r"D:\Music".to_owned(),
            unavailable: false,
        });
        self.library.folders.push(Folder {
            id: FolderId(r"e:\无损\周杰伦".to_owned()),
            path: r"E:\无损\周杰伦".to_owned(),
            unavailable: false,
        });
    }
}

#[cfg(any(test, feature = "test-support"))]
fn fake_track(index: usize, title: &str, artist: &str, seconds: u64, missing: bool) -> Track {
    let path = format!(r"D:\Music\{:02} {title}.mp3", index + 1);
    Track {
        id: TrackId(path.to_lowercase()),
        path,
        title: title.to_owned(),
        artist: artist.to_owned(),
        album: String::new(),
        duration_ms: if missing { None } else { Some(seconds * 1000) },
        size_bytes: (!missing).then_some(4_194_304 + index as u64 * 262_144),
        problem: missing.then_some(TrackProblem::Missing),
        added_seq: index as u64,
    }
}

#[cfg(any(test, feature = "test-support"))]
impl AppBackend for FakeBackend {
    fn library(&self) -> &Library {
        &self.library
    }

    fn queue(&self) -> &Queue {
        &self.queue
    }

    fn history(&self) -> &[TrackId] {
        &self.history
    }

    fn player(&self) -> &PlayerState {
        &self.player
    }

    fn position(&self) -> Duration {
        self.position
    }

    fn scan_progress(&self) -> ScanProgress {
        self.scan
    }

    fn message(&self) -> Option<String> {
        self.message.clone()
    }

    fn drain_events(&mut self) -> Vec<PlaybackEvent> {
        std::mem::take(&mut self.events)
    }

    fn drain_scan(&mut self) -> Vec<ScanMsg> {
        std::mem::take(&mut self.scans)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sort_keys_round_trip() {
        for key in [
            SortKey::Title,
            SortKey::Artist,
            SortKey::Size,
            SortKey::Duration,
        ] {
            assert_eq!(SortKey::parse(key.as_str()), key);
        }
        assert_eq!(SortKey::parse("bogus"), SortKey::Title);
        assert_eq!(SortDir::parse("DESC"), SortDir::Desc);
        assert_eq!(SortDir::parse("asc"), SortDir::Asc);
        assert_eq!(SortDir::Asc.flipped(), SortDir::Desc);
        assert_eq!(SortDir::Desc.flipped(), SortDir::Asc);
    }

    #[test]
    fn arrow_volume_steps_by_five_and_clamps() {
        assert_eq!(stepped_volume(70, true), 75);
        assert_eq!(stepped_volume(70, false), 65);
        assert_eq!(stepped_volume(98, true), 100);
        assert_eq!(stepped_volume(100, true), 100);
        assert_eq!(stepped_volume(3, false), 0);
        assert_eq!(stepped_volume(0, false), 0);
    }

    #[test]
    fn search_is_debounced_by_120ms() {
        let mut state = UiState {
            search: "晴".to_owned(),
            ..UiState::default()
        };
        state.tick_search(10.0);
        assert!(
            state.search_applied.is_empty(),
            "must not filter immediately"
        );
        state.tick_search(10.119);
        assert!(state.search_applied.is_empty());
        state.tick_search(10.121);
        assert_eq!(state.search_applied, "晴");
        assert!(state.search_changed_at.is_none());
    }

    #[test]
    fn default_state_is_title_ascending() {
        let state = UiState::default();
        assert_eq!(state.view, ViewKind::All);
        assert_eq!(state.sort_key, SortKey::Title);
        assert_eq!(state.sort_dir, SortDir::Asc);
        assert!(state.dialog.is_none());
    }

    #[test]
    fn fake_backend_has_thirteen_rows_and_one_missing() {
        let backend = FakeBackend::sample();
        assert_eq!(backend.library.len(), 13);
        let missing = backend
            .library
            .tracks
            .values()
            .filter(|track| track.problem == Some(TrackProblem::Missing))
            .count();
        assert_eq!(missing, 1);
        assert_eq!(backend.library.folders.len(), 2);
    }

    #[test]
    fn empty_backend_is_empty() {
        let backend = FakeBackend::empty();
        assert!(backend.library.is_empty());
        assert!(backend.queue.is_empty());
    }

    #[test]
    fn e2e_snapshot_reports_the_visible_rows() {
        let app = App::new(Box::new(FakeBackend::sample()), UiState::default());
        let snapshot = app.e2e_snapshot(42, [-3000, 0, -2100, 600], "C:/tmp".to_owned());
        assert_eq!(snapshot.pid, 42);
        assert_eq!(snapshot.window_rect, [-3000, 0, -2100, 600]);
        assert_eq!(snapshot.data_dir, "C:/tmp");
        assert_eq!(snapshot.row_count, 13);
        assert_eq!(snapshot.rows.len(), 13);
        assert_eq!(snapshot.view, ViewKind::All);
        assert!(snapshot.rows.iter().any(|row| row.missing));
        assert!(snapshot.rows.iter().any(|row| row.duration_text != "--:--"));
        assert_eq!(snapshot.volume, 70);
        assert_eq!(snapshot.state, PlaybackState::Idle);
    }

    #[test]
    fn visible_ids_follow_the_search_filter() {
        let mut app = App::new(Box::new(FakeBackend::sample()), UiState::default());
        assert_eq!(app.visible_ids().len(), 13);
        app.state.search = "晴".to_owned();
        app.state.search_applied = "晴".to_owned();
        let ids = app.visible_ids();
        assert_eq!(ids.len(), 1);
        assert!(app.state.selected.is_none());
        // Selecting the single row survives a re-render pass.
        app.state.selected = ids.first().cloned();
        assert_eq!(app.state.selected.as_ref(), ids.first());
    }

    #[test]
    fn file_name_comes_from_the_path() {
        let backend = FakeBackend::sample();
        let track = backend.library.tracks.values().next().expect("track");
        let name = track_file_name(track);
        assert!(name.ends_with(".mp3"), "unexpected name {name}");
        assert!(!name.contains('\\'), "path leaked: {name}");
    }
}
