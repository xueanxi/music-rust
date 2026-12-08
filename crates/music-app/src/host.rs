//! eframe host: owns the [`App`], dispatches its commands/requests, keeps the
//! E2E snapshot fresh and performs the §7 shutdown protocol on window close.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender};
use eframe::CreationContext;
use music_core::AtomicWriter;
use music_core::{Command, TrackId, WindowState};
use music_platform::{
    clear_instance, pick_folders, process_window_rect, set_app_user_model_id, InstanceInfo,
    SingleInstance, Win32Writer,
};
use tracing::{error, info, warn};

use crate::app::{App, UiRequest};
use crate::backend::HostRequest;
use crate::config::AppConfig;
use crate::playback_thread::PlaybackHandle;
use crate::reveal::Revealer;
use crate::song_id::AhaClient;
use crate::wiring::{Built, E2E_INTERVAL};

/// DPI assumed when Windows reports none (decisions.md P13.1).
const DEFAULT_DPI: u32 = 96;

struct PendingIdentification {
    id: TrackId,
    result: Receiver<Result<(String, String), String>>,
}

/// Frame host handed to eframe.
pub struct Host {
    app: App,
    playback: Option<PlaybackHandle>,
    host_tx: Sender<HostRequest>,
    config: AppConfig,
    data_dir: PathBuf,
    instance: Option<SingleInstance>,
    window: WindowState,
    maximized: bool,
    pid: u32,
    last_e2e: Instant,
    last_push: Instant,
    last_pushed: Option<(u32, u32, i32, i32, u32, bool)>,
    shutdown_done: bool,
    autoplay_done: bool,
    fonts_ready: bool,
    atlas_budget: crate::ui::theme::AtlasBudget,
    window_ready: bool,
    hwnd: usize,
    identification: Option<PendingIdentification>,
    reveal: Revealer,
    // --- MUSIC_PERF=1 only (docs/testing.md §8) ---
    perf: crate::perf::Perf,
}

impl Host {
    pub fn new(built: Built, window: WindowState, maximized: bool) -> Self {
        Self {
            app: built.app,
            playback: Some(built.playback),
            host_tx: built.host_tx,
            config: built.config,
            data_dir: built.data_dir,
            instance: built.instance,
            window,
            maximized,
            pid: std::process::id(),
            last_e2e: Instant::now() - E2E_INTERVAL,
            last_push: Instant::now() - Duration::from_secs(10),
            last_pushed: None,
            shutdown_done: false,
            autoplay_done: false,
            fonts_ready: false,
            atlas_budget: crate::ui::theme::AtlasBudget::new(),
            window_ready: false,
            hwnd: 0,
            identification: None,
            reveal: Revealer::system(),
            perf: crate::perf::Perf::new(Instant::now()),
        }
    }

    /// One-time setup that needs the live egui context: fonts, style, dark
    /// title bar and `instance.json`.
    pub fn install(&mut self, cc: &CreationContext<'_>) {
        crate::ui::theme::setup_fonts(&cc.egui_ctx);
        crate::ui::theme::apply_style(&cc.egui_ctx);
        set_app_user_model_id();
        self.fonts_ready = true;
        self.install_window();
    }

