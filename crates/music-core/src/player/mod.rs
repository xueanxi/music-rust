//! `PlayerCore`: command/state decisions against an injected transport
//! (architecture.md §6). No threads, no sleeping, no real time.

use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::library::Library;
use crate::message::{Command, PlaybackEvent};
use crate::model::{AudioChunk, AudioEvent, PlaybackState, PlayerState, TrackId, TrackProblem};
use crate::ports::Transport;
use crate::queue::{EofAction, Queue};
use crate::volume::effective_gain;

/// Frames per decoded chunk; the output queue holds about ten of these.
pub const CHUNK_FRAMES: usize = 2048;

/// Position notifications are throttled to this interval.
pub const POSITION_INTERVAL: Duration = Duration::from_millis(200);

/// Consecutive failures that stop playback with `PlaybackState::Error`.
pub const MAX_FAILED_STREAK: u32 = 3;

/// Pure playback state machine.
pub struct PlayerCore {
    state: PlaybackState,
    queue: Queue,
    current: Option<TrackId>,
    volume: u8,
    muted: bool,
    failed_streak: u32,
    position: Duration,
    duration: Option<Duration>,
    last_position_at: Option<Instant>,
    pending: Option<AudioChunk>,
    paths: HashMap<TrackId, String>,
    cancelled: bool,
}

impl PlayerCore {
    pub fn new(volume: u8, muted: bool) -> Self {
        Self {
            state: PlaybackState::Idle,
            queue: Queue::new(),
            current: None,
            volume: volume.min(crate::volume::MAX_VOLUME),
            muted,
            failed_streak: 0,
            position: Duration::ZERO,
            duration: None,
            last_position_at: None,
            pending: None,
            paths: HashMap::new(),
            cancelled: false,
        }
    }

    /// Rebuild the queue and volume from persisted state without playing.
    pub fn restore(&mut self, state: &PlayerState) {
        self.queue = Queue::from_state(
            state.queue.clone(),
            state.current,
            state.repeat,
            state.shuffle,
        );
        self.volume = state.volume.min(crate::volume::MAX_VOLUME);
        self.muted = state.muted;
        self.state = PlaybackState::Idle;
        self.current = self.queue.current_id().cloned();
        self.position = Duration::ZERO;
        self.duration = None;
        self.pending = None;
        self.last_position_at = None;
    }

    /// Give the player the original paths for ids that will be queued.
    pub fn register_track(&mut self, id: TrackId, path: impl Into<String>) {
        self.paths.insert(id, path.into());
    }

    pub fn register_library(&mut self, library: &Library) {
        for track in library.tracks.values() {
            self.register_track(track.id.clone(), track.path.clone());
        }
    }

    pub fn state(&self) -> PlaybackState {
        self.state
    }

    pub fn position(&self) -> Duration {
        self.position
    }

    pub fn duration(&self) -> Option<Duration> {
        self.duration
    }

    pub fn volume(&self) -> u8 {
        self.volume
    }

    pub fn muted(&self) -> bool {
        self.muted
    }

    pub fn current_id(&self) -> Option<&TrackId> {
        self.current.as_ref()
    }

    pub fn queue(&self) -> &Queue {
        &self.queue
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled
    }

