//! ASF (`.wma`) metadata: duration and the common Content Description tags.
//!
//! WMA decoding needs Media Foundation, but scanning must stay cheap and free of
//! COM. The ASF header carries everything the scanner needs:
//!
//! * `File Properties Object`: `play duration` (100 ns) minus `preroll` (ms);
//! * `Content Description Object`: title, author (artist);
//! * `Extended Content Description Object`: `WM/AlbumTitle` and friends.
//!
//! Only the header is read (capped at 4 MiB); packet data is never touched.

use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::time::Duration;

use music_core::error::MetaError;
use music_core::model::TrackMeta;
use music_core::ports::MetadataReader;

/// `75B22630-668E-11CF-A6D9-00AA0062CE6C`, little-endian byte order.
const HEADER_GUID: [u8; 16] = [
    0x30, 0x26, 0xb2, 0x75, 0x8e, 0x66, 0xcf, 0x11, 0xa6, 0xd9, 0x00, 0xaa, 0x00, 0x62, 0xce, 0x6c,
];
/// `8CABDCA1-A947-11CF-8EE4-00C00C205365`.
const FILE_PROPERTIES_GUID: [u8; 16] = [
    0xa1, 0xdc, 0xab, 0x8c, 0x47, 0xa9, 0xcf, 0x11, 0x8e, 0xe4, 0x00, 0xc0, 0x0c, 0x20, 0x53, 0x65,
];
/// `75B22633-668E-11CF-A6D9-00AA0062CE6C`.
const CONTENT_DESCRIPTION_GUID: [u8; 16] = [
    0x33, 0x26, 0xb2, 0x75, 0x8e, 0x66, 0xcf, 0x11, 0xa6, 0xd9, 0x00, 0xaa, 0x00, 0x62, 0xce, 0x6c,
];
/// `D2D0A440-E307-11D2-97F0-00A0C95EA850`.
const EXTENDED_CONTENT_GUID: [u8; 16] = [
    0x40, 0xa4, 0xd0, 0xd2, 0x07, 0xe3, 0xd2, 0x11, 0x97, 0xf0, 0x00, 0xa0, 0xc9, 0x5e, 0xa8, 0x50,
];

/// Header cap: a legitimate ASF header is a few KiB; the biggest seen with
/// large picture/metadata objects stays far below this.
const MAX_HEADER: u64 = 4 << 20;

/// Reads ASF/WMA duration and tags for the library scanner.
#[derive(Clone, Copy, Debug, Default)]
pub struct AsfReader;

impl AsfReader {
    pub const fn new() -> Self {
        Self
    }
}

impl MetadataReader for AsfReader {
    fn duration(&self, path: &Path) -> Option<Duration> {
        parse(path).ok().and_then(|info| info.duration)
    }