    /// Window-dependent setup. The HWND may not exist yet during
    /// `CreationContext`, so the first frames retry until it does.
    fn install_window(&mut self) {
        if self.window_ready {
            return;
        }
        let e2e = self.config.e2e_dump.is_some();
        // eframe creates the root viewport hidden and only shows it after the
        // first frame. Enumerate hidden windows too: with `require_visible`
        // the first `WM_SETICON` would arrive only after Windows had already
        // built the taskbar button with the default large icon.
        if let Some(hwnd) = music_platform::find_window(self.pid, false) {
            // `with_icon` installs the small class icon before the first frame.
            // Re-assert both sizes on the real HWND because eframe's own large
            // icon fallback uses GetActiveWindow and never runs for a window
            // shown without activation (focus-stealing prevention, E2E).
            match music_platform::load_icon(include_bytes!("../assets/icon.ico")) {
                Some(icon) => {
                    if !music_platform::set_window_icon(hwnd, icon) {
                        warn!("could not install the application window icon");
                    }
                }
                None => warn!("could not load the embedded application icon"),
            }
            let _ = music_platform::apply_dark_titlebar(hwnd);
            if e2e {
                // Never let an automated run take focus from the user.
                let _ = music_platform::make_no_activate(hwnd);
                let _ = music_platform::show_no_activate(hwnd);
            }
            self.hwnd = hwnd.0 as usize;
            // winit 0.30's own WM_DPICHANGED handling loops when a drag crosses
            // a mixed-DPI boundary (winit #4600); re-apply Microsoft's contract
            // on top of it. No-op if it cannot be installed.
            if !music_platform::install_dpi_drag_fix(hwnd) {
                warn!("the WM_DPICHANGED drag fix is not installed");
            }
            self.write_instance(self.hwnd);
            info!(hwnd = self.hwnd, "window ready");
            // Points vs physical pixels: reassert the exact saved geometry.
            // A maximized window must keep its maximized flag, so never place
            // one with a normal rect.
            let saved_rect = music_platform::Rect::new(
                self.window.x,
                self.window.y,
                self.window.w as i32,
                self.window.h as i32,
            );
            if !self.maximized {
                let _ = music_platform::place_window(hwnd, &saved_rect);
                // winit applies Windows' WM_DPICHANGED suggested rectangle,
                // which preserves *logical* size; `state.json` is physical
                // (P13.1). Moving an already-sized window to a 192-DPI
                // secondary therefore scaled 1600×1000 to 2557×1596 on
                // reopen. Once the new DPI is active, put the saved physical
                // rect back.
                if let Some(actual) = music_platform::window_placement(hwnd) {
                    if actual.rect != saved_rect {
                        let _ = music_platform::place_window(hwnd, &saved_rect);
                    }
                }
            }
            // Read back what the window really is: `place_window` can land on
            // another monitor with a different DPI, and Windows then applies
            // its own resize. The live rect/DPI is the only trustworthy truth.
            if let Some(placement) = music_platform::window_placement(hwnd) {
                self.window = WindowState {
                    x: placement.rect.x,
                    y: placement.rect.y,
                    w: placement.rect.w.max(0) as u32,
                    h: placement.rect.h.max(0) as u32,
                    dpi: placement.dpi,
                };
                self.maximized = placement.maximized;
            }
            if self.config.e2e_dump.is_some() {
                if let Some(rect) = music_platform::window_rect(hwnd) {
                    if rect.x + rect.w > 0 {
                        // AGENTS.md: automation must never touch a real screen.
                        error!(
                            rect = ?(rect.x, rect.y, rect.w, rect.h),
                            "E2E window is on a visible monitor; aborting"
                        );
                        std::process::exit(3);
                    }
                }
            }
            self.window_ready = true;
        }
    }

    /// Sample the live window geometry/DPI/maximized state.
    ///
    /// This is what makes a drag or resize reach `state.json`: reading the
    /// window once at startup (the previous behaviour) meant the saved geometry
    /// was frozen at launch, so a window dragged to the other monitor reopened
    /// on the old one at the old size.
    fn sync_window(&mut self) {
        if !self.window_ready || self.hwnd == 0 {
            return;
        }
        let Some(placement) = music_platform::window_placement_raw(self.hwnd) else {
            return;
        };
        self.window = WindowState {
            x: placement.rect.x,
            y: placement.rect.y,
            w: placement.rect.w.max(0) as u32,
            h: placement.rect.h.max(0) as u32,
            dpi: placement.dpi,
        };
        self.maximized = placement.maximized;
    }

