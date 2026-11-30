use std::collections::VecDeque;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use music_core::error::{AudioError, DecodeError};
use music_core::model::{AudioChunk, AudioEvent, SourceSpec};
use music_core::ports::{AudioSink, Transport};
use music_core::test_support::FakeSourceFactory;
use music_core::SourceFactory;

use super::RealTransport;

#[derive(Default)]
struct RecordingSink {
    starts: Vec<SourceSpec>,
    submitted: Vec<AudioChunk>,
    hand_back: bool,
    flushes: usize,
    gain: Option<f32>,
    position: Duration,
    events: VecDeque<AudioEvent>,
    pauses: usize,
    resumes: usize,
    stops: usize,
}

#[derive(Clone, Default)]
struct SinkHandle(Arc<Mutex<RecordingSink>>);

impl SinkHandle {
    fn lock(&self) -> MutexGuard<'_, RecordingSink> {
        self.0.lock().expect("recording sink poisoned")
    }
}

impl AudioSink for SinkHandle {
    fn start(&mut self, spec: SourceSpec) -> Result<(), AudioError> {
        self.lock().starts.push(spec);
        Ok(())
    }

    fn submit(&mut self, chunk: AudioChunk) -> Result<Option<AudioChunk>, AudioError> {
        let mut sink = self.lock();
        if sink.hand_back {
            Ok(Some(chunk))
        } else {
            sink.submitted.push(chunk);
            Ok(None)
        }
    }

    fn flush(&mut self) -> Result<(), AudioError> {
        self.lock().flushes += 1;
        Ok(())
    }

    fn set_gain(&mut self, gain: f32) {
        self.lock().gain = Some(gain);
    }

    fn position(&self) -> Duration {
        self.lock().position
    }

    fn poll_event(&mut self) -> Option<AudioEvent> {
        self.lock().events.pop_front()
    }

    fn pause(&mut self) {
        self.lock().pauses += 1;
    }

    fn resume(&mut self) {
        self.lock().resumes += 1;
    }

    fn stop(&mut self) {
        self.lock().stops += 1;
    }
}

fn spec(duration_secs: u64) -> SourceSpec {
    SourceSpec {
        sample_rate: 44_100,
        channels: 2,
        duration: Some(Duration::from_secs(duration_secs)),
    }
}

fn transport(factories: Vec<Box<dyn SourceFactory>>) -> (RealTransport, SinkHandle) {
    let sink = SinkHandle::default();
    let transport = RealTransport::new(factories, Box::new(sink.clone()));
    (transport, sink)
}

#[test]
fn open_picks_the_first_case_insensitive_factory_and_starts_the_sink() {
    let factories: Vec<Box<dyn SourceFactory>> = vec![
        Box::new(FakeSourceFactory::new(&["flac"], spec(9), 10)),
        Box::new(FakeSourceFactory::new(&["MP3"], spec(1), 10)),
        Box::new(FakeSourceFactory::new(&["mp3"], spec(2), 10)),
    ];
    let (mut transport, sink) = transport(factories);

    let opened = transport
        .open(Path::new(r"C:\Music\Song.Mp3"), None)
        .expect("MP3 factory matches case-insensitively");
    assert_eq!(
        opened.duration,
        Some(Duration::from_secs(1)),
        "first match wins"
    );
    assert_eq!(transport.spec(), Some(opened));
    assert_eq!(sink.lock().starts, vec![opened]);
}

#[test]
fn open_rejects_an_unregistered_extension() {
    let factories: Vec<Box<dyn SourceFactory>> =
        vec![Box::new(FakeSourceFactory::new(&["mp3"], spec(1), 10))];
    let (mut transport, _sink) = transport(factories);
    match transport.open(Path::new("song.wav"), None) {
        Err(DecodeError::UnsupportedFormat(extension)) => assert_eq!(extension, "wav"),
        other => panic!("expected UnsupportedFormat, got {other:?}"),
    }
}

#[test]
fn next_chunk_returns_data_then_eof_and_none() {
    let factories: Vec<Box<dyn SourceFactory>> =
        vec![Box::new(FakeSourceFactory::new(&["mp3"], spec(3), 3000))];
    let (mut transport, _sink) = transport(factories);
    transport.open(Path::new("song.mp3"), None).expect("open");

    let first = transport.next_chunk(2048).expect("chunk").expect("data");
    assert_eq!(first.len(), 2048 * 2);
    let last = transport.next_chunk(2048).expect("chunk").expect("data");
    assert_eq!(last.len(), (3000 - 2048) * 2);
    assert_eq!(transport.next_chunk(2048).expect("eof"), None);
}

