//! eframe host: owns the [`App`], dispatches its commands/requests, keeps the
//! E2E snapshot fresh and performs the §7 shutdown protocol on window close.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use crossbeam_channel::Sender;
use eframe::CreationContext;
use music_core::AtomicWriter;
use music_core::{Command, WindowState};
use music_platform::{
    clear_instance, pick_folders, process_window_rect, set_app_user_model_id, InstanceInfo,
    SingleInstance, Win32Writer,
};
use tracing::{error, info, warn};

use crate::app::{App, UiRequest};
use crate::backend::HostRequest;
use crate::config::AppConfig;
use crate::playback_thread::PlaybackHandle;
use crate::wiring::{Built, E2E_INTERVAL};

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
    last_pushed: Option<(u32, u32, i32, i32)>,
    shutdown_done: bool,
    autoplay_done: bool,
    fonts_ready: bool,
    window_ready: bool,
    hwnd: usize,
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
            window_ready: false,
            hwnd: 0,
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
        if let Some(hwnd) = music_platform::find_window(self.pid, !e2e) {
            let _ = music_platform::apply_dark_titlebar(hwnd);
            if e2e {
                // Never let an automated run take focus from the user.
                let _ = music_platform::make_no_activate(hwnd);
                let _ = music_platform::show_no_activate(hwnd);
            }
            self.hwnd = hwnd.0 as usize;
            self.write_instance(self.hwnd);
            info!(hwnd = self.hwnd, "window ready");
            // Points vs physical pixels: reassert the exact saved geometry.
            let _ = music_platform::place_window(
                hwnd,
                &music_platform::Rect::new(
                    self.window.x,
                    self.window.y,
                    self.window.w as i32,
                    self.window.h as i32,
                ),
            );
            let rect = music_platform::window_rect(hwnd);
            if let Some(rect) = rect {
                self.window = WindowState {
                    x: rect.x,
                    y: rect.y,
                    w: rect.w.max(0) as u32,
                    h: rect.h.max(0) as u32,
                    dpi: music_platform::window_dpi(hwnd),
                };
                if self.config.e2e_dump.is_some() && rect.x + rect.w > 0 {
                    // AGENTS.md: automation must never touch a real screen.
                    error!(
                        rect = ?(rect.x, rect.y, rect.w, rect.h),
                        "E2E window is on a visible monitor; aborting"
                    );
                    std::process::exit(3);
                }
            }
            self.window_ready = true;
        }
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

    fn dispatch(&mut self) {
        let commands = self.app.take_commands();
        for command in commands {
            if let Some(playback) = &self.playback {
                let _ = playback.send(command.clone());
            }
        }
        for request in self.app.take_requests() {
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
            }
        }
    }

    /// Drag-and-drop import: every dropped directory becomes a folder, files
    /// are ignored (the spec adds folders, not single tracks).
    fn import_dropped(&self, ctx: &egui::Context) {
        let dropped = ctx.input(|input| input.raw.dropped_files.clone());
        for folder in dropped_folders(&dropped) {
            let _ = self.host_tx.send(HostRequest::AddFolder(folder));
        }
    }

    /// Push the UI-owned persistence fields at most every 2 s (state.json is
    /// debounced for 2 s anyway).
    fn push_ui_state(&mut self) {
        if self.last_push.elapsed() < Duration::from_secs(2) {
            return;
        }
        let key = (self.window.w, self.window.h, self.window.x, self.window.y);
        if self.last_pushed == Some(key) {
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
        if self.hwnd != 0 && rect[2] > rect[0] && rect[3] > rect[1] {
            self.window = WindowState {
                x: rect[0],
                y: rect[1],
                w: (rect[2] - rect[0]) as u32,
                h: (rect[3] - rect[1]) as u32,
                dpi: self.window.dpi,
            };
        }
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

        // Autoplay hook: start the requested row once the first scan is done.
        if let Some(row) = self.config.e2e_autoplay {
            if !self.autoplay_done && !snapshot.scan.scanning && snapshot.row_count > 0 {
                self.autoplay_done = true;
                let start = row.saturating_sub(1).min(snapshot.row_count - 1);
                let ids = self.app.visible_ids();
                info!(row, start, ids = ids.len(), "autoplay hook firing");
                if !ids.is_empty() {
                    if let Some(playback) = &self.playback {
                        let queued = playback.send(Command::SetQueue { items: ids, start });
                        let played = playback.send(Command::Play);
                        info!(queued, played, "autoplay commands sent");
                    }
                }
            }
        }
    }

    /// §7 shutdown: final save → playback join → scans join → instance cleanup.
    fn shutdown(&mut self) {
        if self.shutdown_done {
            return;
        }
        self.shutdown_done = true;
        info!("shutting down");

        let (ack_tx, ack_rx) = crossbeam_channel::bounded(1);
        let _ = self.host_tx.send(HostRequest::Shutdown(ack_tx));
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
        }
        let close = ui.ctx().input(|input| input.viewport().close_requested());
        if close && !self.shutdown_done {
            self.shutdown();
            self.final_snapshot();
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }

        self.install_window();
        self.app.ui(ui);
        self.import_dropped(ui.ctx());
        self.dispatch();
        self.push_ui_state();
        self.write_e2e();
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
    let state = built.state.clone();
    let read_only = built.read_only;
    let monitors = music_platform::MonitorList::enumerate();
    let rect = music_platform::restore_rect(&state, &monitors, config.window_pos);
    let scale = music_platform::dpi_to_scale(if state.window.dpi == 0 {
        96
    } else {
        state.window.dpi
    });
    let mut viewport = egui::ViewportBuilder::default()
        .with_position(egui::pos2(rect.x as f32 / scale, rect.y as f32 / scale))
        .with_inner_size(egui::vec2(rect.w as f32 / scale, rect.h as f32 / scale))
        .with_min_inner_size(egui::vec2(720.0 / scale, 480.0 / scale))
        .with_title("music-rust")
        .with_visible(config.e2e_dump.is_none());
    if state.maximized && config.window_pos.is_none() {
        viewport = viewport.with_maximized(true);
    }
    let window = WindowState {
        x: rect.x,
        y: rect.y,
        w: rect.w.max(1) as u32,
        h: rect.h.max(1) as u32,
        dpi: if state.window.dpi == 0 {
            96
        } else {
            state.window.dpi
        },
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
        "music-rust",
        options,
        Box::new(move |cc| {
            host.install(cc);
            Ok(Box::new(host))
        }),
    )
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
            music_platform::activate_raw(info.hwnd);
            std::process::exit(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
