//! `MUSIC_PERF=1` instrumentation: frame pacing and command latency.
//!
//! Kept separate from [`crate::host`] so the percentile math and the
//! click-to-sound/seek state machine are unit-testable without a window.
//! `tools/perf.ps1` reads the `perf ...` log lines this module produces.

use std::time::{Duration, Instant};

use music_core::{Command, PlaybackState};

/// Latencies observed on this frame.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Observed {
    /// Time from `Command::Play` to the first non-zero playhead.
    pub click_to_sound_ms: Option<f64>,
    /// Time from a seek to the playhead landing within 150 ms of the target.
    pub seek_ms: Option<f64>,
    /// Set while the self-test seek (to 30 s) still needs to be sent.
    pub want_seek: Option<Duration>,
}

/// Frame-time accumulator plus the one-shot latency probes.
pub struct Perf {
    last_frame: Instant,
    frames: Vec<f32>,
    last_report: Instant,
    play_sent: Option<Instant>,
    playing_seen: bool,
    seek_sent: Option<(Instant, u64)>,
    seek_done: bool,
}

impl Perf {
    pub fn new(now: Instant) -> Self {
        Self {
            last_frame: now,
            frames: Vec::new(),
            last_report: now,
            play_sent: None,
            playing_seen: false,
            seek_sent: None,
            seek_done: false,
        }
    }

    /// Record a command the app just forwarded to the playback thread.
    pub fn on_command(&mut self, command: &Command, now: Instant) {
        match command {
            Command::Play => self.play_sent = Some(now),
            Command::Seek(to) => self.seek_sent = Some((now, to.as_millis() as u64)),
            _ => {}
        }
    }

    /// Mark the self-test seek as in flight (called only if the send succeeded).
    pub fn seek_sent(&mut self, now: Instant, target: Duration) {
        self.seek_sent = Some((now, target.as_millis() as u64));
    }

    /// Accumulate one frame; every two seconds return `(frames, p50, p95)`.
    pub fn report(&mut self, now: Instant) -> Option<(usize, f32, f32)> {
        let dt = now.duration_since(self.last_frame).as_secs_f32() * 1000.0;
        self.last_frame = now;
        if (0.0..2000.0).contains(&dt) {
            self.frames.push(dt);
        }
        if now.duration_since(self.last_report) < Duration::from_secs(2) || self.frames.is_empty() {
            return None;
        }
        let mut sorted = self.frames.clone();
        sorted.sort_by(f32::total_cmp);
        let percentile = |q: f32| sorted[((sorted.len() - 1) as f32 * q) as usize];
        let stats = (sorted.len(), percentile(0.50), percentile(0.95));
        self.frames.clear();
        self.last_report = now;
        Some(stats)
    }

    /// Observe the playhead and report latencies for this frame.
    pub fn observe(&mut self, now: Instant, state: PlaybackState, position_ms: u64) -> Observed {
        let mut observed = Observed::default();
        if state == PlaybackState::Playing && position_ms > 0 {
            if let Some(sent) = self.play_sent.take() {
                observed.click_to_sound_ms = Some(now.duration_since(sent).as_secs_f64() * 1000.0);
            }
            self.playing_seen = true;
        }

        if let Some((sent, target)) = self.seek_sent {
            if position_ms.abs_diff(target) <= 150 {
                observed.seek_ms = Some(now.duration_since(sent).as_secs_f64() * 1000.0);
                self.seek_sent = None;
                self.seek_done = true;
            }
        } else if self.playing_seen && !self.seek_done && position_ms > 500 {
            // One self-test seek per run: no synthetic input is injected.
            observed.want_seek = Some(Duration::from_secs(30));
        }
        observed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(ms: u64) -> Instant {
        Instant::now() + Duration::from_millis(ms)
    }

    #[test]
    fn report_returns_p50_and_p95_over_the_window() {
        let base = Instant::now();
        let mut perf = Perf::new(base);
        // Frame deltas: 10, 20, 30, 40 ms.
        for offset in [10, 30, 60, 100] {
            assert!(perf.report(base + Duration::from_millis(offset)).is_none());
        }
        let (frames, p50, p95) = perf
            .report(base + Duration::from_millis(2100))
            .expect("report is due");
        // The 2000 ms gap that triggers the report is rejected by the sanity
        // bound, leaving the four real frames.
        assert_eq!(frames, 4);
        assert!((p50 - 20.0).abs() < 1.0, "p50 was {p50}");
        assert!((p95 - 30.0).abs() < 1.0, "p95 was {p95}");
    }

    #[test]
    fn click_to_sound_is_reported_once_when_the_playhead_starts() {
        let base = Instant::now();
        let mut perf = Perf::new(base);
        perf.on_command(&Command::Play, base);
        assert_eq!(
            perf.observe(base, PlaybackState::Playing, 0),
            Observed::default()
        );
        let observed = perf.observe(at(20), PlaybackState::Playing, 5);
        assert!((observed.click_to_sound_ms.expect("latency") - 20.0).abs() < 1.0);
        assert_eq!(
            perf.observe(at(40), PlaybackState::Playing, 50),
            Observed::default(),
            "reported only once"
        );
    }

    #[test]
    fn seek_is_self_triggered_once_and_measured() {
        let base = Instant::now();
        let mut perf = Perf::new(base);
        perf.on_command(&Command::Play, base);
        let _ = perf.observe(base, PlaybackState::Playing, 600);
        let want = perf.observe(at(10), PlaybackState::Playing, 700).want_seek;
        assert_eq!(want, Some(Duration::from_secs(30)));

        perf.seek_sent(at(20), Duration::from_secs(30));
        let early = perf.observe(at(30), PlaybackState::Playing, 1200);
        assert_eq!(early.seek_ms, None, "still on the old timeline");
        let done = perf.observe(at(65), PlaybackState::Playing, 30_010);
        assert!((done.seek_ms.expect("seek latency") - 45.0).abs() < 1.0);
        assert_eq!(
            perf.observe(at(80), PlaybackState::Playing, 30_100),
            Observed::default(),
            "seek probe is not repeated"
        );
    }

    #[test]
    fn external_seek_commands_are_measured_too() {
        let base = Instant::now();
        let mut perf = Perf::new(base);
        perf.on_command(&Command::Seek(Duration::from_secs(10)), base);
        let done = perf.observe(at(12), PlaybackState::Playing, 10_020);
        assert!((done.seek_ms.expect("latency") - 12.0).abs() < 1.0);
    }
}