    fn write_instance(&self, hwnd: usize) {
        if self.config.no_single_instance {
            return;
        }
        let info = InstanceInfo {
            pid: self.pid,
            hwnd,
            started_at: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0),
        };
        if let Err(err) = music_platform::write_instance(&self.data_dir, &info) {
            warn!(%err, "could not write instance.json");
        }
    }

    /// Returns whether anything was handed to another thread, i.e. whether a
    /// reply event is now in flight.
    fn dispatch(&mut self, now: f64) -> bool {
        // A reveal finished on its worker: surface a failure toast on this frame.
        // `poll` never blocks, so a stuck shell cannot stall the frame.
        if let Some((path, ok)) = self.reveal.poll() {
            if ok {
                info!(path = %path.display(), "revealed in explorer");
            } else {
                self.app.reveal_failed(&path.to_string_lossy(), now);
            }
        }
        let mut sent = false;
        let commands = self.app.take_commands();
        for command in commands {
            sent = true;
            for routed in route(command) {
                match routed {
                    Routed::Playback(command) => {
                        if self.config.perf {
                            self.perf.on_command(&command, Instant::now());
                        }
                        if let Some(playback) = &self.playback {
                            let _ = playback.send(command);
                        }
                    }
                    Routed::Library(request) => {
                        let _ = self.host_tx.send(request);
                    }
                }
            }
        }
        for request in self.app.take_requests() {
            sent = true;
            match request {
                UiRequest::AddFolder => {
                    let folders = pick_folders(None);
                    for folder in folders {
                        let _ = self.host_tx.send(HostRequest::AddFolder(folder));
                    }
                }
                UiRequest::ToggleFavorite(id) => {
                    let _ = self.host_tx.send(HostRequest::ToggleFavorite(id));
                }
                UiRequest::IdentifySong { id, path } => {
                    self.start_identification(id, path, now);
                }
                UiRequest::RevealTrack { path } => {
                    // The shell call blocks for as long as Explorer takes, so it
                    // runs on a worker (see reveal.rs); the frame only starts it.
                    if !self.reveal.request(PathBuf::from(&path)) {
                        tracing::debug!(%path, "a reveal is already in flight; request dropped");
                    }
                }
            }
        }
        sent
    }

    fn start_identification(&mut self, id: TrackId, path: String, now: f64) {
        if self.identification.is_some() {
            warn!("ignoring identification request while another is running");
            return;
        }
        let (result_tx, result_rx) = crossbeam_channel::bounded(1);
        let worker_path = path.clone();
        let spawned = std::thread::Builder::new()
            .name("song-identification".to_owned())
            .spawn(move || {
                let result = AhaClient::new()
                    .identify(Path::new(&worker_path))
                    .map(|song| (song.title, song.artist))
                    .map_err(|error| error.to_string());
                let _ = result_tx.send(result);
            });
        if let Err(error) = spawned {
            self.app
                .finish_identification(id, Err(format!("无法启动识别线程：{error}")), now);
            return;
        }
        self.identification = Some(PendingIdentification {
            id,
            result: result_rx,
        });
    }

    fn poll_identification(&mut self, now: f64) {
        let finished =
            self.identification
                .as_ref()
                .and_then(|pending| match pending.result.try_recv() {
                    Ok(result) => Some((pending.id.clone(), result)),
                    Err(crossbeam_channel::TryRecvError::Disconnected) => {
                        Some((pending.id.clone(), Err("识别线程异常结束".to_owned())))
                    }
                    Err(crossbeam_channel::TryRecvError::Empty) => None,
                });
        let Some((id, result)) = finished else {
            return;
        };
        self.identification = None;
        self.app.finish_identification(id, result, now);
    }

    /// Drag-and-drop import: every dropped directory becomes a folder, files
    /// are ignored (the spec adds folders, not single tracks).
    fn import_dropped(&self, ctx: &egui::Context) {
        let dropped = ctx.input(|input| input.raw.dropped_files.clone());
        for folder in dropped_folders(&dropped) {
            let _ = self.host_tx.send(HostRequest::AddFolder(folder));
        }
    }

    /// Push the UI-owned persistence fields to the backend.
    ///
    /// Debounced to one push every 2 s while a drag is in progress, plus a
    /// forced push on shutdown so the final geometry always lands. Ignored until
    /// the HWND exists: before that the only rect available is the pre-install
    /// one, whose DPI is the previous session's.
    fn push_ui_state(&mut self, force: bool) {
        if !self.window_ready {
            return;
        }
        if !force && self.last_push.elapsed() < Duration::from_secs(2) {
            return;
        }
        let key = (
            self.window.w,
            self.window.h,
            self.window.x,
            self.window.y,
            self.window.dpi,
            self.maximized,
        );
        if !force && self.last_pushed == Some(key) {
            return;
        }
        self.last_pushed = Some(key);
        self.last_push = Instant::now();
        let state = self.app.state();
        let _ = self.host_tx.send(HostRequest::UiState {
            sort_key: state.sort_key.as_str().to_owned(),
            sort_dir: state.sort_dir.as_str().to_owned(),
            window: self.window,
            maximized: self.maximized,
            view: state.view,
        });
    }

    fn write_e2e(&mut self) {
        let Some(path) = self.config.e2e_dump.clone() else {
            return;
        };
        if self.last_e2e.elapsed() < E2E_INTERVAL {
            return;
        }
        self.last_e2e = Instant::now();

        let raw = music_platform::window_rect_raw(self.hwnd);
        let fallback = process_window_rect(self.pid);
        let rect = raw
            .or(fallback)
            .map(|rect| [rect.x, rect.y, rect.x + rect.w, rect.y + rect.h])
            .unwrap_or([0, 0, 0, 0]);
        if rect[2] > 0 {
            // Never let an automated run paint on the user's desktop.
            let _ = std::fs::write(
                path.with_extension("abort"),
                format!("window rect {rect:?} touches a visible monitor"),
            );
            error!(?rect, "E2E snapshot aborted: window is visible");
            std::process::exit(3);
        }
        // `sync_window` (called every frame) already refreshed `self.window` from
        // the same window, including the DPI and the restore rect.
        let snapshot = self
            .app
            .e2e_snapshot(self.pid, rect, self.data_dir.display().to_string());
        match serde_json::to_vec(&snapshot) {
            Ok(bytes) => {
                if let Err(err) = Win32Writer::new().save(&path, &bytes) {
                    warn!(%err, "could not write E2E snapshot");
                }
            }
            Err(err) => warn!(%err, "could not serialize E2E snapshot"),
        }

        self.maybe_autoplay();
    }

    /// `MUSIC_E2E_AUTOPLAY`: start that row once the first scan is done.
    ///
    /// Runs without the snapshot writer too, so `tools/perf.ps1` can measure
    /// frame pacing without paying for a 100 ms atomic snapshot write.
    fn maybe_autoplay(&mut self) {
        let Some(row) = self.config.e2e_autoplay else {
            return;
        };
        if self.autoplay_done || !self.app.ready_to_autoplay() {
            return;
        }
        self.autoplay_done = true;
        let ids = self.app.visible_ids();
        let start = row.saturating_sub(1).min(ids.len().saturating_sub(1));
        info!(row, start, ids = ids.len(), "autoplay hook firing");
        if !ids.is_empty() {
            if let Some(playback) = &self.playback {
                if self.config.perf {
                    self.perf.on_command(&Command::Play, Instant::now());
                }
                let queued = playback.send(Command::SetQueue { items: ids, start });
                let played = playback.send(Command::Play);
                info!(queued, played, "autoplay commands sent");
            }
        }
    }

    /// `MUSIC_PERF=1`: frame pacing plus click-to-sound / seek latency.
    fn record_perf(&mut self, ui: &egui::Ui) {
        if !self.config.perf {
            return;
        }
        let now = Instant::now();
        if let Some((frames, p50, p95)) = self.perf.report(now) {
            info!(
                frames,
                p50_ms = format_args!("{p50:.2}"),
                p95_ms = format_args!("{p95:.2}"),
                "perf frame"
            );
        }
        let observed = self.perf.observe(
            now,
            self.app.playback(),
            self.app.position().as_millis() as u64,
        );
        if let Some(ms) = observed.click_to_sound_ms {
            info!(click_to_sound_ms = ms, "perf play");
        }
        if let Some(ms) = observed.seek_ms {
            info!(seek_ms = ms, "perf seek");
        }
        if let Some(target) = observed.want_seek {
            if let Some(playback) = &self.playback {
                if playback.send(Command::Seek(target)) {
                    self.perf.seek_sent(now, target);
                }
            }
        }
        let _ = ui;
    }

    /// §7 shutdown: final save → playback join → scans join → instance cleanup.
    fn shutdown(&mut self) {
        if self.shutdown_done {
            return;
        }
        self.shutdown_done = true;
        self.identification = None;
        info!("shutting down");

        // A move/resize right before closing must not be lost to the 2 s
        // debounce: the backend saves whatever its last `UiState` carried.
        self.sync_window();
        self.push_ui_state(true);

        let (ack_tx, ack_rx) = crossbeam_channel::bounded(1);
        let _ = self.host_tx.send(HostRequest::Shutdown(ack_tx));
        // No UI frame follows the close request, so nobody would otherwise
        // drain `UiState`/`Shutdown` from the backend channel. Pump it once
        // here; the Shutdown handler flushes both files synchronously.
        self.app.pump_backend_for_shutdown();
        let _ = ack_rx.recv_timeout(Duration::from_secs(1));

        if let Some(playback) = self.playback.take() {
            if !playback.shutdown(Duration::from_secs(1)) {
                warn!("playback thread did not stop within 1 s");
            }
        }
        if !self.config.no_single_instance {
            clear_instance(&self.data_dir);
        }
        self.instance = None;
    }

    /// Write one final snapshot so E2E tests can assert the post-exit state.
    fn final_snapshot(&mut self) {
        self.last_e2e = Instant::now() - E2E_INTERVAL;
        self.write_e2e();
    }
}

