//! End-to-end behaviour of the MP3 factory, source and tag reader against the checked-in
//! fixtures and the long reference file (`raw/test2.mp3`, 262.743 s).

use std::path::{Path, PathBuf};
use std::time::Duration;

use music_codec::{Id3Reader, Mp3Factory, SkipId3Source};
use music_core::error::{DecodeError, MetaError};
use music_core::ports::{AudioSource, ChunkStatus, MetadataReader, SourceFactory};
use sha2::{Digest, Sha256};
use symphonia::core::io::MediaSource;

const SAMPLE_RATE: u32 = 44_100;
const CHANNELS: usize = 2;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn fixture(name: &str) -> PathBuf {
    root().join("tests/fixtures/lib").join(name)
}

fn raw() -> PathBuf {
    root().join("raw/test2.mp3")
}

/// The long reference track is deliberately not in the repository (see `.gitignore`).
/// Golden tests that need it skip on a fresh checkout instead of failing.
fn raw_available() -> bool {
    let path = raw();
    if path.exists() {
        true
    } else {
        eprintln!("skipping: {} is not in this checkout", path.display());
        false
    }
}

fn open(path: &Path) -> Box<dyn AudioSource> {
    Mp3Factory.open(path).expect("fixture should open")
}

/// A test-side reader that consumes whole chunks without losing samples that overshoot a
/// requested frame count (important when two consecutive takes must be contiguous).
struct Feed {
    source: Box<dyn AudioSource>,
    buffer: Vec<f32>,
    pos: usize,
    eof: bool,
}

impl Feed {
    fn new(source: Box<dyn AudioSource>) -> Self {
        Self {
            source,
            buffer: Vec::new(),
            pos: 0,
            eof: false,
        }
    }

    fn take(&mut self, frames: usize) -> Vec<f32> {
        let channels = self.source.spec().channels as usize;
        let mut out = Vec::with_capacity(frames * channels);
        while out.len() < frames * channels {
            if self.pos == self.buffer.len() {
                let (chunk, status) = self.source.next_chunk(8192).expect("decode must not fail");
                self.buffer = chunk;
                self.pos = 0;
                if status == ChunkStatus::Eof {
                    self.eof = true;
                }
                if self.buffer.is_empty() {
                    break;
                }
            }
            let available = (self.buffer.len() - self.pos) / channels;
            let need = (frames * channels - out.len()) / channels;
            let count = available.min(need);
            let start = self.pos;
            let end = start + count * channels;
            out.extend_from_slice(&self.buffer[start..end]);
            self.pos = end;
        }
        out
    }

    fn read_all(&mut self) -> Vec<f32> {
        let mut out = Vec::new();
        loop {
            let chunk = self.take(8192);
            if chunk.is_empty() {
                break;
            }
            out.extend_from_slice(&chunk);
        }
        out
    }
}

