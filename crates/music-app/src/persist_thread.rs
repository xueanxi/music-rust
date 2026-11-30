//! Debounced persistence thread (architecture.md §9, decisions.md T9).
//!
//! The UI only flips dirty bits through [`SaveRequest`]; this thread owns the
//! [`JsonRepo`] and does every file write. Library saves debounce for 500 ms,
//! state saves for 2 s; `Both` schedules both and never downgrades to one.
//! Shutdown and [`PersistHandle::flush`] write all pending files synchronously
//! before acknowledging.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crossbeam_channel::{bounded, select, unbounded, Receiver, Sender, TrySendError};

use music_core::model::{LibraryFile, StateFile};
use music_core::repo::JsonRepo;
use music_core::{AtomicWriter, LibraryRepo, RepoError, SaveRequest, StateRepo};

/// Library debounce (decisions.md T9).
pub const LIBRARY_DEBOUNCE: Duration = Duration::from_millis(500);
/// State debounce (decisions.md T9).
pub const STATE_DEBOUNCE: Duration = Duration::from_secs(2);
/// `SaveRequest` channel capacity (architecture.md §7).
pub const REQUEST_CAPACITY: usize = 64;
/// Upper bound for the synchronous flush/shutdown acknowledgement.
pub const FLUSH_TIMEOUT: Duration = Duration::from_secs(1);

/// The two JSON documents the thread writes, kept current by the UI.
#[derive(Clone, Debug)]
pub struct Persisted {
    pub library: LibraryFile,
    pub state: StateFile,
}

impl Persisted {
    pub fn new(library: LibraryFile, state: StateFile) -> Self {
        Self { library, state }
    }
}

/// UI-side handle. Dropping it performs a best-effort synchronous shutdown.
pub struct PersistHandle {
    /// Dirty-bit requests; `try_send` so the UI never blocks.
    pub requests: Sender<SaveRequest>,
    data: Arc<RwLock<Persisted>>,
    force_both: Arc<AtomicBool>,
    control: Sender<Control>,
    join: Option<JoinHandle<()>>,
}

enum Control {
    Flush(Sender<()>),
    Shutdown(Sender<()>),
}

#[derive(Default)]
struct Pending {
    library: Option<Instant>,
    state: Option<Instant>,
}

impl Pending {
    fn merge(&mut self, request: SaveRequest, now: Instant) {
        match request {
            SaveRequest::Library => self.library = Some(now + LIBRARY_DEBOUNCE),
            SaveRequest::State => self.state = Some(now + STATE_DEBOUNCE),
            SaveRequest::Both => {
                self.library = Some(now + LIBRARY_DEBOUNCE);
                self.state = Some(now + STATE_DEBOUNCE);
            }
        }
    }

    fn next_deadline(&self) -> Option<Instant> {
        match (self.library, self.state) {
            (Some(library), Some(state)) => Some(library.min(state)),
            (Some(deadline), None) | (None, Some(deadline)) => Some(deadline),
            (None, None) => None,
        }
    }
}

/// Spawn the persistence thread; the returned receiver reports write failures.
pub fn spawn<W>(repo: JsonRepo<W>, initial: Persisted) -> (PersistHandle, Receiver<RepoError>)
where
    W: AtomicWriter + Send + 'static,
{
    let data = Arc::new(RwLock::new(initial));
    let force_both = Arc::new(AtomicBool::new(false));
    let (requests, request_rx) = bounded(REQUEST_CAPACITY);
    let (control, control_rx) = unbounded();
    let (errors, error_rx) = unbounded();

    let thread_data = Arc::clone(&data);
    let thread_force = Arc::clone(&force_both);
    let join = thread::Builder::new()
        .name("persist".to_owned())
        .spawn(move || {
            run(
                repo,
                thread_data,
                thread_force,
                request_rx,
                control_rx,
                errors,
            );
        })
        .expect("spawn persist thread");

    (
        PersistHandle {
            requests,
            data,
            force_both,
            control,
            join: Some(join),
        },
        error_rx,
    )
}

impl PersistHandle {
    /// Shared latest documents; mutate under the lock, then call [`Self::request`].
    pub fn data(&self) -> &Arc<RwLock<Persisted>> {
        &self.data
    }