impl eframe::App for Host {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if !self.fonts_ready {
            crate::ui::theme::setup_fonts(ui.ctx());
            crate::ui::theme::apply_style(ui.ctx());
            self.fonts_ready = true;
        } else {
            // egui never shrinks its glyph atlas; cap it so a long CJK
            // library at 200% DPI cannot pin tens of MB (theme.rs).
            let size = ui.ctx().fonts(|fonts| fonts.font_image_size());
            if self.atlas_budget.should_rebuild(size, Instant::now()) {
                let before = crate::ui::theme::atlas_bytes(size);
                let variant = self.atlas_budget.variant();
                if crate::ui::theme::rebuild_fonts(ui.ctx(), variant) {
                    info!(
                        before_mb = before as f64 / (1024.0 * 1024.0),
                        cap_mb = crate::ui::theme::ATLAS_CAP_BYTES as f64 / (1024.0 * 1024.0),
                        variant,
                        "font atlas over cap; rebuilding"
                    );
                    ui.ctx().request_repaint();
                }
            }
        }
        let close = ui.ctx().input(|input| input.viewport().close_requested());
        if close && !self.shutdown_done {
            self.shutdown();
            self.final_snapshot();
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }

        self.install_window();
        self.sync_window();
        let now = ui.ctx().input(|input| input.time);
        self.poll_identification(now);
        self.app.ui(ui);
        self.import_dropped(ui.ctx());
        if self.dispatch(now) {
            // The reply (state/mode/volume event) lands after this frame. Idle
            // repaints are 500 ms apart, which reads as "the button did nothing"
            // for a transport toggle, so do not wait for the timer.
            ui.ctx().request_repaint();
        }
        self.push_ui_state(false);
        self.maybe_autoplay();
        self.write_e2e();
        self.record_perf(ui);
        // Keep the event loop alive: without an explicit repaint request eframe
        // idles after the first few frames and both the UI and the E2E snapshot
        // freeze (the playback thread keeps running in the background).
        let interval = if self.config.e2e_dump.is_some() {
            Duration::from_millis(50)
        } else if self.identification.is_some() {
            Duration::from_millis(100)
        } else {
            match self.app.playback() {
                music_core::PlaybackState::Playing | music_core::PlaybackState::Loading => {
                    Duration::from_millis(16)
                }
                _ => Duration::from_millis(500),
            }
        };
        ui.ctx().request_repaint_after(interval);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.shutdown();
    }
}