    /// Apply one user command. Opening a stream happens here so `pump` stays a
    /// simple fill/poll loop.
    pub fn apply(&mut self, command: Command, transport: &mut dyn Transport) -> Vec<PlaybackEvent> {
        let mut events = Vec::new();
        if self.cancelled {
            return events;
        }
        match command {
            Command::SetQueue { items, start } => {
                self.queue.set_items(items, start);
                self.emit_queue(&mut events);
                self.start_current(transport, &mut events);
            }
            Command::Play => self.play(transport, &mut events),
            Command::Pause => {
                if self.state == PlaybackState::Playing {
                    self.position = transport.position();
                    transport.pause();
                    self.set_state(PlaybackState::Paused, &mut events);
                }
            }
            Command::Toggle => match self.state {
                PlaybackState::Playing => {
                    self.position = transport.position();
                    transport.pause();
                    self.set_state(PlaybackState::Paused, &mut events);
                }
                _ => self.play(transport, &mut events),
            },
            Command::Stop => self.stop(transport, &mut events),
            Command::Next => self.next(transport, &mut events),
            Command::Prev => self.prev(transport, &mut events),
            Command::Seek(to) => self.seek(to, transport, &mut events),
            Command::SetVolume(volume) => {
                let volume = volume.min(crate::volume::MAX_VOLUME);
                if volume != self.volume {
                    self.volume = volume;
                    transport.set_gain(effective_gain(self.volume, self.muted));
                    events.push(PlaybackEvent::VolumeChanged {
                        volume: self.volume,
                        muted: self.muted,
                    });
                }
            }
            Command::ToggleMute => {
                self.muted = !self.muted;
                transport.set_gain(effective_gain(self.volume, self.muted));
                events.push(PlaybackEvent::VolumeChanged {
                    volume: self.volume,
                    muted: self.muted,
                });
            }
            Command::SetRepeat(repeat) => {
                if self.queue.repeat() != repeat {
                    self.queue.set_repeat(repeat);
                    self.emit_mode(&mut events);
                }
            }
            Command::SetShuffle(shuffle) => {
                if self.queue.shuffle() != shuffle {
                    self.queue.set_shuffle(shuffle);
                    self.emit_mode(&mut events);
                }
            }
            Command::QueueMove { from, to } => {
                if self.queue.move_item(from, to) {
                    self.emit_queue(&mut events);
                }
            }
            Command::DeleteTrack { id } => {
                let was_current = self.current.as_ref() == Some(&id);
                let index = self.queue.items().iter().position(|item| item == &id);
                if was_current {
                    // Drop the decoder before the backend deletes the file:
                    // Windows refuses to unlink a file with an open handle.
                    transport.flush().ok();
                    transport.close();
                    self.pending = None;
                    self.position = Duration::ZERO;
                    self.last_position_at = None;
                    self.duration = None;
                }
                if let Some(index) = index {
                    self.queue.remove(index);
                    self.emit_queue(&mut events);
                }
                if was_current {
                    self.current = self.queue.current_id().cloned();
                    self.enter_idle(&mut events);
                }
                events.push(PlaybackEvent::TrackDeleted { id });
            }
            Command::UpdateTrackTags { id, title, artist } => {
                // Rewriting a tag moves the audio bytes, so the decoder must
                // not keep reading the file. Only the current track has an open
                // handle; other rows are safe to rewrite in place.
                if self.current.as_ref() == Some(&id) {
                    transport.flush().ok();
                    transport.close();
                    self.pending = None;
                    self.position = Duration::ZERO;
                    self.last_position_at = None;
                    self.duration = None;
                    self.enter_idle(&mut events);
                }
                events.push(PlaybackEvent::TrackTagsReady { id, title, artist });
            }
            Command::QueueRemove { index } => {
                let before = self.queue.current_id().cloned();
                if self.queue.remove(index).is_some() {
                    self.emit_queue(&mut events);
                    self.after_current_changed(before, transport, &mut events);
                }
            }
            Command::Shutdown => {
                self.cancelled = true;
                self.pending = None;
                self.position = Duration::ZERO;
                transport.flush().ok();
                self.set_state(PlaybackState::Idle, &mut events);
            }
            Command::ImportFolders(_)
            | Command::RemoveFolder(_)
            | Command::RescanAll
            | Command::CleanMissing => {}
        }
        events
    }

    /// One non-blocking playback tick: submit at most one chunk, handle Eof or a
    /// decode failure, drain sink events and emit a throttled position.
    pub fn pump(&mut self, now: Instant, transport: &mut dyn Transport) -> Vec<PlaybackEvent> {
        let mut events = Vec::new();
        if self.cancelled {
            return events;
        }
        if self.state == PlaybackState::Playing {
            self.position = transport.position();
            self.fill(transport, &mut events);
            if self.state == PlaybackState::Playing {
                self.maybe_position(now, &mut events);
            }
        }
        self.drain_events(transport, &mut events);
        events
    }

    fn play(&mut self, transport: &mut dyn Transport, events: &mut Vec<PlaybackEvent>) {
        match self.state {
            PlaybackState::Playing => {}
            PlaybackState::Paused => {
                transport.resume();
                self.last_position_at = None;
                self.set_state(PlaybackState::Playing, events);
            }
            _ => {
                self.failed_streak = 0;
                self.start_current(transport, events);
            }
        }
    }

    fn stop(&mut self, transport: &mut dyn Transport, events: &mut Vec<PlaybackEvent>) {
        self.pending = None;
        self.position = Duration::ZERO;
        self.last_position_at = None;
        transport.flush().ok();
        self.set_state(PlaybackState::Idle, events);
    }

