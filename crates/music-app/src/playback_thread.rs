//! Playback thread: owns [`PlayerCore`] and the real [`Transport`], drains
//! [`Command`]s, pumps the decoder and publishes position/state snapshots
//! (architecture.md §7).
//!
//! Shutdown is deliberately non-blocking on the event side: [`PlaybackEvent`]s
//! go through a bounded(256) channel with `try_send`, and only critical events
//! (`TrackFailed`, `State(Error)`, a lost/closed device) are kept for a later
//! retry. The UI drains every frame, so drops only happen when nobody is
//! listening — which is exactly when the thread must still honour `Shutdown`
//! within the one-second budget.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crossbeam_channel::{bounded, unbounded, Receiver, RecvTimeoutError, Sender, TrySendError};

use music_core::model::{AudioEvent, PlaybackState, PlayerState};
use music_core::{Command, PlaybackEvent, PlayerCore, Transport};

/// `PlaybackEvent` channel capacity (architecture.md §7).
pub const EVENT_CAPACITY: usize = 256;

/// The loop waits at most this long for a command; a command wakes it earlier.
pub const LOOP_PAUSE: Duration = Duration::from_millis(5);

/// Upper bound on critical events retried after a full channel.
const DEFERRED_LIMIT: usize = 64;

/// Handles owned by the UI side of the playback thread.
pub struct PlaybackHandle {
    /// Commands into the player; unbounded so `send` never blocks the UI.
    pub cmds: Sender<Command>,
    /// Events out of the player; the UI drains this every frame.
    pub events: Receiver<PlaybackEvent>,
    /// Played milliseconds, overwritten by the playback thread.
    pub position: Arc<AtomicU64>,
    /// Queue/volume snapshot; `state` is not part of `PlayerState`, it arrives
    /// as [`PlaybackEvent::State`].
    pub state: Arc<RwLock<PlayerState>>,
    /// Thread handle; `shutdown` joins it with a timeout.
    pub join: JoinHandle<()>,
    done: Receiver<()>,
}

impl PlaybackHandle {
    /// Non-blocking enqueue; `false` means the playback thread already exited.
    pub fn send(&self, command: Command) -> bool {
        self.cmds.send(command).is_ok()
    }

    /// Current position in milliseconds (relaxed; a UI hint only).
    pub fn position_ms(&self) -> u64 {
        self.position.load(Ordering::Relaxed)
    }

    /// Send `Shutdown`, join within `timeout`, and report whether it finished.
    ///
    /// A timeout detaches the thread (the caller then exits the process, per
    /// architecture.md §7 step 4).
    pub fn shutdown(self, timeout: Duration) -> bool {
        let PlaybackHandle {
            cmds, done, join, ..
        } = self;
        let _ = cmds.send(Command::Shutdown);
        match done.recv_timeout(timeout) {
            Ok(()) => join.join().is_ok(),
            Err(RecvTimeoutError::Disconnected) => join.join().is_ok(),
            Err(RecvTimeoutError::Timeout) => false,
        }
    }
}

/// Start the playback thread. `core` must already be restored (queue/volume).
///
/// The transport is built *on the playback thread*: opening WASAPI calls
/// `CoInitializeEx(COINIT_MULTITHREADED)` and keeps the thread in the MTA for
/// its lifetime. Doing that on the UI thread makes winit's OLE drag-and-drop
/// `OleInitialize` fail with `RPC_E_CHANGED_MODE` before the window exists.
pub fn spawn(
    core: PlayerCore,
    make_transport: impl FnOnce() -> Box<dyn Transport> + Send + 'static,
) -> PlaybackHandle {
    let initial = snapshot(&core);
    let state = Arc::new(RwLock::new(initial.clone()));
    let position = Arc::new(AtomicU64::new(initial.position_ms));
    let (cmds, cmd_rx) = unbounded();
    let (events, event_rx) = bounded(EVENT_CAPACITY);
    let (done_tx, done_rx) = bounded(1);

    let thread_state = Arc::clone(&state);
    let thread_position = Arc::clone(&position);
    let join = thread::Builder::new()
        .name("playback".to_owned())
        .spawn(move || {
            let transport = make_transport();
            run(
                core,
                transport,
                cmd_rx,
                events,
                thread_position,
                thread_state,
            );
            let _ = done_tx.send(());
        })
        .expect("spawn playback thread");

    PlaybackHandle {
        cmds,
        events: event_rx,
        position,
        state,
        join,
        done: done_rx,
    }
}