/// Directories among the dropped files, in drop order.
fn dropped_folders(files: &[egui::DroppedFileHandle]) -> Vec<PathBuf> {
    files
        .iter()
        .map(|file| file.path().to_path_buf())
        .filter(|path| path.is_dir())
        .collect()
}

/// Trait object used by `main` so the host type stays private.
pub fn run(config: AppConfig) -> eframe::Result {
    // Acquire before building: a second instance must not start threads/scans.
    let data_dir = config
        .data_dir
        .clone()
        .unwrap_or_else(|| std::env::temp_dir().join("music-rust-readonly"));
    let instance = acquire_instance(&config, &data_dir);
    let mut built = crate::wiring::build(&config);
    built.instance = instance;
    // Automated runs must never pull focus, so the listener is production-only.
    if built.instance.is_some() && config.e2e_dump.is_none() {
        spawn_activate_listener(&data_dir);
    }
    let state = built.state.clone();
    let read_only = built.read_only;
    let monitors = music_platform::MonitorList::enumerate();
    let rect = music_platform::restore_rect(&state, &monitors, config.window_pos);
    // The viewport is built in logical points. Convert with the DPI of the
    // monitor that will host the window (`restore_rect` already rescaled the
    // physical rect for it), never with the DPI saved by the previous session:
    // the saved DPI describes where the window *was*, not where it is going.
    let target_dpi = monitors
        .nearest(rect.center())
        .map_or(DEFAULT_DPI, |monitor| monitor.dpi)
        .max(96);
    let (px, py, pw, ph) = music_platform::rect_to_points(&rect, target_dpi);
    let icon_pixels = music_platform::load_icon_pixels(include_bytes!("../assets/icon.ico"))
        .expect("embedded application icon must be a 32-bit ICO");
    let icon = egui::IconData {
        rgba: icon_pixels.rgba,
        width: icon_pixels.width,
        height: icon_pixels.height,
    };
    let mut viewport = egui::ViewportBuilder::default()
        .with_position(egui::pos2(px, py))
        .with_inner_size(egui::vec2(pw, ph))
        // ui.md §2 defines 720×480 in logical points; winit applies the
        // monitor's scale factor, so the physical minimum follows the DPI.
        .with_min_inner_size(egui::vec2(
            music_platform::MIN_WINDOW_POINTS_W as f32,
            music_platform::MIN_WINDOW_POINTS_H as f32,
        ))
        .with_title(crate::APP_NAME)
        .with_icon(icon)
        .with_visible(true);
    if state.maximized && config.window_pos.is_none() {
        viewport = viewport.with_maximized(true);
    }
    let window = WindowState {
        x: rect.x,
        y: rect.y,
        w: rect.w.max(1) as u32,
        h: rect.h.max(1) as u32,
        dpi: target_dpi,
    };
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    let mut host = Host::new(built, window, state.maximized);
    if read_only {
        warn!("running read-only: no data directory is writable");
    }
    eframe::run_native(
        crate::APP_NAME,
        options,
        Box::new(move |cc| {
            host.install(cc);
            Ok(Box::new(host))
        }),
    )
}

