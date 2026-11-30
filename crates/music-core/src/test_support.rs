//! Scriptable fakes shared by every crate's tests (feature `test-support`).
//!
//! These types deliberately avoid real time, files, threads and audio devices.
//! They are public so `music-codec`, `music-platform` and `music-app` can use
//! them through `music-core = { features = ["test-support"] }`.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::error::{AudioError, DecodeError, MetaError, RepoError, WalkError};
use crate::message::ScanId;
use crate::model::{AudioChunk, AudioEvent, LibraryFile, SourceSpec, StateFile, TrackMeta};
use crate::ports::{
    AudioSink, AudioSource, ChunkStatus, Clock, DirWalker, LibraryRepo, MetadataReader,
    SourceFactory, StateRepo, Transport,
};

// ---------------------------------------------------------------------------
// Clock
// ---------------------------------------------------------------------------

/// Manually advanced clock; clones share one instant.
#[derive(Clone, Debug)]
pub struct FakeClock {
    now: Arc<Mutex<Instant>>,
}

impl FakeClock {
    pub fn new() -> Self {
        Self::starting_at(Instant::now())
    }

    pub fn starting_at(instant: Instant) -> Self {
        Self {
            now: Arc::new(Mutex::new(instant)),
        }
    }

    pub fn advance(&self, by: Duration) {
        let mut now = self.now.lock().expect("fake clock poisoned");
        *now += by;
    }

    pub fn set(&self, instant: Instant) {
        *self.now.lock().expect("fake clock poisoned") = instant;
    }
}

impl Default for FakeClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for FakeClock {
    fn now(&self) -> Instant {
        *self.now.lock().expect("fake clock poisoned")
    }
}

// ---------------------------------------------------------------------------
// Transport
// ---------------------------------------------------------------------------

/// Human-visible transport calls, useful for asserting side effects.
#[derive(Debug, Default)]
pub struct FakeTransport {
    pub opens: Vec<PathBuf>,
    pub open_errors: VecDeque<DecodeError>,
    pub open_spec: Option<SourceSpec>,
    pub chunks: VecDeque<Result<Option<AudioChunk>, DecodeError>>,
    pub submitted: Vec<AudioChunk>,
    pub rejected: Vec<AudioChunk>,
    pub reject_submits: usize,
    pub submit_error: Option<AudioError>,
    pub events: VecDeque<AudioEvent>,
    pub seeks: Vec<Duration>,
    pub fail_seek: bool,
    pub flushes: usize,
    pub closes: usize,
    pub gains: Vec<f32>,
    pub position: Duration,
    pub paused: bool,
}

impl FakeTransport {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_spec(spec: SourceSpec) -> Self {
        Self {
            open_spec: Some(spec),
            ..Self::default()
        }
    }

    /// Fail the next `open` call.
    pub fn push_open_error(&mut self, error: DecodeError) {
        self.open_errors.push_back(error);
    }

    /// Queue one data chunk with `samples` interleaved f32 values.
    pub fn push_chunk(&mut self, samples: Vec<f32>) {
        self.chunks.push_back(Ok(Some(samples.into_boxed_slice())));
    }

    pub fn push_chunk_of(&mut self, samples: usize) {
        self.push_chunk(vec![0.0; samples]);
    }

    pub fn push_eof(&mut self) {
        self.chunks.push_back(Ok(None));
    }

    pub fn push_decode_error(&mut self, error: DecodeError) {
        self.chunks.push_back(Err(error));
    }

    pub fn reject_next_submits(&mut self, count: usize) {
        self.reject_submits = count;
    }

    pub fn fail_next_submit(&mut self, error: AudioError) {
        self.submit_error = Some(error);
    }

    pub fn push_event(&mut self, event: AudioEvent) {
        self.events.push_back(event);
    }

    pub fn submitted_len(&self) -> usize {
        self.submitted.len()
    }
}

impl Transport for FakeTransport {
    fn open(
        &mut self,
        path: &Path,
        _spec_hint: Option<Duration>,
    ) -> Result<SourceSpec, DecodeError> {
        self.opens.push(path.to_path_buf());
        self.paused = false;
        if let Some(error) = self.open_errors.pop_front() {
            return Err(error);
        }
        Ok(self.open_spec.unwrap_or(SourceSpec {
            sample_rate: 44_100,
            channels: 2,
            duration: Some(Duration::from_secs(3)),
        }))
    }

    fn seek(&mut self, to: Duration) -> Result<(), DecodeError> {
        self.seeks.push(to);
        if self.fail_seek {
            return Err(DecodeError::Corrupt("fake seek failure".into()));
        }
        self.position = to;
        Ok(())
    }

    fn pause(&mut self) {
        self.paused = true;
    }

    fn resume(&mut self) {
        self.paused = false;
    }

    fn next_chunk(&mut self, _max_frames: usize) -> Result<Option<AudioChunk>, DecodeError> {
        self.chunks.pop_front().unwrap_or(Ok(None))
    }

