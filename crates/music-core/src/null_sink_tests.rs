//! Contract tests for [`super::NullSink`].

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::{NullSink, MAX_BLOCKS};
use crate::model::{AudioChunk, SourceSpec};
use crate::ports::{AudioSink, Clock};

struct ManualClock {
    base: Instant,
    offset: Mutex<Duration>,
}

impl ManualClock {
    fn new() -> Self {
        Self {
            base: Instant::now(),
            offset: Mutex::new(Duration::ZERO),
        }
    }

    fn advance(&self, by: Duration) {
        *self.offset.lock().expect("clock lock") += by;
    }
}

impl Clock for ManualClock {
    fn now(&self) -> Instant {
        self.base + *self.offset.lock().expect("clock lock")
    }
}

fn spec() -> SourceSpec {
    SourceSpec {
        sample_rate: 44_100,
        channels: 2,
        duration: Some(Duration::from_secs(1)),
    }
}

fn chunk() -> AudioChunk {
    vec![0.0f32; 2_048].into_boxed_slice()
}

#[test]
fn queue_caps_and_hands_the_overflow_chunk_back() {
    let mut sink = NullSink::new(Arc::new(ManualClock::new()));
    sink.start(spec()).unwrap();

    for _ in 0..MAX_BLOCKS {
        assert!(sink.submit(chunk()).unwrap().is_none());
    }
    let returned = sink.submit(chunk()).unwrap().expect("chunk returned");
    assert_eq!(returned.len(), 2_048);

    // Empty chunks are ignored rather than occupying a slot.
    assert!(sink
        .submit(Vec::new().into_boxed_slice())
        .unwrap()
        .is_none());

    sink.flush().unwrap();
    assert!(sink.submit(chunk()).unwrap().is_none());
}

#[test]
fn flush_and_stop_clear_the_queue() {
    let mut sink = NullSink::new(Arc::new(ManualClock::new()));
    sink.start(spec()).unwrap();
    for _ in 0..MAX_BLOCKS {
        sink.submit(chunk()).unwrap();
    }

    sink.flush().unwrap();
    for _ in 0..MAX_BLOCKS {
        assert!(sink.submit(chunk()).unwrap().is_none());
    }

    sink.stop();
    for _ in 0..MAX_BLOCKS {
        assert!(sink.submit(chunk()).unwrap().is_none());
    }
}

enum Step {
    Start,
    Advance(u64),
    Pause,
    Resume,
    Flush,
    Stop,
}

#[test]
fn position_follows_the_clock_contract_table() {
    use Step::{Advance, Flush, Pause, Resume, Start, Stop};

    let cases: &[(&str, &[Step], u64)] = &[
        ("not started stays at zero", &[Advance(100)], 0),
        ("started advances", &[Start, Advance(100)], 100),
        (
            "pause freezes",
            &[Start, Advance(100), Pause, Advance(50)],
            100,
        ),
        (
            "resume continues from the frozen point",
            &[Start, Advance(100), Pause, Advance(50), Resume, Advance(25)],
            125,
        ),
        (
            "flush keeps elapsed and re-anchors",
            &[Start, Advance(40), Flush, Advance(10)],
            50,
        ),
        (
            "stop freezes",
            &[Start, Advance(40), Stop, Advance(500)],
            40,
        ),
    ];

    for (name, steps, expected_ms) in cases {
        let clock = Arc::new(ManualClock::new());
        let mut sink = NullSink::new(clock.clone());
        for step in *steps {
            match step {
                Start => sink.start(spec()).unwrap(),
                Advance(ms) => clock.advance(Duration::from_millis(*ms)),
                Pause => sink.pause(),
                Resume => sink.resume(),
                Flush => sink.flush().unwrap(),
                Stop => sink.stop(),
            }
        }
        assert_eq!(
            sink.position(),
            Duration::from_millis(*expected_ms),
            "case: {name}"
        );
        assert!(sink.poll_event().is_none(), "case: {name}");
    }
}

#[test]
fn start_resets_position_to_zero() {
    let clock = Arc::new(ManualClock::new());
    let mut sink = NullSink::new(clock.clone());
    sink.start(spec()).unwrap();
    clock.advance(Duration::from_millis(300));
    assert_eq!(sink.position(), Duration::from_millis(300));

    sink.start(spec()).unwrap();
    assert_eq!(sink.position(), Duration::ZERO);
}

#[test]
fn gain_is_recorded_without_dsp() {
    let cases = [
        (0.0f32, 0.0f32.to_bits()),
        (0.25, 0.25f32.to_bits()),
        (1.0, 1.0f32.to_bits()),
        (2.5, 2.5f32.to_bits()),
    ];
    let mut sink = NullSink::new(Arc::new(ManualClock::new()));
    for (gain, bits) in cases {
        sink.set_gain(gain);
        assert_eq!(sink.gain(), gain);
        assert_eq!(sink.gain_bits(), bits);
    }
}