    fn next(&mut self, transport: &mut dyn Transport, events: &mut Vec<PlaybackEvent>) {
        self.pending = None;
        transport.flush().ok();
        match self.queue.next() {
            Some(_) => self.start_current(transport, events),
            None => self.stop(transport, events),
        }
    }

    fn prev(&mut self, transport: &mut dyn Transport, events: &mut Vec<PlaybackEvent>) {
        if self.position > Duration::from_secs(3) {
            self.seek(Duration::ZERO, transport, events);
            return;
        }
        self.pending = None;
        match self.queue.prev() {
            Some(_) => {
                transport.flush().ok();
                self.start_current(transport, events);
            }
            None => self.seek(Duration::ZERO, transport, events),
        }
    }

    fn seek(
        &mut self,
        to: Duration,
        transport: &mut dyn Transport,
        events: &mut Vec<PlaybackEvent>,
    ) {
        if self.current.is_none()
            || !matches!(self.state, PlaybackState::Playing | PlaybackState::Paused)
        {
            return;
        }
        self.pending = None;
        match transport.seek(to) {
            Ok(()) => {
                self.position = to;
                self.last_position_at = None;
                events.push(PlaybackEvent::Position {
                    position_ms: millis(to),
                    duration_ms: self.duration.map(millis),
                });
            }
            Err(_) => self.fail_current(transport, events),
        }
    }

    fn start_current(&mut self, transport: &mut dyn Transport, events: &mut Vec<PlaybackEvent>) {
        loop {
            let Some(id) = self.queue.current_id().cloned() else {
                self.current = None;
                self.enter_idle(events);
                return;
            };
            self.current = Some(id.clone());
            self.pending = None;
            self.position = Duration::ZERO;
            self.last_position_at = None;
            self.set_state(PlaybackState::Loading, events);

            let path = self.paths.get(&id).cloned().unwrap_or_else(|| id.0.clone());
            match transport.open(Path::new(&path), None) {
                Ok(spec) => {
                    self.duration = spec.duration;
                    self.failed_streak = 0;
                    transport.set_gain(effective_gain(self.volume, self.muted));
                    let index = self.queue.current_index().unwrap_or(0);
                    events.push(PlaybackEvent::TrackChanged { id, index });
                    self.set_state(PlaybackState::Playing, events);
                    events.push(PlaybackEvent::Position {
                        position_ms: 0,
                        duration_ms: self.duration.map(millis),
                    });
                    return;
                }
                Err(_) => {
                    self.failed_streak = self.failed_streak.saturating_add(1);
                    events.push(PlaybackEvent::TrackFailed {
                        id,
                        problem: TrackProblem::DecodeFailed,
                    });
                    if self.failed_streak >= MAX_FAILED_STREAK {
                        self.pending = None;
                        self.position = Duration::ZERO;
                        transport.flush().ok();
                        self.set_state(PlaybackState::Error, events);
                        return;
                    }
                    if self.queue.next().is_none() {
                        transport.flush().ok();
                        self.enter_idle(events);
                        return;
                    }
                    transport.flush().ok();
                }
            }
        }
    }

    fn fail_current(&mut self, transport: &mut dyn Transport, events: &mut Vec<PlaybackEvent>) {
        let Some(id) = self.current.clone() else {
            self.enter_idle(events);
            return;
        };
        self.failed_streak = self.failed_streak.saturating_add(1);
        self.pending = None;
        self.position = Duration::ZERO;
        events.push(PlaybackEvent::TrackFailed {
            id,
            problem: TrackProblem::DecodeFailed,
        });
        transport.flush().ok();
        if self.failed_streak >= MAX_FAILED_STREAK {
            self.set_state(PlaybackState::Error, events);
            return;
        }
        if self.queue.next().is_some() {
            self.start_current(transport, events);
        } else {
            self.enter_idle(events);
        }
    }

    fn enter_idle(&mut self, events: &mut Vec<PlaybackEvent>) {
        self.pending = None;
        self.position = Duration::ZERO;
        self.last_position_at = None;
        if self.queue.current_id().is_none() {
            self.current = None;
        }
        self.set_state(PlaybackState::Idle, events);
    }