    fn submit(&mut self, chunk: AudioChunk) -> Result<Option<AudioChunk>, AudioError> {
        if self.reject_submits > 0 {
            self.reject_submits -= 1;
            self.rejected.push(chunk.clone());
            return Ok(Some(chunk));
        }
        if let Some(error) = self.submit_error.take() {
            return Err(error);
        }
        self.submitted.push(chunk);
        Ok(None)
    }

    fn flush(&mut self) -> Result<(), AudioError> {
        self.flushes += 1;
        Ok(())
    }

    fn set_gain(&mut self, gain: f32) {
        self.gains.push(gain);
    }

    fn position(&self) -> Duration {
        self.position
    }

    fn poll_event(&mut self) -> Option<AudioEvent> {
        self.events.pop_front()
    }

    fn close(&mut self) {
        self.closes += 1;
    }
}

// ---------------------------------------------------------------------------
// Decoder
// ---------------------------------------------------------------------------

/// Deterministic sine-wave source; never touches a file.
pub struct FakeAudioSource {
    spec: SourceSpec,
    total_frames: usize,
    cursor: usize,
    fail_after: Option<usize>,
}

impl FakeAudioSource {
    pub fn new(spec: SourceSpec, total_frames: usize) -> Self {
        Self {
            spec,
            total_frames,
            cursor: 0,
            fail_after: None,
        }
    }

    /// Return `DecodeError::Corrupt` once `cursor` reaches `frame`.
    pub fn failing_after(mut self, frame: usize) -> Self {
        self.fail_after = Some(frame);
        self
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }
}

impl AudioSource for FakeAudioSource {
    fn spec(&self) -> SourceSpec {
        self.spec
    }

    fn seek(&mut self, to: Duration) -> Result<(), DecodeError> {
        let frame = (to.as_secs_f64() * f64::from(self.spec.sample_rate)).round() as usize;
        self.cursor = frame.min(self.total_frames);
        Ok(())
    }

    fn next_chunk(&mut self, max_frames: usize) -> Result<(Vec<f32>, ChunkStatus), DecodeError> {
        if let Some(limit) = self.fail_after {
            if self.cursor >= limit {
                return Err(DecodeError::Corrupt("fake stream failure".into()));
            }
        }
        if self.cursor >= self.total_frames {
            return Ok((Vec::new(), ChunkStatus::Eof));
        }
        let frames = max_frames.min(self.total_frames - self.cursor);
        let channels = usize::from(self.spec.channels.max(1));
        let mut samples = Vec::with_capacity(frames * channels);
        for frame in 0..frames {
            let value = ((self.cursor + frame) as f32 * 0.01).sin();
            for _ in 0..channels {
                samples.push(value);
            }
        }
        self.cursor += frames;
        let status = if self.cursor >= self.total_frames {
            ChunkStatus::Eof
        } else {
            ChunkStatus::Data
        };
        Ok((samples, status))
    }
}

/// Factory opening [`FakeAudioSource`] for the configured extensions.
pub struct FakeSourceFactory {
    extensions: &'static [&'static str],
    spec: SourceSpec,
    frames: usize,
}

impl FakeSourceFactory {
    pub fn new(extensions: &'static [&'static str], spec: SourceSpec, frames: usize) -> Self {
        Self {
            extensions,
            spec,
            frames,
        }
    }
}

impl SourceFactory for FakeSourceFactory {
    fn extensions(&self) -> &'static [&'static str] {
        self.extensions
    }

    fn open(&self, _path: &Path) -> Result<Box<dyn AudioSource>, DecodeError> {
        Ok(Box::new(FakeAudioSource::new(self.spec, self.frames)))
    }
}

// ---------------------------------------------------------------------------
// Repositories
// ---------------------------------------------------------------------------

/// In-memory `LibraryRepo` + `StateRepo`; clones share their contents.
#[derive(Clone, Default)]
pub struct MemoryRepo {
    library: Arc<Mutex<Option<LibraryFile>>>,
    state: Arc<Mutex<Option<StateFile>>>,
    saves: Arc<Mutex<usize>>,
}

impl MemoryRepo {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_library(file: LibraryFile) -> Self {
        let repo = Self::new();
        repo.set_library(file);
        repo
    }

    pub fn with_state(file: StateFile) -> Self {
        let repo = Self::new();
        repo.set_state(file);
        repo
    }

    pub fn set_library(&self, file: LibraryFile) {
        *self.library.lock().expect("memory repo poisoned") = Some(file);
    }

    pub fn set_state(&self, file: StateFile) {
        *self.state.lock().expect("memory repo poisoned") = Some(file);
    }

    pub fn library(&self) -> Option<LibraryFile> {
        self.library.lock().expect("memory repo poisoned").clone()
    }

    pub fn state(&self) -> Option<StateFile> {
        self.state.lock().expect("memory repo poisoned").clone()
    }

    pub fn save_count(&self) -> usize {
        *self.saves.lock().expect("memory repo poisoned")
    }
}

