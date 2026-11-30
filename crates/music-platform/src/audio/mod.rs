//! Audio output sinks.
//!
//! [`create_sink`] is the only constructor the player should use: `Wasapi` is
//! the production shared-mode sink, `Null` is the device-free sink shared with
//! tests and `MUSIC_AUDIO=null`.

pub mod wasapi;

use std::sync::Arc;
use std::time::Instant;

use music_core::{AudioError, AudioSink, Clock, NullSink};

pub use wasapi::WasapiSink;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AudioSinkKind {
    #[default]
    Wasapi,
    Null,
}

/// Monotonic clock used by the production `NullSink` (`MUSIC_AUDIO=null`).
struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }
}

/// Opens the requested sink. `Wasapi` fails when there is no default render
/// endpoint; `Null` never touches the audio device.
pub fn create_sink(kind: AudioSinkKind) -> Result<Box<dyn AudioSink>, AudioError> {
    match kind {
        AudioSinkKind::Wasapi => Ok(Box::new(WasapiSink::new()?)),
        AudioSinkKind::Null => Ok(Box::new(NullSink::new(Arc::new(SystemClock)))),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::thread::sleep;
    use std::time::{Duration, Instant};

    use music_core::{AudioChunk, AudioSink, Clock, NullSink, SourceSpec};

    use super::{create_sink, AudioSinkKind};

    fn spec() -> SourceSpec {
        SourceSpec {
            sample_rate: 44_100,
            channels: 2,
            duration: Some(Duration::from_secs(1)),
        }
    }

    fn chunk() -> AudioChunk {
        vec![0.0f32; 1_024].into_boxed_slice()
    }

    #[test]
    fn create_sink_null_obeys_the_audio_sink_contract() {
        let mut sink = create_sink(AudioSinkKind::Null).expect("null sink");
        assert_eq!(sink.position(), Duration::ZERO);

        sink.set_gain(0.0);
        sink.start(spec()).expect("start");
        sleep(Duration::from_millis(60));
        let started = sink.position();
        assert!(
            started >= Duration::from_millis(40),
            "null sink position did not advance: {started:?}"
        );

        for _ in 0..10 {
            assert!(sink.submit(chunk()).expect("submit").is_none());
        }
        let returned = sink
            .submit(chunk())
            .expect("submit")
            .expect("queue-full chunk returned");
        assert_eq!(returned.len(), 1_024);

        let before_flush = sink.position();
        sink.flush().expect("flush");
        assert!(
            sink.position() >= before_flush,
            "flush must not rewind the position"
        );
        assert!(sink.submit(chunk()).expect("submit after flush").is_none());
        assert!(sink.poll_event().is_none());

        // pause/resume through the trait object (dynamic dispatch).
        sink.pause();
        let paused = sink.position();
        sleep(Duration::from_millis(30));
        assert_eq!(sink.position(), paused, "pause freezes through the trait");
        sink.resume();
        sleep(Duration::from_millis(30));
        assert!(
            sink.position() > paused,
            "resume advances through the trait"
        );

        sink.stop();
        let stopped = sink.position();
        sleep(Duration::from_millis(20));
        assert_eq!(sink.position(), stopped, "stop freezes the position");
    }

    struct ManualClock {
        base: Instant,
        offset: std::sync::Mutex<Duration>,
    }

    impl Clock for ManualClock {
        fn now(&self) -> Instant {
            self.base + *self.offset.lock().expect("clock lock")
        }
    }

    #[test]
    fn null_sink_pause_and_resume_freeze_the_position() {
        let clock = Arc::new(ManualClock {
            base: Instant::now(),
            offset: std::sync::Mutex::new(Duration::ZERO),
        });
        let mut sink = NullSink::new(clock.clone());
        sink.start(spec()).expect("start");

        *clock.offset.lock().expect("clock lock") = Duration::from_millis(100);
        assert_eq!(sink.position(), Duration::from_millis(100));
        sink.pause();
        *clock.offset.lock().expect("clock lock") = Duration::from_millis(160);
        assert_eq!(sink.position(), Duration::from_millis(100));
        sink.resume();
        *clock.offset.lock().expect("clock lock") = Duration::from_millis(185);
        assert_eq!(sink.position(), Duration::from_millis(125));
    }
}