/// Wait for a second instance to signal us and bring the window to the front.
///
/// `SetForegroundWindow` is only attempted from this (the window's own) process
/// after the user launched a second copy; if Windows refuses, the taskbar
/// button flashes instead (decisions.md T18).
fn spawn_activate_listener(data_dir: &std::path::Path) {
    let Some(listener) = music_platform::ActivateListener::new(data_dir) else {
        return;
    };
    let pid = std::process::id();
    let spawned = std::thread::Builder::new()
        .name("activate".to_owned())
        .spawn(move || loop {
            if listener.wait(1000) {
                if let Some(hwnd) = music_platform::main_window_for_pid(pid) {
                    music_platform::bring_to_front(hwnd);
                }
            }
        });
    if let Err(err) = spawned {
        warn!(%err, "could not spawn the activate listener");
    }
}

/// Ensure the single-instance mutex is held for the lifetime of the process.
pub fn acquire_instance(config: &AppConfig, data_dir: &std::path::Path) -> Option<SingleInstance> {
    if config.no_single_instance {
        return None;
    }
    match music_platform::acquire(data_dir) {
        music_platform::AcquireResult::Acquired(guard) => Some(guard),
        music_platform::AcquireResult::AlreadyRunning(info) => {
            info!(pid = info.pid, "another instance is running; activating it");
            // The event works even when the first instance cannot observe the
            // posted WM_APP_ACTIVATE; keep the post as a cheap fallback.
            music_platform::signal_activate(data_dir);
            music_platform::activate_raw(info.hwnd);
            std::process::exit(0);
        }
    }
}

