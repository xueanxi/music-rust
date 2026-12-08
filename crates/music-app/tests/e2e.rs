//! Process-level E2E tests (docs/testing.md §4).
//!
//! Each test launches the real `music-rust.exe` with an isolated data dir and
//! `MUSIC_WINDOW_POS=-3000,0`, so no window can reach a monitor (AGENTS.md).
//! They drive the app through files (`library.json` in, `E2eSnapshot` and
//! `state.json` out) and close it with `WM_CLOSE` — never with synthetic input.

#![windows_subsystem = "windows"]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use music_core::{normalize_id, E2eSnapshot};

const TIMEOUT: Duration = Duration::from_secs(20);

/// The app allows one instance per user via a global mutex, so process-level
/// tests must not overlap when libtest runs them in parallel (the default
/// `cargo test --workspace`). `-E2E` also passes `--test-threads=1`.
static E2E_LOCK: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    E2E_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

struct Instance {
    child: Child,
    dir: PathBuf,
    dump: PathBuf,
}

impl Instance {
    fn data(&self) -> PathBuf {
        self.dir.join("data")
    }

    fn snapshot(&self) -> Option<E2eSnapshot> {
        let bytes = fs::read(&self.dump).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    fn wait_for(&mut self, what: &str, pred: impl Fn(&E2eSnapshot) -> bool) -> E2eSnapshot {
        let start = Instant::now();
        while start.elapsed() < TIMEOUT {
            if let Some(snapshot) = self.snapshot() {
                if pred(&snapshot) {
                    return snapshot;
                }
            }
            if let Ok(Some(status)) = self.child.try_wait() {
                panic!("{what}: process exited early with {status}");
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let last = self
            .snapshot()
            .map(|snapshot| {
                format!(
                    "state={:?} pos={} rows={} current={:?} queue={} scan={:?} rect={:?} msg={:?}",
                    snapshot.state,
                    snapshot.position_ms,
                    snapshot.row_count,
                    snapshot.current,
                    snapshot.queue.len(),
                    snapshot.scan,
                    snapshot.window_rect,
                    snapshot.message
                )
            })
            .unwrap_or_else(|| "no snapshot".to_owned());
        let log = fs::read_to_string(self.data().join("music-rust.log")).unwrap_or_default();
        let tail: String = log.lines().rev().take(25).collect::<Vec<_>>().join(" | ");
        panic!("{what}: timed out after {TIMEOUT:?}; last: {last}; log: {tail}");
    }

    fn close(mut self) -> std::process::ExitStatus {
        let start = Instant::now();
        let info = loop {
            if let Some(info) = music_platform::read_instance(&self.data()) {
                break info;
            }
            assert!(start.elapsed() < TIMEOUT, "instance.json never appeared");
            std::thread::sleep(Duration::from_millis(20));
        };
        assert!(
            music_platform::request_close_raw(info.hwnd),
            "could not post WM_CLOSE"
        );
        let start = Instant::now();
        loop {
            match self.child.try_wait() {
                Ok(Some(status)) => return status,
                Ok(None) if start.elapsed() < TIMEOUT => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Ok(None) => {
                    let _ = self.child.kill();
                    panic!("close: process did not exit within {TIMEOUT:?}");
                }
                Err(err) => panic!("close: {err}"),
            }
        }
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repo root")
}

fn fixtures() -> PathBuf {
    repo_root().join("tests/fixtures/lib")
}

/// Fresh temp dir with `lib/` fixtures and a pre-seeded library pointing at it.
fn seeded(name: &str) -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().expect("tempdir");
    let dir = temp.path().join(name);
    let lib = dir.join("lib");
    let data = dir.join("data");
    fs::create_dir_all(&lib).expect("lib");
    fs::create_dir_all(&data).expect("data");
    for entry in fs::read_dir(fixtures()).expect("fixtures") {
        let entry = entry.expect("entry");
        fs::copy(entry.path(), lib.join(entry.file_name())).expect("copy fixture");
    }
    fs::write(
        data.join("library.json"),
        library_json(&[lib.to_string_lossy().as_ref()]),
    )
    .expect("library.json");
    (temp, dir)
}

fn library_json(folders: &[&str]) -> Vec<u8> {
    let folders: Vec<serde_json::Value> = folders
        .iter()
        .map(|path| {
            serde_json::json!({
                "id": normalize_id(Path::new(path)).0,
                "path": path,
                "unavailable": false,
            })
        })
        .collect();
    serde_json::to_vec(&serde_json::json!({
        "version": 1,
        "folders": folders,
        "tracks": [],
        "favorites": [],
    }))
    .expect("json")
}

fn spawn(dir: &Path) -> Instance {
    spawn_with(dir, &[])
}

fn spawn_with(dir: &Path, extra: &[(&str, &str)]) -> Instance {
    let dump = dir.join("snap.json");
    let _ = fs::remove_file(&dump);
    let mut command = Command::new(env!("CARGO_BIN_EXE_music-rust"));
    command
        .env("MUSIC_DATA_DIR", dir.join("data"))
        .env("MUSIC_AUDIO", "null")
        .env("MUSIC_WINDOW_POS", "-3000,0")
        .env("MUSIC_E2E_DUMP", &dump)
        .env("MUSIC_LOG", "warn")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for (key, value) in extra {
        command.env(key, value);
    }
    let child = command.spawn().expect("spawn music-rust");
    Instance {
        child,
        dir: dir.to_path_buf(),
        dump,
    }
}

fn scan_done(snapshot: &E2eSnapshot) -> bool {
    !snapshot.scan.scanning && snapshot.last_scan_ms.is_some() && snapshot.scan.done > 0
}

#[test]
fn scan_imports_fixtures_and_persists_durations() {
    let _serial = serial();
    let (_temp, dir) = seeded("scan");
    let mut app = spawn(&dir);

    let snapshot = app.wait_for("scan", |snapshot| {
        scan_done(snapshot) && snapshot.row_count == 13 && snapshot.window_rect[2] < 0
    });
    assert!(snapshot.window_rect[2] <= 0, "window on a visible monitor");
    for row in &snapshot.rows {
        if row.title != "12-bad-id3" && row.title != "13-garbage" {
            assert_ne!(row.duration_text, "--:--", "no duration for {}", row.title);
        }
    }

    // The snapshot is not enough: the library file must carry the durations.
    let status = app.close();
    assert!(status.success(), "exit status {status}");
    let library: music_core::LibraryFile =
        serde_json::from_slice(&fs::read(dir.join("data/library.json")).expect("library"))
            .expect("json");
    assert_eq!(library.tracks.len(), 13);
    for track in &library.tracks {
        let unreadable = track.problem.is_some() || track.title == "13-garbage";
        if !unreadable {
            assert!(
                track.duration_ms.is_some(),
                "no duration for {}",
                track.title
            );
        }
    }
}

#[test]
fn autoplay_starts_the_requested_row() {
    let _serial = serial();
    // A single, long track: the 0.52 s fixtures advance to the next row before
    // the 100 ms snapshot can observe the first one.
    let temp = tempfile::tempdir().expect("tempdir");
    let dir = temp.path().join("autoplay");
    fs::create_dir_all(dir.join("data")).expect("data");
    let long = repo_root().join("raw/test2.mp3");
    if !long.exists() {
        eprintln!("skipping: raw/test2.mp3 is not present");
        return;
    }
    let path = long.to_string_lossy().into_owned();
    let track = serde_json::json!({
        "id": normalize_id(&long).0,
        "path": path,
        "title": "长曲",
        "artist": "测试",
        "album": "测试",
        "duration_ms": 262_743,
        "problem": null,
        "added_seq": 1,
    });
    fs::write(
        dir.join("data/library.json"),
        serde_json::to_vec(&serde_json::json!({
            "version": 1,
            "folders": [],
            "tracks": [track],
            "favorites": [],
        }))
        .expect("json"),
    )
    .expect("library");

    let mut app = spawn_with(&dir, &[("MUSIC_E2E_AUTOPLAY", "1")]);
    let snapshot = app.wait_for("autoplay", |snapshot| {
        snapshot.state == music_core::PlaybackState::Playing
            && snapshot.position_ms > 100
            && snapshot.current == Some(0)
    });
    assert_eq!(snapshot.queue.len(), 1);
    assert!(snapshot.duration_ms.unwrap_or(0) > 200_000);
    let status = app.close();
    assert!(status.success(), "exit status {status}");
}

/// A 2 s stereo PCM16 WAV tone, written without any external fixture.
fn write_wav_tone(path: &Path, rate: u32, seconds: u32) {
    let frames = rate * seconds;
    let mut data = Vec::with_capacity(frames as usize * 4);
    for frame in 0..frames {
        let phase = (frame as f32 * 440.0 / rate as f32).fract();
        let sample = ((phase * 2.0 - 1.0) * 0.4 * f32::from(i16::MAX)) as i16;
        for _ in 0..2 {
            data.extend_from_slice(&sample.to_le_bytes());
        }
    }
    let mut fmt = Vec::new();
    fmt.extend_from_slice(&1u16.to_le_bytes()); // PCM
    fmt.extend_from_slice(&2u16.to_le_bytes()); // stereo
    fmt.extend_from_slice(&rate.to_le_bytes());
    fmt.extend_from_slice(&(rate * 4).to_le_bytes());
    fmt.extend_from_slice(&4u16.to_le_bytes());
    fmt.extend_from_slice(&16u16.to_le_bytes());

    let mut wave = b"WAVE".to_vec();
    for (id, body) in [(b"fmt ", &fmt), (b"data", &data)] {
        wave.extend_from_slice(id);
        wave.extend_from_slice(&(body.len() as u32).to_le_bytes());
        wave.extend_from_slice(body);
    }
    let mut out = b"RIFF".to_vec();
    out.extend_from_slice(&(wave.len() as u32).to_le_bytes());
    out.extend_from_slice(&wave);
    fs::write(path, out).expect("write wav");
}

#[test]
fn wav_files_scan_play_and_persist_their_duration() {
    let _serial = serial();
    let temp = tempfile::tempdir().expect("tempdir");
    let dir = temp.path().join("wavlib");
    let lib = dir.join("lib");
    fs::create_dir_all(&lib).expect("lib");
    fs::create_dir_all(dir.join("data")).expect("data");
    write_wav_tone(&lib.join("tone.wav"), 44_100, 2);
    fs::write(
        dir.join("data/library.json"),
        library_json(&[lib.to_string_lossy().as_ref()]),
    )
    .expect("library");

    let mut app = spawn_with(&dir, &[("MUSIC_E2E_AUTOPLAY", "1")]);
    let snapshot = app.wait_for("wav scan + play", |snapshot| {
        snapshot.row_count == 1
            && snapshot.state == music_core::PlaybackState::Playing
            && snapshot.position_ms > 200
            && snapshot.current == Some(0)
    });
    assert_eq!(snapshot.queue.len(), 1);
    assert_eq!(snapshot.rows[0].title, "tone");
    assert_eq!(snapshot.rows[0].duration_text, "0:02");
    let duration = snapshot.duration_ms.expect("duration");
    assert!(
        (1_900..=2_100).contains(&duration),
        "wav duration was {duration} ms"
    );
    assert!(snapshot.window_rect[2] <= 0, "window on a visible monitor");

    let status = app.close();
    assert!(status.success(), "exit status {status}");
    let library: music_core::LibraryFile =
        serde_json::from_slice(&fs::read(dir.join("data/library.json")).expect("library"))
            .expect("json");
    assert_eq!(library.tracks.len(), 1);
    assert!(library.tracks[0].problem.is_none());
    let persisted = library.tracks[0].duration_ms.expect("persisted duration");
    assert!((1_900..=2_100).contains(&persisted), "{persisted} ms");
}

#[test]
fn wma_files_scan_play_and_persist_their_duration() {
    let _serial = serial();
    let temp = tempfile::tempdir().expect("tempdir");
    let dir = temp.path().join("wmalib");
    let lib = dir.join("lib");
    fs::create_dir_all(&lib).expect("lib");
    fs::create_dir_all(dir.join("data")).expect("data");
    fs::copy(
        repo_root().join("tests/fixtures/wma/tone.wma"),
        lib.join("tone.wma"),
    )
    .expect("copy wma fixture");
    fs::write(
        dir.join("data/library.json"),
        library_json(&[lib.to_string_lossy().as_ref()]),
    )
    .expect("library");

    let mut app = spawn_with(&dir, &[("MUSIC_E2E_AUTOPLAY", "1")]);
    let snapshot = app.wait_for("wma scan + play", |snapshot| {
        snapshot.row_count == 1
            && snapshot.state == music_core::PlaybackState::Playing
            && snapshot.position_ms > 200
            && snapshot.current == Some(0)
    });
    assert_eq!(snapshot.queue.len(), 1);
    assert_eq!(snapshot.rows[0].title, "tone");
    assert_eq!(snapshot.rows[0].duration_text, "0:03");
    let duration = snapshot.duration_ms.expect("duration");
    assert!(
        (2_900..=3_200).contains(&duration),
        "wma duration was {duration} ms"
    );
    assert!(snapshot.window_rect[2] <= 0, "window on a visible monitor");

    let status = app.close();
    assert!(status.success(), "exit status {status}");
    let library: music_core::LibraryFile =
        serde_json::from_slice(&fs::read(dir.join("data/library.json")).expect("library"))
            .expect("json");
    assert_eq!(library.tracks.len(), 1);
    assert!(library.tracks[0].problem.is_none());
    let persisted = library.tracks[0].duration_ms.expect("persisted duration");
    assert!((2_900..=3_200).contains(&persisted), "{persisted} ms");
}

#[test]
fn second_instance_exits_and_leaves_the_first_running() {
    let _serial = serial();
    let (_temp, dir) = seeded("single");
    let mut first = spawn(&dir);
    first.wait_for("first scan", scan_done);

    let start = Instant::now();
    let status = Command::new(env!("CARGO_BIN_EXE_music-rust"))
        .env("MUSIC_DATA_DIR", dir.join("data"))
        .env("MUSIC_AUDIO", "null")
        .env("MUSIC_WINDOW_POS", "-3000,0")
        .env("MUSIC_LOG", "warn")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("second instance");
    assert!(status.success(), "second instance status {status}");
    assert!(start.elapsed() < Duration::from_secs(10));
    assert!(first.snapshot().is_some(), "first instance stopped");
    let status = first.close();
    assert!(status.success(), "first instance status {status}");
}

#[test]
fn missing_folder_is_reported_but_the_app_stays_usable() {
    let _serial = serial();
    let temp = tempfile::tempdir().expect("tempdir");
    let dir = temp.path().join("missing");
    fs::create_dir_all(dir.join("data")).expect("data");
    let missing = dir.join("gone");
    fs::write(
        dir.join("data/library.json"),
        library_json(&[missing.to_string_lossy().as_ref()]),
    )
    .expect("library");

    let mut app = spawn(&dir);
    let snapshot = app.wait_for("missing folder", |snapshot| {
        !snapshot.scan.scanning && snapshot.scan.failed_folders == 1 && snapshot.window_rect[2] < 0
    });
    assert_eq!(snapshot.row_count, 0);
    let message = snapshot.message.unwrap_or_default();
    assert!(message.contains("文件夹无法访问"), "message: {message}");
    let status = app.close();
    assert!(status.success(), "exit status {status}");
    assert_eq!(app_count(&dir), 0);
}

/// A window moved/resized at runtime must reach `state.json` and be restored
/// by the next process.
///
/// Regression for the multi-monitor bug: the host read the window geometry once
/// at startup, so every later move/resize (including a drag to the other
/// monitor, which also changes the DPI) was lost and the next launch restored
/// the old screen at the old size. Everything here stays off-screen
/// (x = -3000, right edge = -1900).
#[test]
fn window_geometry_is_saved_and_restored_after_restart() {
    let _serial = serial();

    // This test process is DPI-unaware by default, and Windows virtualizes
    // `SetWindowPos`/`GetWindowRect` coordinates for an unaware caller even
    // when the window belongs to a Per-Monitor-V2 process (a -3000,1100x650
    // request landed at -3750,1375x813 on the 120-DPI machine). Match the app
    // so the numbers below are real physical pixels.
    let _ = music_platform::set_dpi_awareness();

    let (_temp, dir) = seeded("geometry");
    let mut app = spawn(&dir);

    let first = app.wait_for("window placed", |snapshot| {
        snapshot.window_rect[2] < 0 && snapshot.window_rect[3] > snapshot.window_rect[1]
    });
    assert!(first.window_rect[2] <= 0, "window on a visible monitor");

    let info = music_platform::read_instance(&dir.join("data")).expect("instance.json");
    assert!(
        music_platform::place_window_raw(
            info.hwnd,
            &music_platform::Rect::new(-3000, 0, 1100, 650)
        ),
        "could not move and resize the window"
    );
    let moved = app.wait_for("tracked rect", |snapshot| {
        snapshot.window_rect == [-3000, 0, -1900, 650]
    });
    assert!(moved.window_rect[2] <= 0, "window on a visible monitor");

    // Do not wait for the 2 s UI-state debounce: closing immediately after a
    // resize must still flush the geometry. The host used to post the final
    // UiState/Shutdown into the backend channel, but the backend is only
    // pumped by UI frames, so the close frame exited before either was read.
    let status = app.close();
    assert!(status.success(), "exit status {status}");

    let saved: music_core::StateFile = serde_json::from_slice(
        &fs::read(dir.join("data/state.json")).expect("state.json after close"),
    )
    .expect("state.json");
    assert_eq!((saved.window.w, saved.window.h), (1100, 650));
    assert_eq!((saved.window.x, saved.window.y), (-3000, 0));

    // Same data dir, new process. Keep it off-screen with MUSIC_WINDOW_POS;
    // `place_window` re-applies the saved outer rect on the first frame.
    let mut reopened = spawn(&dir);
    let restored = reopened.wait_for("restored window", |snapshot| {
        snapshot.window_rect[2] < 0
            && snapshot.window_rect[2] - snapshot.window_rect[0] == 1100
            && snapshot.window_rect[3] - snapshot.window_rect[1] == 650
    });
    assert_eq!(
        restored.window_rect,
        [-3000, 0, -1900, 650],
        "the restarted window did not restore the saved outer rect"
    );
    let status = reopened.close();
    assert!(status.success(), "restart exit status {status}");
}

#[test]
fn taskbar_icon_is_installed_without_window_activation() {
    let _serial = serial();
    let temp = tempfile::tempdir().expect("tempdir");
    let dir = temp.path().join("icon");
    fs::create_dir_all(dir.join("data")).expect("data");
    fs::write(dir.join("data/library.json"), library_json(&[])).expect("library.json");

    let mut app = spawn(&dir);
    let snapshot = app.wait_for("icon window", |snapshot| snapshot.window_rect[2] < 0);
    assert!(snapshot.window_rect[2] <= 0, "window on a visible monitor");

    let info = music_platform::read_instance(&dir.join("data")).expect("instance.json");
    let icons = music_platform::window_icons_raw(info.hwnd).expect("window icon query");
    assert_ne!(icons.big, 0, "taskbar (large) icon is missing: {icons:?}");
    assert_ne!(
        icons.small, 0,
        "title bar/Alt-Tab (small) icon is missing: {icons:?}"
    );
    assert_ne!(icons.class_big, 0, "large class icon is missing: {icons:?}");
    assert_ne!(
        icons.class_small, 0,
        "small class icon is missing: {icons:?}"
    );
    let expected = music_platform::load_icon_pixels(include_bytes!("../assets/icon.ico"))
        .expect("embedded application icon must decode");
    let actual = music_platform::icon_pixels_from_handle(icons.big)
        .expect("taskbar icon bitmap must be readable");
    assert_eq!(actual, expected, "taskbar is not showing the app icon");
    let exe_icon =
        music_platform::icon_pixels_from_file(Path::new(env!("CARGO_BIN_EXE_music-rust")), 32)
            .expect("music-rust.exe must embed the application icon");
    assert_eq!(
        exe_icon, expected,
        "the exe icon resource is not the application icon"
    );

    // eframe retries its own icon setter on later frames. Make sure that path
    // cannot replace the explicitly installed icon with the default/empty one.
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(
        music_platform::window_icons_raw(info.hwnd),
        Some(icons),
        "window icons changed after the first frames"
    );

    let status = app.close();
    assert!(status.success(), "exit status {status}");
}

/// `scan.failed_folders` reaching the snapshot is enough; this only proves the
/// helper stays honest if a future change starts writing tracks for a missing
/// folder.
fn app_count(dir: &Path) -> usize {
    fs::read(dir.join("data/library.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<music_core::LibraryFile>(&bytes).ok())
        .map(|library| library.tracks.len())
        .unwrap_or(0)
}
