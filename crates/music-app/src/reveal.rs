//! Reveal-in-Explorer runs on a worker thread.
//!
//! `SHOpenFolderAndSelectItems` is a synchronous shell call. On a cold shell or
//! a slow disk it can take seconds, and while it runs the calling thread sits in
//! a COM message pump. Calling it from `Host::ui` therefore froze the frame: the
//! context menu could not repaint or close and the window stopped answering
//! `WM_CLOSE` (see `docs/decisions.md` P28).
//!
//! [`Revealer`] hands the call to a short-lived worker thread and reports the
//! outcome through a channel. The UI thread only ever polls, so it stays
//! responsive even if the shell never returns.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::Arc;

/// The shell operation. `true` means Explorer accepted the request.
pub type Shell = Arc<dyn Fn(&Path) -> bool + Send + Sync>;

/// Runs one reveal at a time and never blocks the caller.
pub struct Revealer {
    shell: Shell,
    in_flight: Option<Receiver<(PathBuf, bool)>>,
}

impl Revealer {
    /// Uses the real `music_platform::reveal_in_explorer`.
    pub fn system() -> Self {
        Self::with_shell(Arc::new(|path: &Path| {
            music_platform::reveal_in_explorer(path)
        }))
    }

    /// Test seam: any shell callable can be injected.
    pub fn with_shell(shell: Shell) -> Self {
        Self {
            shell,
            in_flight: None,
        }
    }

    /// Starts one reveal. Returns `false` when a reveal is already running;
    /// the request is refused rather than queued so a stuck shell cannot pile
    /// up threads.
    pub fn request(&mut self, path: PathBuf) -> bool {
        if self.in_flight.is_some() {
            return false;
        }
        let (tx, rx) = mpsc::channel();
        let shell = Arc::clone(&self.shell);
        let spawned = std::thread::Builder::new()
            .name("reveal".to_owned())
            .spawn(move || {
                let ok = shell(&path);
                let _ = tx.send((path, ok));
            });
        match spawned {
            Ok(_) => {
                self.in_flight = Some(rx);
                true
            }
            Err(err) => {
                tracing::warn!(%err, "could not spawn the reveal worker");
                false
            }
        }
    }

    /// Non-blocking result of the last request, delivered exactly once.
    pub fn poll(&mut self) -> Option<(PathBuf, bool)> {
        let rx = self.in_flight.as_ref()?;
        match rx.try_recv() {
            Ok(result) => {
                self.in_flight = None;
                Some(result)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                self.in_flight = None;
                tracing::warn!("the reveal worker stopped without reporting a result");
                None
            }
        }
    }

    /// Whether a worker is still running.
    pub fn busy(&self) -> bool {
        self.in_flight.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    #[test]
    fn a_stuck_shell_never_blocks_the_caller() {
        let (release, blocked) = mpsc::channel::<()>();
        let blocked = Mutex::new(blocked);
        let mut revealer = Revealer::with_shell(Arc::new(move |_| {
            let _ = blocked.lock().unwrap().recv();
            true
        }));

        let started = Instant::now();
        // Run `request` on its own thread so a regression that blocks inside
        // the shell fails on a timeout instead of hanging CI.
        let (done_tx, done_rx) = mpsc::channel();
        let caller = std::thread::spawn(move || {
            let ok = revealer.request(PathBuf::from("C:/music/a.mp3"));
            done_tx.send((ok, started.elapsed())).unwrap();
            revealer
        });
        let (accepted, elapsed) = done_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("request blocked on the shell");
        assert!(accepted);
        assert!(
            elapsed < Duration::from_millis(500),
            "request blocked the caller for {elapsed:?}"
        );
        let mut revealer = caller.join().unwrap();

        assert!(revealer.busy());
        assert!(revealer.poll().is_none());
        // A second request while one is in flight is refused, not queued.
        assert!(!revealer.request(PathBuf::from("C:/music/b.mp3")));

        release.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(result) = revealer.poll() {
                assert_eq!(result, (PathBuf::from("C:/music/a.mp3"), true));
                break;
            }
            assert!(Instant::now() < deadline, "worker never reported back");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!revealer.busy());
    }

    #[test]
    fn a_failed_reveal_is_reported_once() {
        let mut revealer = Revealer::with_shell(Arc::new(|_| false));
        assert!(revealer.request(PathBuf::from("C:/music/missing.mp3")));
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(result) = revealer.poll() {
                assert_eq!(result, (PathBuf::from("C:/music/missing.mp3"), false));
                break;
            }
            assert!(Instant::now() < deadline, "worker never reported back");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            revealer.poll().is_none(),
            "a result must be delivered exactly once"
        );
    }

    /// The real shell call, on the real worker thread, for a path that cannot
    /// exist. Opens no window, so it is safe in CI, and it proves that
    /// `CoInitializeEx`/`ILCreateFromPathW` work off the UI thread.
    #[cfg(windows)]
    #[test]
    fn the_real_shell_runs_off_the_ui_thread() {
        let path = std::env::temp_dir().join("music-rust-does-not-exist-9f3a.mp3");
        let mut revealer = Revealer::system();
        assert!(revealer.request(path.clone()));
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some((reported, ok)) = revealer.poll() {
                assert_eq!(reported, path);
                assert!(!ok, "a missing file must not report success");
                break;
            }
            assert!(Instant::now() < deadline, "the worker never reported back");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