/// A [`Command`] is either executed by the playback thread or by the backend.
///
/// The `Command` enum is shared, but library mutations (`RemoveFolder`,
/// `RescanAll`, ...) must never be posted to the playback channel: the playback
/// thread does not own the library, and silently dropping them left the
/// toolbar's "rescan"/"remove folder" buttons dead (found in T09 review).
#[derive(Debug)]
enum Routed {
    Playback(Command),
    Library(HostRequest),
}

fn route(command: Command) -> Vec<Routed> {
    match command {
        Command::ImportFolders(paths) => paths
            .into_iter()
            .map(|path| Routed::Library(HostRequest::AddFolder(path)))
            .collect(),
        Command::RemoveFolder(id) => vec![Routed::Library(HostRequest::RemoveFolder(id))],
        Command::RescanAll => vec![Routed::Library(HostRequest::RescanAll)],
        Command::CleanMissing => vec![Routed::Library(HostRequest::CleanMissing)],
        other => vec![Routed::Playback(other)],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn library_commands_are_routed_to_the_backend_not_the_player() {
        let delete = Command::DeleteTrack {
            id: music_core::TrackId("song".to_owned()),
        };
        assert!(matches!(
            route(delete.clone()).as_slice(),
            [Routed::Playback(Command::DeleteTrack { .. })]
        ));
        assert!(matches!(
            route(Command::RescanAll).as_slice(),
            [Routed::Library(HostRequest::RescanAll)]
        ));
        assert!(matches!(
            route(Command::CleanMissing).as_slice(),
            [Routed::Library(HostRequest::CleanMissing)]
        ));

        let update = Command::UpdateTrackTags {
            id: music_core::TrackId("song".to_owned()),
            title: "新标题".to_owned(),
            artist: "新艺术家".to_owned(),
        };
        assert!(matches!(
            route(update).as_slice(),
            [Routed::Playback(Command::UpdateTrackTags { .. })]
        ));

        let folder = music_core::FolderId(r"c:\music".to_owned());
        match route(Command::RemoveFolder(folder.clone())).as_slice() {
            [Routed::Library(HostRequest::RemoveFolder(got))] => assert_eq!(got, &folder),
            other => panic!("wrong route: {other:?}"),
        }

        match route(Command::ImportFolders(vec![
            std::path::PathBuf::from("C:/a"),
            std::path::PathBuf::from("C:/b"),
        ]))
        .as_slice()
        {
            [Routed::Library(HostRequest::AddFolder(a)), Routed::Library(HostRequest::AddFolder(b))] =>
            {
                assert_eq!(a, &std::path::PathBuf::from("C:/a"));
                assert_eq!(b, &std::path::PathBuf::from("C:/b"));
            }
            other => panic!("wrong route: {other:?}"),
        }

        assert!(
            matches!(
                route(Command::Play).as_slice(),
                [Routed::Playback(Command::Play)]
            ),
            "playback commands still reach the playback thread"
        );
        assert!(
            matches!(
                route(Command::Shutdown).as_slice(),
                [Routed::Playback(Command::Shutdown)]
            ),
            "shutdown belongs to the playback thread"
        );
    }

    #[test]
    fn dropped_files_are_filtered_to_directories() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join("a.mp3");
        std::fs::write(&file, b"x").expect("file");
        #[derive(Debug)]
        struct Drop(std::path::PathBuf);
        impl egui::DroppedFile for Drop {
            fn path(&self) -> &std::path::Path {
                &self.0
            }
            fn bytes(&self) -> Result<Vec<u8>, String> {
                Ok(Vec::new())
            }
        }
        let files: Vec<egui::DroppedFileHandle> = vec![
            std::sync::Arc::new(Drop(dir.path().to_path_buf())),
            std::sync::Arc::new(Drop(file)),
        ];
        let folders = dropped_folders(&files);
        assert_eq!(folders.len(), 1);
        assert_eq!(folders[0], dir.path());
    }
}
