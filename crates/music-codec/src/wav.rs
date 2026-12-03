//! WAV (`SourceFactory` + metadata) built on the shared symphonia source.
//!
//! Decoding (PCM 8/16/24/32-bit, float, WAVE_FORMAT_EXTENSIBLE) is symphonia's job; this module
//! adds the file-extension gate and a small RIFF reader for duration and tags. Duration comes
//! from the `data` chunk size and `fmt ` byte rate, which is exact for PCM and available without
//! decoding the file. Tags may live in `LIST/INFO`, an embedded `id3 ` chunk, or both.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::Duration;

use id3::{Tag, TagLike};

use music_core::error::{DecodeError, MetaError};
use music_core::model::TrackMeta;
use music_core::ports::{AudioSource, MetadataReader, SourceFactory};

use crate::symphonia_source::SymphoniaSource;
use crate::tags::{first_artist, tag_text};

/// `SourceFactory` for WAV files.
#[derive(Clone, Copy, Debug, Default)]
pub struct WavFactory;

impl WavFactory {
    pub const fn new() -> Self {
        Self
    }
}

impl SourceFactory for WavFactory {
    fn extensions(&self) -> &'static [&'static str] {
        &["wav"]
    }

    fn open(&self, path: &Path) -> Result<Box<dyn AudioSource>, DecodeError> {
        let extension = path
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or_default();
        if !extension.eq_ignore_ascii_case("wav") {
            return Err(DecodeError::UnsupportedFormat(extension.to_owned()));
        }
        SymphoniaSource::open(path, "wav", false)
            .map(|source| Box::new(source) as Box<dyn AudioSource>)
    }
}

/// One open WAV stream, decoded to interleaved `f32`.
pub type WavSource = SymphoniaSource;

/// Reads WAV duration plus `LIST/INFO` and embedded-ID3 tags for the scanner.
#[derive(Clone, Copy, Debug, Default)]
pub struct WavReader;

impl WavReader {
    pub const fn new() -> Self {
        Self
    }
}

impl MetadataReader for WavReader {
    fn duration(&self, path: &Path) -> Option<Duration> {
        parse(path).ok().and_then(|info| info.duration)
    }

    fn read(&self, path: &Path) -> Result<TrackMeta, MetaError> {
        let mut info = parse(path)?;
        // A WAV may carry both `LIST/INFO` and a proper ID3 chunk. ExactAudioCopy,
        // for one, writes `????` into INFO and the real Unicode text into `id3 `.
        // `Tag::read_from_path` understands the WAV chunk layout; prefer its
        // fields, falling back per field when the ID3 tag omits one.
        if let Ok(tag) = Tag::read_from_path(path) {
            prefer_tag(&mut info.title, tag_text(tag.title()));
            prefer_tag(&mut info.artist, first_artist(&tag));
            prefer_tag(&mut info.album, tag_text(tag.album()));
        }
        let has_tags = info.title.is_some() || info.artist.is_some() || info.album.is_some();
        if !has_tags {
            return Err(MetaError::NoTag);
        }
        Ok(TrackMeta {
            title: info.title,
            artist: info.artist,
            album: info.album,
            duration: info.duration,
        })
    }
}

#[derive(Debug, Default)]
struct WavInfo {
    duration: Option<Duration>,
    title: Option<String>,
    artist: Option<String>,
    album: Option<String>,
}