    fn fill(&mut self, transport: &mut dyn Transport, events: &mut Vec<PlaybackEvent>) {
        if let Some(chunk) = self.pending.take() {
            self.submit(chunk, transport, events);
            return;
        }
        match transport.next_chunk(CHUNK_FRAMES) {
            Ok(Some(chunk)) => self.submit(chunk, transport, events),
            Ok(None) => self.on_eof(transport, events),
            Err(_) => self.fail_current(transport, events),
        }
    }

    fn submit(
        &mut self,
        chunk: AudioChunk,
        transport: &mut dyn Transport,
        events: &mut Vec<PlaybackEvent>,
    ) {
        match transport.submit(chunk) {
            Ok(Some(returned)) => self.pending = Some(returned),
            Ok(None) => {}
            Err(error) => self.audio_error(error, events),
        }
    }

    fn on_eof(&mut self, transport: &mut dyn Transport, events: &mut Vec<PlaybackEvent>) {
        match self.queue.on_eof() {
            EofAction::RepeatCurrent => {
                self.pending = None;
                match transport.seek(Duration::ZERO) {
                    Ok(()) => {
                        self.position = Duration::ZERO;
                        self.last_position_at = None;
                        events.push(PlaybackEvent::Position {
                            position_ms: 0,
                            duration_ms: self.duration.map(millis),
                        });
                    }
                    Err(_) => self.fail_current(transport, events),
                }
            }
            EofAction::Advance => {
                self.position = Duration::ZERO;
                self.start_current(transport, events);
            }
            EofAction::Stop => {
                transport.flush().ok();
                self.enter_idle(events);
            }
        }
    }

    fn drain_events(&mut self, transport: &mut dyn Transport, events: &mut Vec<PlaybackEvent>) {
        while let Some(event) = transport.poll_event() {
            if event == AudioEvent::DeviceInvalidated {
                self.set_state(PlaybackState::Paused, events);
            }
            events.push(PlaybackEvent::Audio(event));
        }
    }

    fn audio_error(&mut self, error: crate::error::AudioError, events: &mut Vec<PlaybackEvent>) {
        match error {
            crate::error::AudioError::DeviceInvalidated => {
                self.set_state(PlaybackState::Paused, events);
                events.push(PlaybackEvent::Audio(AudioEvent::DeviceInvalidated));
            }
            _ => {
                self.pending = None;
                self.set_state(PlaybackState::Error, events);
            }
        }
    }

    fn after_current_changed(
        &mut self,
        before: Option<TrackId>,
        transport: &mut dyn Transport,
        events: &mut Vec<PlaybackEvent>,
    ) {
        if self.queue.current_id() == before.as_ref() {
            return;
        }
        self.pending = None;
        self.position = Duration::ZERO;
        if self.queue.is_empty() {
            transport.flush().ok();
            self.enter_idle(events);
        } else if self.state == PlaybackState::Playing {
            transport.flush().ok();
            self.start_current(transport, events);
        } else {
            self.duration = None;
            transport.flush().ok();
            self.enter_idle(events);
        }
    }

    fn maybe_position(&mut self, now: Instant, events: &mut Vec<PlaybackEvent>) {
        let due = match self.last_position_at {
            Some(last) => now.saturating_duration_since(last) >= POSITION_INTERVAL,
            None => true,
        };
        if due {
            self.last_position_at = Some(now);
            events.push(PlaybackEvent::Position {
                position_ms: millis(self.position),
                duration_ms: self.duration.map(millis),
            });
        }
    }

    /// Repeat and shuffle live in the queue but are drawn by the UI, so every
    /// change has to travel as an event: the backend caches the snapshot and
    /// only rebuilds it on `QueueChanged`/`TrackChanged`.
    fn emit_mode(&self, events: &mut Vec<PlaybackEvent>) {
        events.push(PlaybackEvent::ModeChanged {
            repeat: self.queue.repeat(),
            shuffle: self.queue.shuffle(),
        });
    }

    fn emit_queue(&self, events: &mut Vec<PlaybackEvent>) {
        events.push(PlaybackEvent::QueueChanged {
            len: self.queue.len(),
            current: self.queue.current_index(),
        });
    }

    fn set_state(&mut self, state: PlaybackState, events: &mut Vec<PlaybackEvent>) {
        if self.state != state {
            self.state = state;
            events.push(PlaybackEvent::State(state));
        }
    }
}

fn millis(duration: Duration) -> u64 {
    duration.as_millis().min(u128::from(u64::MAX)) as u64
}

#[cfg(test)]
mod tests;