fn run(
    mut core: PlayerCore,
    mut transport: Box<dyn Transport>,
    cmds: Receiver<Command>,
    events: Sender<PlaybackEvent>,
    position: Arc<AtomicU64>,
    state: Arc<RwLock<PlayerState>>,
) {
    let mut deferred: VecDeque<PlaybackEvent> = VecDeque::new();
    let mut last_state = snapshot(&core);

    loop {
        let first = match cmds.recv_timeout(LOOP_PAUSE) {
            Ok(command) => Some(command),
            Err(RecvTimeoutError::Timeout) => None,
            // The UI dropped the handle without calling shutdown: stop cleanly.
            Err(RecvTimeoutError::Disconnected) => Some(Command::Shutdown),
        };
        let mut batch: Vec<Command> = first.into_iter().collect();
        while let Ok(command) = cmds.try_recv() {
            batch.push(command);
        }
        let batch = coalesce_commands(batch);

        let mut stop = false;
        for command in batch {
            let shutdown = matches!(command, Command::Shutdown);
            let emitted = core.apply(command, transport.as_mut());
            // Publish before forwarding: `sync_player` reads the snapshot when
            // it handles QueueChanged, so it must already see the new queue.
            // Some commands only change the snapshot; this locks only when
            // something changed.
            publish_state(&core, &state, &mut last_state);
            forward(emitted, &events, &mut deferred);
            if shutdown {
                stop = true;
                break;
            }
        }
        if core.is_cancelled() {
            stop = true;
        }

        if stop {
            // §7 step 3: flush the queue, stop the sink, drop the transport.
            transport.flush().ok();
            transport.stop();
            position.store(0, Ordering::Relaxed);
            publish_state(&core, &state, &mut last_state);
            flush_deferred(&events, &mut deferred);
            break;
        }

        if core.state() == PlaybackState::Playing {
            let emitted = core.pump(Instant::now(), transport.as_mut());
            let force = !emitted.is_empty();
            forward(emitted, &events, &mut deferred);
            if force {
                publish_state(&core, &state, &mut last_state);
            }
        }

        let millis = u64::try_from(core.position().as_millis()).unwrap_or(u64::MAX);
        position.store(millis, Ordering::Relaxed);
        flush_deferred(&events, &mut deferred);
    }
}

/// Keep only the last of consecutive `Seek`s; every other command keeps its
/// order relative to the surviving seek (architecture.md §7).
fn coalesce_commands(commands: Vec<Command>) -> Vec<Command> {
    let mut out: Vec<Command> = Vec::with_capacity(commands.len());
    for command in commands {
        let consecutive_seek =
            matches!(command, Command::Seek(_)) && matches!(out.last(), Some(Command::Seek(_)));
        if consecutive_seek {
            if let Some(last) = out.last_mut() {
                *last = command;
            }
        } else {
            out.push(command);
        }
    }
    out
}

fn snapshot(core: &PlayerCore) -> PlayerState {
    PlayerState {
        queue: core.queue().items().to_vec(),
        current: core.queue().current_index(),
        repeat: core.queue().repeat(),
        shuffle: core.queue().shuffle(),
        volume: core.volume(),
        muted: core.muted(),
        position_ms: u64::try_from(core.position().as_millis()).unwrap_or(u64::MAX),
    }
}

fn publish_state(core: &PlayerCore, state: &RwLock<PlayerState>, last: &mut PlayerState) {
    let next = snapshot(core);
    if *last == next {
        return;
    }
    *last = next.clone();
    *state.write().unwrap_or_else(|poison| poison.into_inner()) = next;
}

fn forward(
    emitted: Vec<PlaybackEvent>,
    tx: &Sender<PlaybackEvent>,
    deferred: &mut VecDeque<PlaybackEvent>,
) {
    for event in emitted {
        if !try_send(event.clone(), tx) && is_critical(&event) && deferred.len() < DEFERRED_LIMIT {
            deferred.push_back(event);
        }
    }
}

fn try_send(event: PlaybackEvent, tx: &Sender<PlaybackEvent>) -> bool {
    match tx.try_send(event) {
        Ok(()) => true,
        // Nobody is listening any more; do not accumulate forever.
        Err(TrySendError::Disconnected(_)) => true,
        Err(TrySendError::Full(_)) => false,
    }
}

fn flush_deferred(tx: &Sender<PlaybackEvent>, deferred: &mut VecDeque<PlaybackEvent>) {
    while let Some(event) = deferred.front() {
        if !try_send(event.clone(), tx) {
            break;
        }
        deferred.pop_front();
    }
}

fn is_critical(event: &PlaybackEvent) -> bool {
    matches!(
        event,
        PlaybackEvent::TrackFailed { .. }
            | PlaybackEvent::TrackDeleted { .. }
            | PlaybackEvent::TrackTagsReady { .. }
            | PlaybackEvent::State(PlaybackState::Error)
            | PlaybackEvent::Audio(AudioEvent::DeviceInvalidated)
            | PlaybackEvent::Audio(AudioEvent::Closed)
    )
}

#[cfg(test)]
mod tests;