/// Parse the RIFF chunks we care about. Anything structurally impossible is `Corrupt`; damaged
/// tags never fail the file (they are simply ignored).
fn parse(path: &Path) -> Result<WavInfo, MetaError> {
    let mut file = File::open(path)?;
    let file_len = file.metadata()?.len();
    let mut header = [0u8; 12];
    read_exact(&mut file, &mut header, "RIFF header")?;
    if &header[..4] != b"RIFF" || &header[8..12] != b"WAVE" {
        return Err(MetaError::Corrupt("not a RIFF/WAVE file".to_owned()));
    }

    let mut info = WavInfo::default();
    let mut byte_rate = 0u32;
    let mut block_align = 0u16;
    let mut sample_rate = 0u32;
    let mut data_bytes = None;

    let mut pos = 12u64;
    while pos + 8 <= file_len {
        file.seek(SeekFrom::Start(pos))?;
        let mut chunk = [0u8; 8];
        read_exact(&mut file, &mut chunk, "chunk header")?;
        let id = &chunk[..4];
        let size = u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
        let body = pos + 8;
        let end = body.saturating_add(u64::from(size));

        match id {
            b"fmt " => {
                let take = size.min(64).min((file_len - body) as u32) as usize;
                let mut buf = vec![0u8; take];
                read_exact(&mut file, &mut buf, "fmt chunk")?;
                if take >= 16 {
                    let channels = u16::from_le_bytes([buf[2], buf[3]]);
                    sample_rate = u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]);
                    byte_rate = u32::from_le_bytes([buf[8], buf[9], buf[10], buf[11]]);
                    block_align = u16::from_le_bytes([buf[12], buf[13]]);
                    if channels == 0 || sample_rate == 0 {
                        return Err(MetaError::Corrupt(
                            "fmt chunk has no channels/rate".to_owned(),
                        ));
                    }
                } else {
                    return Err(MetaError::Corrupt("short fmt chunk".to_owned()));
                }
            }
            b"data" => {
                // A bogus declared size must not invent minutes of silence.
                data_bytes = Some(u64::from(size).min(file_len.saturating_sub(body)));
            }
            b"LIST" if size >= 4 => {
                let take = u64::from(size)
                    .min(file_len.saturating_sub(body))
                    .min(1 << 20) as usize;
                let mut buf = vec![0u8; take];
                read_exact(&mut file, &mut buf, "LIST chunk")?;
                if &buf[..4] == b"INFO" {
                    read_info(&buf[4..], &mut info);
                }
            }
            _ => {}
        }

        if end > file_len {
            break;
        }
        // Chunks are word-aligned; a trailing pad byte is not counted in `size`.
        pos = end + (u64::from(size) & 1);
    }

    if let Some(bytes) = data_bytes {
        let per_second = if byte_rate > 0 {
            u64::from(byte_rate)
        } else {
            u64::from(block_align) * u64::from(sample_rate)
        };
        if let Some(micros) = bytes.saturating_mul(1_000_000).checked_div(per_second) {
            info.duration = Some(Duration::from_micros(micros));
        }
    }
    Ok(info)
}

/// Parse the sub-chunks inside a `LIST/INFO` body.
fn read_info(body: &[u8], info: &mut WavInfo) {
    let mut pos = 0usize;
    while pos + 8 <= body.len() {
        let id = &body[pos..pos + 4];
        let size = u32::from_le_bytes([body[pos + 4], body[pos + 5], body[pos + 6], body[pos + 7]])
            as usize;
        let start = pos + 8;
        let end = start.saturating_add(size).min(body.len());
        let value = decode_text(&body[start..end]);
        match id {
            b"INAM" => info.title = info.title.take().or(value),
            b"IART" => info.artist = info.artist.take().or(value),
            b"IPRD" => info.album = info.album.take().or(value),
            _ => {}
        }
        pos = end + (size & 1);
    }
}

fn read_exact(file: &mut File, buf: &mut [u8], what: &str) -> Result<(), MetaError> {
    file.read_exact(buf).map_err(|err| {
        if err.kind() == std::io::ErrorKind::UnexpectedEof {
            MetaError::Corrupt(format!("truncated {what}"))
        } else {
            MetaError::Io(err)
        }
    })
}

fn decode_text(raw: &[u8]) -> Option<String> {
    // `LIST/INFO` values declare no encoding; Chinese files carry GBK there. Decoding as
    // UTF-8 lossy (the old behaviour) turned every such title into `U+FFFD` and threw the
    // bytes away, so the shared policy in `text` reads them before anything is lost.
    let text = crate::text::decode(raw)?;
    let trimmed = text.trim_matches(|c: char| c == '\0' || c.is_whitespace());
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// Replace a LIST/INFO field with the ID3 one unless ID3 only carries the
/// `????` placeholder some rippers write when they cannot encode the text.
fn prefer_tag(current: &mut Option<String>, candidate: Option<String>) {
    let Some(candidate) = candidate else {
        return;
    };
    let placeholder = candidate.chars().all(|ch| ch == '?' || ch.is_whitespace());
    if !placeholder || current.is_none() {
        *current = Some(candidate);
    }
}
