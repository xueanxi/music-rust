//! MP3 (`SourceFactory`) built on the shared symphonia source.
//!
//! MP3 needs one thing WAV does not: when the ID3v2 tag is corrupt, symphonia can reject the
//! whole file even though the audio frames behind the tag are fine. `Mp3Factory` retries once
//! with the tag hidden (`skip_id3`) before giving up (decisions.md T17).

use std::fs::File;
use std::io::Read;
use std::path::Path;

use music_core::error::DecodeError;
use music_core::ports::{AudioSource, SourceFactory};

use crate::symphonia_source::SymphoniaSource;

/// `SourceFactory` for MP3 files.
#[derive(Clone, Copy, Debug, Default)]
pub struct Mp3Factory;

impl Mp3Factory {
    pub const fn new() -> Self {
        Self
    }
}

impl SourceFactory for Mp3Factory {
    fn extensions(&self) -> &'static [&'static str] {
        &["mp3"]
    }

    fn open(&self, path: &Path) -> Result<Box<dyn AudioSource>, DecodeError> {
        let extension = path
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or_default();
        if !extension.eq_ignore_ascii_case("mp3") {
            return Err(DecodeError::UnsupportedFormat(extension.to_owned()));
        }

        match open_source(path, false) {
            Ok(source) => Ok(Box::new(source)),
            Err(first) => {
                // decisions.md T17: a corrupt ID3 tag must not cost us the audio behind it.
                // Retry exactly once with the tag hidden, and only for the two failures that a
                // bad tag actually produces.
                let retryable =
                    matches!(first, DecodeError::Corrupt(_) | DecodeError::UnexpectedEof);
                if retryable && starts_with_id3(path) {
                    open_source(path, true).map(|source| Box::new(source) as Box<dyn AudioSource>)
                } else {
                    Err(first)
                }
            }
        }
    }
}

fn starts_with_id3(path: &Path) -> bool {
    let mut magic = [0u8; 3];
    File::open(path)
        .and_then(|mut file| file.read_exact(&mut magic))
        .is_ok()
        && &magic == b"ID3"
}

fn open_source(path: &Path, skip_id3: bool) -> Result<SymphoniaSource, DecodeError> {
    SymphoniaSource::open(path, "mp3", skip_id3)
}

/// One open MP3 stream, decoded to interleaved `f32`.
pub type Mp3Source = SymphoniaSource;

#[cfg(test)]
mod tests {
    use super::*;
    use music_core::ports::ChunkStatus;
    use std::path::PathBuf;

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/lib")
            .join(name)
    }

    #[test]
    fn unknown_extension_is_rejected_before_opening() {
        let result = Mp3Factory.open(Path::new("does-not-exist.wav"));
        assert!(matches!(
            result,
            Err(DecodeError::UnsupportedFormat(ext)) if ext == "wav"
        ));
    }

    #[test]
    fn corrupt_id3_requires_the_skip_retry() {
        let path = fixture("12-bad-id3.mp3");
        match open_source(&path, false) {
            Err(DecodeError::Corrupt(_) | DecodeError::UnexpectedEof) => {}
            Err(other) => panic!("expected a probe failure that triggers the retry, got {other}"),
            Ok(_) => panic!("12-bad-id3 must fail a direct probe"),
        }
        let mut source = open_source(&path, true).expect("skip retry must open the audio");
        let (chunk, _) = source.next_chunk(1_024).unwrap();
        assert!(!chunk.is_empty());
    }

    #[test]
    fn garbage_body_fails_to_probe() {
        let result = Mp3Factory.open(&fixture("13-garbage.mp3"));
        assert!(result.is_err(), "13-garbage must not probe");
    }

    #[test]
    fn chunking_never_splits_a_frame() {
        let mut source = Mp3Factory.open(&fixture("01-qingtian.mp3")).unwrap();
        let spec = source.spec();
        let channels = spec.channels as usize;

        let (first, status) = source.next_chunk(100).unwrap();
        assert_eq!(status, ChunkStatus::Data);
        assert_eq!(first.len(), 100 * channels);

        let (second, _) = source.next_chunk(3).unwrap();
        assert_eq!(second.len(), 3 * channels);

        let mut total = first.len() + second.len();
        loop {
            let (chunk, status) = source.next_chunk(64).unwrap();
            assert_eq!(chunk.len() % channels, 0);
            total += chunk.len();
            if status == ChunkStatus::Eof {
                assert!(chunk.is_empty());
                break;
            }
        }
        assert!(total > 0);
    }
}