    /// Mark a document dirty. A full channel is coalesced into `Both` and still
    /// counts as accepted; `false` means the thread has already exited.
    pub fn request(&self, request: SaveRequest) -> bool {
        match self.requests.try_send(request) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) => {
                self.force_both.store(true, Ordering::SeqCst);
                true
            }
            Err(TrySendError::Disconnected(_)) => false,
        }
    }

    /// Write every pending document now and wait for the acknowledgement.
    pub fn flush(&self) -> bool {
        let (ack, done) = bounded(1);
        if self.control.send(Control::Flush(ack)).is_err() {
            return false;
        }
        done.recv_timeout(FLUSH_TIMEOUT).is_ok()
    }

    /// Flush pending writes, stop the thread, and join within `timeout`.
    pub fn shutdown(mut self, timeout: Duration) -> bool {
        self.stop(timeout)
    }

    fn stop(&mut self, timeout: Duration) -> bool {
        let Some(join) = self.join.take() else {
            return true;
        };
        let (ack, done) = bounded(1);
        if self.control.send(Control::Shutdown(ack)).is_err() {
            return join.join().is_ok();
        }
        if done.recv_timeout(timeout).is_err() {
            // Detach rather than blow the shutdown budget.
            return false;
        }
        join.join().is_ok()
    }
}

impl Drop for PersistHandle {
    fn drop(&mut self) {
        if self.join.is_some() {
            let _ = self.stop(FLUSH_TIMEOUT);
        }
    }
}

fn run<W>(
    repo: JsonRepo<W>,
    data: Arc<RwLock<Persisted>>,
    force_both: Arc<AtomicBool>,
    requests: Receiver<SaveRequest>,
    control: Receiver<Control>,
    errors: Sender<RepoError>,
) where
    W: AtomicWriter + Send + 'static,
{
    let mut pending = Pending::default();
    loop {
        let now = Instant::now();
        if force_both.swap(false, Ordering::SeqCst) {
            pending.merge(SaveRequest::Both, now);
        }
        while let Ok(request) = requests.try_recv() {
            pending.merge(request, now);
        }
        write_due(&repo, &data, &errors, &mut pending, now, false);

        let wait = pending
            .next_deadline()
            .map(|deadline| deadline.saturating_duration_since(Instant::now()))
            .unwrap_or(Duration::from_secs(1))
            .clamp(Duration::from_millis(1), Duration::from_millis(50));

        select! {
            recv(control) -> message => {
                match message {
                    Ok(Control::Flush(ack)) => {
                        while let Ok(request) = requests.try_recv() {
                            pending.merge(request, Instant::now());
                        }
                        write_due(&repo, &data, &errors, &mut pending, Instant::now(), true);
                        let _ = ack.send(());
                    }
                    Ok(Control::Shutdown(ack)) => {
                        while let Ok(request) = requests.try_recv() {
                            pending.merge(request, Instant::now());
                        }
                        write_due(&repo, &data, &errors, &mut pending, Instant::now(), true);
                        let _ = ack.send(());
                        return;
                    }
                    // The handle was dropped without shutdown; exit.
                    Err(_) => return,
                }
            }
            recv(requests) -> message => {
                if let Ok(request) = message {
                    pending.merge(request, Instant::now());
                }
            }
            default(wait) => {}
        }
    }
}

fn write_due<W>(
    repo: &JsonRepo<W>,
    data: &RwLock<Persisted>,
    errors: &Sender<RepoError>,
    pending: &mut Pending,
    now: Instant,
    force: bool,
) where
    W: AtomicWriter,
{
    let write_library = pending
        .library
        .is_some_and(|deadline| force || deadline <= now);
    if write_library {
        pending.library = None;
        let library = data
            .read()
            .unwrap_or_else(|poison| poison.into_inner())
            .library
            .clone();
        let started = std::time::Instant::now();
        if let Err(error) = LibraryRepo::save(repo, &library) {
            let _ = errors.send(error);
        } else {
            tracing::debug!(
                save_ms = started.elapsed().as_secs_f64() * 1000.0,
                kind = "library",
                "perf save"
            );
        }
    }

    let write_state = pending
        .state
        .is_some_and(|deadline| force || deadline <= now);
    if write_state {
        pending.state = None;
        let state = data
            .read()
            .unwrap_or_else(|poison| poison.into_inner())
            .state
            .clone();
        let started = std::time::Instant::now();
        if let Err(error) = StateRepo::save(repo, &state) {
            let _ = errors.send(error);
        } else {
            tracing::debug!(
                save_ms = started.elapsed().as_secs_f64() * 1000.0,
                kind = "state",
                "perf save"
            );
        }
    }
}

#[cfg(test)]
mod tests;