fn sha256_f32(samples: &[f32]) -> String {
    let mut hasher = Sha256::new();
    for sample in samples {
        hasher.update(sample.to_le_bytes());
    }
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[test]
fn raw_probe_reports_the_measured_format() {
    if !raw_available() {
        return;
    }
    let source = open(&raw());
    let spec = source.spec();
    assert_eq!(spec.sample_rate, 44_100);
    assert_eq!(spec.channels, 2);
    let duration = spec.duration.expect("Xing header gives an exact duration");
    // 11 586 958 frames / 44 100 = 262.74281 s; the ticket states it rounded to 262.743 s.
    assert_eq!((duration.as_secs_f64() * 1000.0).round() as u64, 262_743);
    assert_eq!(duration.as_millis(), 262_742);
}

/// sha256 of the first 5.000 s (220 500 frames) of interleaved f32 little-endian samples,
/// decoded from `raw/test2.mp3` on this implementation. The value is a regression lock on the
/// decoder + PCM conversion path, not a claim about the encoder.
const FIRST_5S_SHA256: &str = "1c9d0a743786ebb7a3d4af49c5320cb21279510da15fa6974bca222ab66a633e";

#[test]
fn first_five_seconds_match_the_pcm_golden() {
    if !raw_available() {
        return;
    }
    let mut feed = Feed::new(open(&raw()));
    let samples = feed.take((5 * SAMPLE_RATE) as usize);
    assert_eq!(samples.len(), (5 * SAMPLE_RATE) as usize * CHANNELS);
    let digest = sha256_f32(&samples);
    println!("first-5s sha256 = {digest}");
    assert_eq!(digest, FIRST_5S_SHA256);
}

#[test]
fn seek_30s_lands_within_50ms() {
    if !raw_available() {
        return;
    }
    const TARGET_SECONDS: u64 = 30;
    const TARGET_FRAME: usize = (TARGET_SECONDS as usize) * SAMPLE_RATE as usize;
    const WINDOW_FRAMES: usize = 5_000;
    const CHECK_FRAMES: usize = 1_024;
    // `seek` pre-rolls one second, so the samples at the target are already settled.
    const WARMUP_FRAMES: usize = 0;

    // Reference samples from the beginning of the stream, with a window around 30 s so the
    // measured offset can be found even if the seek is slightly early or late.
    let mut reference = Feed::new(open(&raw()));
    reference.take(TARGET_FRAME - WINDOW_FRAMES);
    let window = reference.take(WINDOW_FRAMES * 2);

    let mut source = open(&raw());
    source.seek(Duration::from_secs(TARGET_SECONDS)).unwrap();
    let actual = Feed::new(source).take(WARMUP_FRAMES + CHECK_FRAMES);

    let probe = &actual[WARMUP_FRAMES * CHANNELS..(WARMUP_FRAMES + CHECK_FRAMES) * CHANNELS];
    let mut found: Option<usize> = None;
    for frame in (TARGET_FRAME - WINDOW_FRAMES)
        ..=(TARGET_FRAME + WINDOW_FRAMES - WARMUP_FRAMES - CHECK_FRAMES)
    {
        let window_frame = frame - (TARGET_FRAME - WINDOW_FRAMES) + WARMUP_FRAMES;
        let start = window_frame * CHANNELS;
        if window[start..start + probe.len()] == *probe {
            found = Some(frame);
            break;
        }
    }
    let found = found.expect("seeked output must occur in the reference stream near 30 s");
    let error_frames = found as i64 - TARGET_FRAME as i64;
    let error_ms = error_frames as f64 * 1000.0 / f64::from(SAMPLE_RATE);
    println!("seek(30s) error = {error_ms:+.3} ms ({error_frames:+} frames)");

    assert!(
        error_ms.abs() <= 50.0,
        "seek(30s) error {error_ms:+.3} ms exceeds 50 ms"
    );
    // Our decode-and-discard should be sample-exact, not merely within tolerance.
    assert_eq!(
        error_frames, 0,
        "seek should land exactly on the target frame"
    );
}

#[test]
fn seek_to_start_is_sample_exact() {
    if !raw_available() {
        return;
    }
    let mut reference = Feed::new(open(&raw()));
    let expected = reference.take(2_048);

    let mut source = open(&raw());
    source.seek(Duration::ZERO).unwrap();
    let actual = Feed::new(source).take(2_048);
    assert_eq!(actual, expected, "seek(0) must reproduce the stream start");
}

#[test]
fn bad_id3_still_plays_via_the_skip_retry() {
    let mut feed = Feed::new(open(&fixture("12-bad-id3.mp3")));
    let samples = feed.read_all();
    assert!(
        !samples.is_empty(),
        "audio behind the corrupt tag must play"
    );
    assert_eq!(samples.len() % CHANNELS, 0);
}

#[test]
fn truncated_file_ends_with_eof_and_no_error() {
    let mut source = open(&fixture("11-truncated.mp3"));
    let mut total = 0usize;
    loop {
        let (chunk, status) = source.next_chunk(1024).expect("truncation is a clean EOF");
        total += chunk.len();
        assert_eq!(chunk.len() % CHANNELS, 0);
        if status == ChunkStatus::Eof {
            assert!(chunk.is_empty(), "Eof is reported with an empty chunk");
            break;
        }
    }
    assert!(total > 0, "the playable prefix must not be empty");
}

#[test]
fn garbage_body_fails_to_probe() {
    assert!(Mp3Factory.open(&fixture("13-garbage.mp3")).is_err());
}

#[test]
fn unknown_extension_is_unsupported_format() {
    let err = match Mp3Factory.open(Path::new("album/track.flac")) {
        Ok(_) => panic!("non-mp3 must be rejected"),
        Err(err) => err,
    };
    assert!(matches!(
        err,
        DecodeError::UnsupportedFormat(ext) if ext == "flac"
    ));
}

#[test]
fn untagged_file_is_not_corrupt() {
    let err = Id3Reader.read(&fixture("10-noid3.mp3")).unwrap_err();
    assert!(matches!(err, MetaError::NoTag));
}

#[test]
fn chinese_utf8_tags_are_read() {
    let meta = Id3Reader.read(&fixture("01-qingtian.mp3")).unwrap();
    assert_eq!(meta.title.as_deref(), Some("晴天"));
    assert_eq!(meta.artist.as_deref(), Some("周杰伦"));
    assert_eq!(meta.album.as_deref(), Some("叶惠美"));
    // The scanner now estimates length from the first frame (~0.52 s fixture).
    let duration = meta.duration.expect("estimated duration");
    assert!(
        (duration.as_secs_f64() - 0.522).abs() < 0.1,
        "unexpected duration {duration:?}"
    );
}

#[test]
fn corrupt_tag_is_reported_as_corrupt() {
    let err = Id3Reader.read(&fixture("12-bad-id3.mp3")).unwrap_err();
    assert!(matches!(err, MetaError::Corrupt(_)));
}

fn id3_size(bytes: &[u8]) -> Option<usize> {
    if bytes.get(0..3)? != b"ID3" {
        return None;
    }
    let mut size = 0usize;
    for &byte in bytes.get(6..10)? {
        size = (size << 7) | usize::from(byte & 0x7f);
    }
    Some(size)
}

#[test]
fn skip_source_starts_at_the_first_mpeg_frame() {
    for name in ["01-qingtian.mp3", "12-bad-id3.mp3"] {
        let path = fixture(name);
        let bytes = std::fs::read(&path).unwrap();
        let mut source = SkipId3Source::new(Box::new(std::io::Cursor::new(bytes.clone()))).unwrap();
        let start = source.data_start() as usize;
        if name == "01-qingtian.mp3" {
            assert_eq!(Some(start), id3_size(&bytes).map(|size| 10 + size));
        }
        let mut header = [0u8; 2];
        std::io::Read::read_exact(&mut source, &mut header).unwrap();
        assert_eq!(header[0], 0xff, "{name} must start at an MPEG sync");
        assert_eq!(header[1] & 0xe0, 0xe0);
        assert_eq!(
            source.byte_len(),
            Some((bytes.len() - start) as u64),
            "byte_len must be relative to the visible stream"
        );
    }
}

#[test]
fn next_chunk_honours_the_frame_limit() {
    let mut source = open(&fixture("02-yekong.mp3"));
    for limit in [1usize, 7, 128, 1152, 4096] {
        let (chunk, _) = source.next_chunk(limit).unwrap();
        assert!(chunk.len() <= limit * CHANNELS);
        assert_eq!(chunk.len() % CHANNELS, 0);
    }
    // A zero-frame request is legal and must not decode or split anything.
    let (chunk, status) = source.next_chunk(0).unwrap();
    assert!(chunk.is_empty());
    assert_eq!(status, ChunkStatus::Data);
}