impl LibraryRepo for MemoryRepo {
    fn load(&self) -> Result<LibraryFile, RepoError> {
        self.library()
            .ok_or_else(|| RepoError::Io(std::io::Error::other("memory repo is empty")))
    }

    fn save(&self, data: &LibraryFile) -> Result<(), RepoError> {
        self.set_library(data.clone());
        *self.saves.lock().expect("memory repo poisoned") += 1;
        Ok(())
    }
}

impl StateRepo for MemoryRepo {
    fn load(&self) -> Result<StateFile, RepoError> {
        self.state()
            .ok_or_else(|| RepoError::Io(std::io::Error::other("memory repo is empty")))
    }

    fn save(&self, data: &StateFile) -> Result<(), RepoError> {
        self.set_state(data.clone());
        *self.saves.lock().expect("memory repo poisoned") += 1;
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Walker and metadata
// ---------------------------------------------------------------------------

/// One scripted walk entry; converted to a real [`WalkError`] on demand.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FakeWalkEntry {
    Path(PathBuf),
    PermissionDenied(PathBuf),
    TooLong(PathBuf),
    LinkLoop(PathBuf),
    Io(PathBuf),
}

impl FakeWalkEntry {
    fn to_result(&self) -> Result<PathBuf, WalkError> {
        match self {
            Self::Path(path) => Ok(path.clone()),
            Self::PermissionDenied(path) => Err(WalkError::PermissionDenied(path.clone())),
            Self::TooLong(path) => Err(WalkError::TooLong(path.clone())),
            Self::LinkLoop(path) => Err(WalkError::LinkLoop(path.clone())),
            Self::Io(path) => Err(WalkError::Io(
                path.clone(),
                std::io::Error::other("fake walk error"),
            )),
        }
    }
}

/// Returns a fixed stream of entries, regardless of the root.
#[derive(Clone, Debug, Default)]
pub struct FakeWalker {
    entries: Arc<Vec<FakeWalkEntry>>,
}

impl FakeWalker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_paths(paths: impl IntoIterator<Item = PathBuf>) -> Self {
        Self {
            entries: Arc::new(paths.into_iter().map(FakeWalkEntry::Path).collect()),
        }
    }

    pub fn push_path(&mut self, path: impl Into<PathBuf>) {
        Arc::make_mut(&mut self.entries).push(FakeWalkEntry::Path(path.into()));
    }

    pub fn push_error(&mut self, entry: FakeWalkEntry) {
        Arc::make_mut(&mut self.entries).push(entry);
    }

    pub fn entries(&self) -> &[FakeWalkEntry] {
        &self.entries
    }
}

impl DirWalker for FakeWalker {
    fn walk(
        &self,
        _root: &Path,
    ) -> Box<dyn Iterator<Item = Result<PathBuf, WalkError>> + Send + '_> {
        let entries = Arc::clone(&self.entries);
        Box::new((0..entries.len()).map(move |index| entries[index].to_result()))
    }
}

/// Metadata reader backed by maps; unknown paths return `default_meta`.
#[derive(Clone, Debug, Default)]
pub struct FakeMetadataReader {
    metas: Arc<HashMap<PathBuf, TrackMeta>>,
    corrupt: Arc<HashSet<PathBuf>>,
    default_meta: TrackMeta,
}

impl FakeMetadataReader {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_meta(mut self, path: impl Into<PathBuf>, meta: TrackMeta) -> Self {
        Arc::make_mut(&mut self.metas).insert(path.into(), meta);
        self
    }

    pub fn with_corrupt(mut self, path: impl Into<PathBuf>) -> Self {
        Arc::make_mut(&mut self.corrupt).insert(path.into());
        self
    }

    pub fn with_default(mut self, meta: TrackMeta) -> Self {
        self.default_meta = meta;
        self
    }

    pub fn insert(&mut self, path: impl Into<PathBuf>, meta: TrackMeta) {
        Arc::make_mut(&mut self.metas).insert(path.into(), meta);
    }
}

impl MetadataReader for FakeMetadataReader {
    fn read(&self, path: &Path) -> Result<TrackMeta, MetaError> {
        if self.corrupt.contains(path) {
            return Err(MetaError::Corrupt("fake corrupt tag".into()));
        }
        Ok(self
            .metas
            .get(path)
            .cloned()
            .unwrap_or_else(|| self.default_meta.clone()))
    }
}

// ---------------------------------------------------------------------------
// Misc
// ---------------------------------------------------------------------------

/// A [`ScanId`] helper for tests that only care about the numeric value.
pub fn scan_id(value: u64) -> ScanId {
    ScanId(value)
}

/// Drain a sink's accepted chunks by submitting a fixed-size chunk count.
pub fn fill_sink(sink: &mut dyn AudioSink, chunks: usize) -> usize {
    let mut accepted = 0;
    for _ in 0..chunks {
        if sink
            .submit(vec![0.0; 4].into_boxed_slice())
            .expect("submit")
            .is_none()
        {
            accepted += 1;
        }
    }
    accepted
}