    fn read(&self, path: &Path) -> Result<TrackMeta, MetaError> {
        let info = parse(path)?;
        if info.title.is_none() && info.artist.is_none() && info.album.is_none() {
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
struct AsfInfo {
    duration: Option<Duration>,
    title: Option<String>,
    artist: Option<String>,
    album: Option<String>,
}

fn parse(path: &Path) -> Result<AsfInfo, MetaError> {
    let mut file = File::open(path)?;
    let file_len = file.metadata()?.len();
    if file_len < 30 {
        return Err(MetaError::Corrupt(
            "ASF header shorter than 30 bytes".to_owned(),
        ));
    }

    let mut header = [0u8; 30];
    read_exact(&mut file, &mut header, "ASF header")?;
    if header[..16] != HEADER_GUID {
        return Err(MetaError::Corrupt("not an ASF/WMA file".to_owned()));
    }
    let header_size = u64::from_le_bytes(header[16..24].try_into().unwrap());
    let object_count = u32::from_le_bytes(header[24..28].try_into().unwrap());
    if !(30..=file_len).contains(&header_size) {
        return Err(MetaError::Corrupt(format!(
            "ASF header size {header_size} outside file ({file_len} bytes)"
        )));
    }

    let body_len = (header_size - 30).min(MAX_HEADER) as usize;
    let mut body = vec![0u8; body_len];
    read_exact(&mut file, &mut body, "ASF header body")?;
    if u64::try_from(body_len).unwrap_or(u64::MAX) < header_size - 30 {
        return Err(MetaError::Corrupt("ASF header too large".to_owned()));
    }

    let mut info = AsfInfo::default();
    let mut pos = 0usize;
    for _ in 0..object_count {
        if pos + 24 > body.len() {
            break;
        }
        let guid = &body[pos..pos + 16];
        let size = u64::from_le_bytes(body[pos + 16..pos + 24].try_into().unwrap());
        if size < 24 {
            return Err(MetaError::Corrupt(
                "ASF object shorter than its header".to_owned(),
            ));
        }
        let end = usize::try_from(size)
            .ok()
            .and_then(|size| pos.checked_add(size))
            .ok_or_else(|| MetaError::Corrupt("ASF object size overflows".to_owned()))?;
        let end = end.min(body.len());
        let payload = &body[pos + 24..end];

        if guid == FILE_PROPERTIES_GUID {
            read_file_properties(payload, &mut info);
        } else if guid == CONTENT_DESCRIPTION_GUID {
            read_content_description(payload, &mut info)?;
        } else if guid == EXTENDED_CONTENT_GUID {
            read_extended_content(payload, &mut info);
        }
        pos = end;
    }
    Ok(info)
}

/// `payload[40..48]` is play duration, `payload[56..64]` is preroll in ms.
fn read_file_properties(payload: &[u8], info: &mut AsfInfo) {
    if payload.len() < 64 {
        return;
    }
    let play = u64::from_le_bytes(payload[40..48].try_into().unwrap());
    let preroll_ms = u64::from_le_bytes(payload[56..64].try_into().unwrap());
    let ticks = play.saturating_sub(preroll_ms.saturating_mul(10_000));
    if ticks > 0 {
        info.duration = Some(Duration::from_nanos(ticks.saturating_mul(100)));
    }
}

/// Five length-prefixed UTF-16 strings: title, author, copyright, description, rating.
fn read_content_description(payload: &[u8], info: &mut AsfInfo) -> Result<(), MetaError> {
    if payload.len() < 10 {
        return Err(MetaError::Corrupt(
            "ASF content description is truncated".to_owned(),
        ));
    }
    let mut lengths = [0usize; 5];
    for (index, length) in lengths.iter_mut().enumerate() {
        let offset = index * 2;
        *length = usize::from(u16::from_le_bytes(
            payload[offset..offset + 2].try_into().unwrap(),
        ));
    }
    let mut offset = 10usize;
    for (index, length) in lengths.into_iter().enumerate() {
        let end = offset.saturating_add(length).min(payload.len());
        let text = utf16(&payload[offset..end]);
        match index {
            0 => info.title = info.title.take().or(text),
            1 => info.artist = info.artist.take().or(text),
            _ => {}
        }
        offset = end;
    }
    Ok(())
}

/// Name/value descriptors; only the album and fallback title/artist matter here.
fn read_extended_content(payload: &[u8], info: &mut AsfInfo) {
    if payload.len() < 2 {
        return;
    }
    let count = usize::from(u16::from_le_bytes(payload[..2].try_into().unwrap()));
    let mut pos = 2usize;
    for _ in 0..count {
        if pos + 2 > payload.len() {
            return;
        }
        let name_len = usize::from(u16::from_le_bytes(
            payload[pos..pos + 2].try_into().unwrap(),
        ));
        pos += 2;
        let name_end = pos.saturating_add(name_len).min(payload.len());
        let name = utf16(&payload[pos..name_end]);
        pos = name_end;
        if pos + 4 > payload.len() {
            return;
        }
        let value_type = u16::from_le_bytes(payload[pos..pos + 2].try_into().unwrap());
        let value_len = usize::from(u16::from_le_bytes(
            payload[pos + 2..pos + 4].try_into().unwrap(),
        ));
        pos += 4;
        let value_end = pos.saturating_add(value_len).min(payload.len());
        let text = (value_type == 0)
            .then(|| utf16(&payload[pos..value_end]))
            .flatten();
        pos = value_end;

        match (name.as_deref(), text) {
            (Some("WM/AlbumTitle"), Some(value)) => {
                info.album = info.album.take().or(Some(value));
            }
            (Some("WM/Title" | "Title"), Some(value)) => {
                info.title = info.title.take().or(Some(value));
            }
            (Some("WM/Author" | "Author"), Some(value)) => {
                info.artist = info.artist.take().or(Some(value));
            }
            _ => {}
        }
    }
}

/// Decode a UTF-16LE string, dropping NULs/whitespace and empty results.
fn utf16(bytes: &[u8]) -> Option<String> {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    let text = String::from_utf16_lossy(&units);
    let trimmed = text.trim_matches(|c: char| c == '\0' || c.is_whitespace());
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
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
