use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use music_core::error::{AudioError, DecodeError};
use music_core::model::{AudioChunk, AudioEvent, SourceSpec};
use music_core::test_support::FakeTransport;
use music_core::{Command, PlayerCore, TrackId, Transport};

use super::{coalesce_commands, spawn, EVENT_CAPACITY};

/// `FakeTransport` behind a mutex so the test can inspect it after shutdown.
#[derive(Clone)]
struct SharedFake {
    inner: Arc<Mutex<FakeTransport>>,
    stops: Arc<AtomicUsize>,
}

impl SharedFake {
    fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(FakeTransport::new())),
            stops: Arc::new(AtomicUsize::new(0)),
        }
    }

    fn rejecting() -> Self {
        let fake = Self::new();
        fake.inner
            .lock()
            .expect("fake transport")
            .reject_next_submits(usize::MAX);
        fake
    }

    fn flushes(&self) -> usize {
        self.inner.lock().expect("fake transport").flushes
    }

    fn stops(&self) -> usize {
        self.stops.load(Ordering::SeqCst)
    }
}

impl Transport for SharedFake {
    fn open(
        &mut self,
        path: &Path,
        spec_hint: Option<Duration>,
    ) -> Result<SourceSpec, DecodeError> {
        self.inner
            .lock()
            .expect("fake transport")
            .open(path, spec_hint)
    }

    fn seek(&mut self, to: Duration) -> Result<(), DecodeError> {
        self.inner.lock().expect("fake transport").seek(to)
    }

    fn pause(&mut self) {
        self.inner.lock().expect("fake transport").pause();
    }

    fn resume(&mut self) {
        self.inner.lock().expect("fake transport").resume();
    }

    fn next_chunk(&mut self, max_frames: usize) -> Result<Option<AudioChunk>, DecodeError> {
        self.inner
            .lock()
            .expect("fake transport")
            .next_chunk(max_frames)
    }

    fn submit(&mut self, chunk: AudioChunk) -> Result<Option<AudioChunk>, AudioError> {
        self.inner.lock().expect("fake transport").submit(chunk)
    }

    fn flush(&mut self) -> Result<(), AudioError> {
        self.inner.lock().expect("fake transport").flush()
    }

    fn set_gain(&mut self, gain: f32) {
        self.inner.lock().expect("fake transport").set_gain(gain);
    }

    fn position(&self) -> Duration {
        self.inner.lock().expect("fake transport").position()
    }

    fn poll_event(&mut self) -> Option<AudioEvent> {
        self.inner.lock().expect("fake transport").poll_event()
    }

    fn stop(&mut self) {
        self.stops.fetch_add(1, Ordering::SeqCst);
    }
}

fn core_with_one_track() -> PlayerCore {
    let mut core = PlayerCore::new(72, false);
    core.register_track(TrackId("song.mp3".to_owned()), "song.mp3");
    core
}

#[test]
fn consecutive_seeks_keep_only_the_last_but_order_is_preserved() {
    let commands = vec![
        Command::Seek(Duration::from_secs(1)),
        Command::Seek(Duration::from_secs(2)),
        Command::Seek(Duration::from_secs(3)),
        Command::Pause,
        Command::Seek(Duration::from_secs(4)),
        Command::Seek(Duration::from_secs(5)),
        Command::Play,
    ];
    let coalesced = coalesce_commands(commands);
    assert_eq!(
        coalesced,
        vec![
            Command::Seek(Duration::from_secs(3)),
            Command::Pause,
            Command::Seek(Duration::from_secs(5)),
            Command::Play,
        ]
    );
}

#[test]
fn the_transport_is_built_on_the_playback_thread() {
    // WASAPI's MTA must not leak onto the UI thread: winit needs STA for OLE
    // drag-and-drop and panics with RPC_E_CHANGED_MODE otherwise.
    let caller = std::thread::current().id();
    let (tx, rx) = std::sync::mpsc::channel();
    let fake = SharedFake::new();
    let handle = spawn(core_with_one_track(), move || {
        let _ = tx.send(std::thread::current().id());
        Box::new(fake)
    });
    let built_on = rx
        .recv_timeout(Duration::from_secs(2))
        .expect("factory must run");
    assert_ne!(built_on, caller, "transport built on the caller thread");
    assert!(handle.shutdown(Duration::from_secs(2)));
}

#[test]
fn shutdown_flushes_then_stops_and_joins() {
    let fake = SharedFake::new();
    let transport_fake = fake.clone();
    let handle = spawn(core_with_one_track(), move || Box::new(transport_fake));
    assert!(handle.send(Command::SetQueue {
        items: vec![TrackId("song.mp3".to_owned())],
        start: 0,
    }));
    assert!(handle.send(Command::Play));

    // Let the thread open the stream and enter the loop.
    let deadline = Instant::now() + Duration::from_secs(1);
    while fake.inner.lock().expect("fake transport").opens.is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(!fake.inner.lock().expect("fake transport").opens.is_empty());

    let started = Instant::now();
    assert!(handle.shutdown(Duration::from_secs(1)));
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "shutdown took {:?}",
        started.elapsed()
    );
    assert!(fake.flushes() >= 1, "shutdown must flush the transport");
    assert_eq!(fake.stops(), 1, "shutdown must stop the sink exactly once");
}

#[test]
fn shutdown_while_buffer_full_terminates_within_1s() {
    let fake = SharedFake::rejecting();
    let transport_fake = fake.clone();
    let handle = spawn(core_with_one_track(), move || Box::new(transport_fake));
    let items = vec![TrackId("song.mp3".to_owned())];

    // 80 SetQueue commands produce roughly five events each: far more than the
    // bounded event channel holds. Nobody drains it in this test, so the
    // playback thread must not block on `send`.
    for _ in 0..80 {
        assert!(handle.send(Command::SetQueue {
            items: items.clone(),
            start: 0,
        }));
    }
    assert!(handle.send(Command::Play));

    let deadline = Instant::now() + Duration::from_secs(1);
    while handle.events.len() < EVENT_CAPACITY && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(
        handle.events.len(),
        EVENT_CAPACITY,
        "the event channel should be full before shutdown"
    );

    let position = Arc::clone(&handle.position);
    let started = Instant::now();
    assert!(handle.shutdown(Duration::from_secs(1)));
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "shutdown with a full event channel took {:?}",
        started.elapsed()
    );
    assert_eq!(fake.stops(), 1);
    assert!(fake.flushes() >= 1);
    assert_eq!(position.load(std::sync::atomic::Ordering::Relaxed), 0);
}