#[test]
fn seek_moves_the_source_and_flushes_the_sink_queue() {
    let factories: Vec<Box<dyn SourceFactory>> =
        vec![Box::new(FakeSourceFactory::new(&["mp3"], spec(3), 3000))];
    let (mut transport, sink) = transport(factories);
    transport.open(Path::new("song.mp3"), None).expect("open");

    transport.seek(Duration::from_millis(10)).expect("seek");
    assert_eq!(sink.lock().flushes, 1, "seek must reset the queued audio");

    let chunk = transport.next_chunk(2048).expect("chunk").expect("data");
    assert_eq!(chunk.len(), 2048 * 2, "decoding continues after the seek");
}

#[test]
fn position_after_seek_follows_media_time_not_the_device_clock() {
    let factories: Vec<Box<dyn SourceFactory>> =
        vec![Box::new(FakeSourceFactory::new(&["mp3"], spec(300), 3000))];
    let (mut transport, sink) = transport(factories);
    transport.open(Path::new("song.mp3"), None).expect("open");
    assert_eq!(transport.position(), Duration::ZERO);

    // 2 s of audio already played: the device clock keeps counting frames and
    // cannot report the decoder's timestamp by itself.
    sink.lock().position = Duration::from_secs(2);
    transport.seek(Duration::from_secs(30)).expect("seek");
    assert_eq!(
        transport.position(),
        Duration::from_secs(30),
        "seek must rebase the playhead"
    );

    sink.lock().position = Duration::from_millis(2500);
    assert_eq!(
        transport.position(),
        Duration::from_millis(30_500),
        "playback continues from the seek target"
    );
}

#[test]
fn submit_flush_gain_position_events_and_controls_are_forwarded() {
    let factories: Vec<Box<dyn SourceFactory>> =
        vec![Box::new(FakeSourceFactory::new(&["mp3"], spec(1), 100))];
    let (mut transport, sink) = transport(factories);
    transport.open(Path::new("song.mp3"), None).expect("open");

    sink.lock().hand_back = true;
    let chunk = vec![0.5_f32; 8].into_boxed_slice();
    let returned = transport.submit(chunk.clone()).expect("submit");
    assert_eq!(returned.as_deref(), Some(chunk.as_ref()));

    transport.flush().expect("flush");
    transport.set_gain(0.25);
    transport.pause();
    transport.resume();
    transport.stop();
    sink.lock().position = Duration::from_millis(1234);

    let sink = sink.lock();
    assert_eq!(sink.flushes, 1);
    assert_eq!(sink.gain, Some(0.25));
    assert_eq!(sink.pauses, 1);
    assert_eq!(sink.resumes, 1);
    assert_eq!(sink.stops, 1);
    drop(sink);
    assert_eq!(transport.position(), Duration::from_millis(1234));
}

#[test]
fn sink_events_are_polled_in_order() {
    let factories: Vec<Box<dyn SourceFactory>> =
        vec![Box::new(FakeSourceFactory::new(&["mp3"], spec(1), 10))];
    let (mut transport, sink) = transport(factories);
    transport.open(Path::new("song.mp3"), None).expect("open");
    {
        let mut sink = sink.lock();
        sink.events.push_back(AudioEvent::Underrun);
        sink.events.push_back(AudioEvent::DeviceInvalidated);
    }
    assert_eq!(transport.poll_event(), Some(AudioEvent::Underrun));
    assert_eq!(transport.poll_event(), Some(AudioEvent::DeviceInvalidated));
    assert_eq!(transport.poll_event(), None);
}

#[test]
fn close_releases_the_decoder_file_handle() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("song.mp3");
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/lib/01-qingtian.mp3"),
        &path,
    )
    .expect("copy fixture");

    let mut transport = RealTransport::new(
        vec![Box::new(music_codec::Mp3Factory::new())],
        Box::new(SinkHandle::default()),
    );
    transport.open(&path, None).expect("open fixture");
    transport.close();
    assert!(
        transport.next_chunk(1024).is_err(),
        "close must drop the source"
    );
    std::fs::remove_file(&path).expect("the file handle must be released");
}

#[test]
fn close_releases_the_wma_file_handle() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("song.wma");
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/wma/tone.wma"),
        &path,
    )
    .expect("copy fixture");

    let mut transport = RealTransport::new(
        vec![Box::new(music_platform::WmaFactory::new())],
        Box::new(SinkHandle::default()),
    );
    transport.open(&path, None).expect("open fixture");
    transport.close();
    assert!(
        transport.next_chunk(1024).is_err(),
        "close must drop the Media Foundation source"
    );
    std::fs::remove_file(&path).expect("the file handle must be released");
}
