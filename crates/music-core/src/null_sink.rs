//! `NullSink`: an [`AudioSink`] that opens no device.
//!
//! It is used both in production (`MUSIC_AUDIO=null`, e.g. a machine without an
//! output endpoint) and by tests. Position is driven by the injected [`Clock`]
//! so a fake clock can make time deterministic; the sink itself only stores
//! chunks and records gain.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::error::AudioError;
use crate::model::{AudioChunk, AudioEvent, SourceSpec};
use crate::ports::{AudioSink, Clock};

/// Same bound as the WASAPI sink: about 460 ms at 44.1 kHz stereo.
pub const MAX_BLOCKS: usize = 10;

pub struct NullSink {
    clock: Arc<dyn Clock>,
    queue: VecDeque<AudioChunk>,
    gain: f32,
    started: bool,
    paused: bool,
    /// Position accumulated before the current running span.
    elapsed: Duration,
    /// Start of the current running span; meaningless while paused.
    anchor: Instant,
}

impl NullSink {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        let anchor = clock.now();
        Self {
            clock,
            queue: VecDeque::with_capacity(MAX_BLOCKS),
            gain: 1.0,
            started: false,
            paused: true,
            elapsed: Duration::ZERO,
            anchor,
        }
    }

    /// Freezes the position. The playout clock does not advance until
    /// [`NullSink::resume`].
    pub fn pause(&mut self) {
        if self.started && !self.paused {
            self.elapsed = self.running_position();
            self.paused = true;
        }
    }

    /// Continues from the frozen position.
    pub fn resume(&mut self) {
        if self.started && self.paused {
            self.anchor = self.clock.now();
            self.paused = false;
        }
    }

    /// Last gain passed to [`AudioSink::set_gain`].
    pub fn gain(&self) -> f32 {
        self.gain
    }

    /// Last gain as raw f32 bits (stable for exact test assertions).
    pub fn gain_bits(&self) -> u32 {
        self.gain.to_bits()
    }

    fn running_position(&self) -> Duration {
        self.elapsed + self.clock.now().saturating_duration_since(self.anchor)
    }

    fn position_now(&self) -> Duration {
        if !self.started {
            Duration::ZERO
        } else if self.paused {
            self.elapsed
        } else {
            self.running_position()
        }
    }
}

impl AudioSink for NullSink {
    fn start(&mut self, _spec: SourceSpec) -> Result<(), AudioError> {
        self.queue.clear();
        self.started = true;
        self.paused = false;
        self.elapsed = Duration::ZERO;
        self.anchor = self.clock.now();
        Ok(())
    }

    fn submit(&mut self, chunk: AudioChunk) -> Result<Option<AudioChunk>, AudioError> {
        if chunk.is_empty() {
            return Ok(None);
        }
        if self.queue.len() >= MAX_BLOCKS {
            return Ok(Some(chunk));
        }
        self.queue.push_back(chunk);
        Ok(None)
    }

    fn flush(&mut self) -> Result<(), AudioError> {
        self.elapsed = self.position_now();
        self.anchor = self.clock.now();
        self.queue.clear();
        Ok(())
    }

    fn set_gain(&mut self, gain: f32) {
        self.gain = gain;
    }

    fn position(&self) -> Duration {
        self.position_now()
    }

    fn poll_event(&mut self) -> Option<AudioEvent> {
        None
    }

    fn stop(&mut self) {
        self.elapsed = self.position_now();
        self.anchor = self.clock.now();
        self.paused = true;
        self.queue.clear();
    }
}

#[cfg(test)]
#[path = "null_sink_tests.rs"]
mod tests;
