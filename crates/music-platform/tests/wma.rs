//! Decode tests against a real 3 s WMA 9 file (44.1 kHz, stereo, 128 kbit/s).
//! The fixture was produced with the Windows Media Foundation sink writer.

use std::path::{Path, PathBuf};
use std::time::Duration;

use music_core::error::DecodeError;
use music_core::ports::{AudioSource, ChunkStatus, SourceFactory};
use music_platform::WmaFactory;

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/wma/tone.wma")
}

fn open() -> Box<dyn AudioSource> {
    WmaFactory.open(&fixture()).expect("fixture should open")
}

fn drain(source: &mut dyn AudioSource) -> Vec<f32> {
    let mut out = Vec::new();
    loop {
        let (chunk, status) = source.next_chunk(4096).expect("decode");
        out.extend_from_slice(&chunk);
        if status == ChunkStatus::Eof {
            return out;
        }
    }
}

#[test]
fn wma_decodes_at_the_source_rate_and_channel_count() {
    let mut source = open();
    let spec = source.spec();
    assert_eq!(spec.sample_rate, 44_100);
    assert_eq!(spec.channels, 2);
    let duration = spec.duration.expect("duration");
    assert!(
        (2_900..=3_200).contains(&duration.as_millis()),
        "duration was {duration:?}"
    );

    let (first, status) = source.next_chunk(4096).expect("first chunk");
    assert_eq!(status, ChunkStatus::Data);
    assert_eq!(first.len(), 4096 * 2, "whole frames only");
    assert!(first.iter().any(|sample| sample.abs() > 0.05));

    let rest = drain(source.as_mut());
    let frames = (first.len() + rest.len()) / 2;
    let seconds = frames as f64 / 44_100.0;
    assert!((2.7..=3.2).contains(&seconds), "decoded {seconds:.3} s");
}

#[test]
fn seek_mid_stream_skips_the_beginning() {
    let mut source = open();
    source
        .seek(Duration::from_millis(1_500))
        .expect("seek should work");

    let mut frames = 0usize;
    loop {
        let (chunk, status) = source.next_chunk(4096).expect("decode after seek");
        frames += chunk.len() / 2;
        if status == ChunkStatus::Eof {
            break;
        }
    }
    let seconds = frames as f64 / 44_100.0;
    assert!(
        (1.2..=1.7).contains(&seconds),
        "after a 1.5 s seek, decoded {seconds:.3} s"
    );
}

#[test]
fn seek_to_zero_starts_at_the_beginning() {
    let mut source = open();
    let (before, _) = source.next_chunk(1024).expect("decode");
    source.seek(Duration::ZERO).expect("seek to zero");
    let (after, _) = source.next_chunk(1024).expect("decode after seek");
    assert!(!before.is_empty());
    assert_eq!(after.len(), before.len());
}

#[test]
fn the_factory_rejects_other_extensions() {
    let result = WmaFactory.open(Path::new("song.mp3"));
    assert!(matches!(
        result,
        Err(DecodeError::UnsupportedFormat(extension)) if extension == "mp3"
    ));
}

#[test]
fn a_missing_file_fails_without_panicking() {
    assert!(WmaFactory.open(Path::new("does-not-exist.wma")).is_err());
}
