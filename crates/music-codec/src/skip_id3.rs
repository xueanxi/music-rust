//! A `MediaSource` that hides a leading ID3v2 tag from symphonia.
//!
//! symphonia 0.6 folds ID3 parsing into format probing: one malformed tag makes `probe()` fail
//! with no `FormatReader` at all, even though the audio frames behind the tag are intact
//! (decisions.md T17). The player's first probe is the normal one; if it fails with
//! `Corrupt`/`UnexpectedEof` on a file that starts with `ID3`, `Mp3Factory` retries once through
//! this wrapper.
//!
//! The wrapper parses the 10-byte ID3v2 header and its syncsafe size and starts the stream at
//! `10 + size` (plus a 10-byte footer when the footer flag is set). If that offset is past EOF
//! the declared size is unusable — `tests/fixtures/lib/12-bad-id3.mp3` inflates it to `2^28-1`
//! — so it falls back to scanning for the first run of three consecutive MPEG-1 Layer III frame
//! headers. That is the only case where the tag size is not trusted.
//!
//! Positions exposed through `MediaSource` are relative to the start of the data, so a
//! `MediaSourceStream` sees a normal stream whose byte zero is the first MPEG frame.

use std::io::{self, Read, Seek, SeekFrom};

use symphonia::core::io::MediaSource;

const ID3_HEADER_LEN: u64 = 10;
const ID3_FOOTER_LEN: u64 = 10;
/// Bound the sync-scan fallback so a hostile header cannot make opening a file unbounded.
const MAX_SYNC_SCAN: u64 = 4 * 1024 * 1024;
/// Three MPEG-1 Layer III frames are at most 3 * 1441 bytes; keep enough overlap between chunks.
const SYNC_OVERLAP: usize = 8 * 1024;

/// Wraps a seekable `MediaSource`, skipping a leading ID3v2 tag.
pub struct SkipId3Source {
    inner: Box<dyn MediaSource>,
    /// Absolute offset of the first audio byte in the inner source.
    start: u64,
    /// Length of the visible stream (inner length minus `start`).
    len: Option<u64>,
    /// Current position relative to `start`.
    pos: u64,
}

impl SkipId3Source {
    /// Inspect `inner` for a leading ID3v2 tag and position it at the first audio byte.
    pub fn new(mut inner: Box<dyn MediaSource>) -> io::Result<Self> {
        let inner_len = inner.byte_len();
        let start = match inner_len {
            Some(len) => id3_data_start(inner.as_mut(), len)?,
            None => 0,
        };
        let len = inner_len.map(|len| len.saturating_sub(start));
        inner.seek(SeekFrom::Start(start))?;

        Ok(Self {
            inner,
            start,
            len,
            pos: 0,
        })
    }

    /// Absolute byte offset of the first audio byte.
    pub fn data_start(&self) -> u64 {
        self.start
    }
}

impl Read for SkipId3Source {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let read = self.inner.read(buf)?;
        self.pos = self.pos.saturating_add(read as u64);
        Ok(read)
    }
}

impl Seek for SkipId3Source {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        let target = match from {
            SeekFrom::Start(offset) => offset,
            SeekFrom::Current(delta) => {
                if delta < 0 {
                    self.pos
                        .checked_sub(delta.unsigned_abs())
                        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?
                } else {
                    self.pos.saturating_add(delta as u64)
                }
            }
            SeekFrom::End(delta) => {
                let len = self
                    .len
                    .ok_or_else(|| io::Error::from(io::ErrorKind::Unsupported))?;
                if delta < 0 {
                    len.checked_sub(delta.unsigned_abs())
                        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?
                } else {
                    len.saturating_add(delta as u64)
                }
            }
        };

        self.inner
            .seek(SeekFrom::Start(self.start.saturating_add(target)))?;
        self.pos = target;
        Ok(target)
    }
}

impl MediaSource for SkipId3Source {
    fn is_seekable(&self) -> bool {
        self.inner.is_seekable()
    }

    fn byte_len(&self) -> Option<u64> {
        self.len
    }
}

/// Returns the absolute offset of the first audio byte, or 0 when the stream is not ID3-tagged.
fn id3_data_start(inner: &mut dyn MediaSource, len: u64) -> io::Result<u64> {
    if len < ID3_HEADER_LEN {
        return Ok(0);
    }

    let mut header = [0u8; 10];
    inner.seek(SeekFrom::Start(0))?;
    inner.read_exact(&mut header)?;
    if &header[0..3] != b"ID3" {
        return Ok(0);
    }

    let size = match syncsafe_size(&header[6..10]) {
        Some(size) => size,
        // A tag with a non-syncsafe size is itself corrupt; leave the stream alone so the caller
        // sees the same failure as a direct probe.
        None => return Ok(0),
    };
    let footer = if header[5] & 0x10 != 0 {
        ID3_FOOTER_LEN
    } else {
        0
    };
    let declared_end = ID3_HEADER_LEN.saturating_add(size).saturating_add(footer);

    if declared_end <= len {
        Ok(declared_end)
    } else {
        // The header's size field is unusable (the fixture inflates it past EOF). Find the audio
        // the tag is hiding instead of seeking past the end of the file.
        find_audio_start(inner, ID3_HEADER_LEN, len).map(|offset| offset.unwrap_or(declared_end))
    }
}

fn syncsafe_size(bytes: &[u8]) -> Option<u64> {
    let mut size = 0u64;
    for &byte in bytes {
        if byte & 0x80 != 0 {
            return None;
        }
        size = (size << 7) | u64::from(byte & 0x7f);
    }
    Some(size)
}

/// Scan `inner` for the first three consecutive valid MPEG-1 Layer III frames.
fn find_audio_start(inner: &mut dyn MediaSource, from: u64, len: u64) -> io::Result<Option<u64>> {
    let end = len.min(from.saturating_add(MAX_SYNC_SCAN));
    inner.seek(SeekFrom::Start(from))?;

    let mut carry: Vec<u8> = Vec::new();
    let mut consumed = from;
    let mut chunk = vec![0u8; 64 * 1024];

    loop {
        if consumed >= end {
            break;
        }
        let want = ((end - consumed) as usize).min(chunk.len());
        let read = inner.read(&mut chunk[..want])?;
        if read == 0 {
            break;
        }
        carry.extend_from_slice(&chunk[..read]);
        consumed += read as u64;

        let base = consumed - carry.len() as u64;
        for pos in 0..carry.len() {
            if let Some(offset) = audio_at(&carry, pos) {
                return Ok(Some(base + offset as u64));
            }
        }

        if carry.len() > SYNC_OVERLAP {
            let drop = carry.len() - SYNC_OVERLAP;
            carry.drain(..drop);
        }
    }
    Ok(None)
}

/// Checks whether `data[pos..]` starts a run of three consecutive valid MPEG-1 Layer III frames.
fn audio_at(data: &[u8], pos: usize) -> Option<usize> {
    let first = frame_len_at(data, pos)?;
    let second = frame_len_at(data, pos + first)?;
    frame_len_at(data, pos + first + second)?;
    Some(pos)
}

const BITRATES_KBPS: [u32; 16] = [
    0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 0,
];
const SAMPLE_RATES: [u32; 4] = [44_100, 48_000, 32_000, 0];

/// Length of a complete MPEG-1 Layer III frame starting at `off`, if the header is valid.
fn frame_len_at(data: &[u8], off: usize) -> Option<usize> {
    let header = data.get(off..off + 4)?;
    if header[0] != 0xff || !matches!(header[1], 0xfb | 0xfa | 0xf3 | 0xf2) {
        return None;
    }
    let bits = u32::from_be_bytes([header[0], header[1], header[2], header[3]]);
    if bits >> 21 != 0x7ff {
        return None;
    }
    let version = (bits >> 19) & 0b11;
    let layer = (bits >> 17) & 0b11;
    if version != 0b11 || layer != 0b01 {
        return None;
    }
    let bitrate_index = ((bits >> 12) & 0b1111) as usize;
    let sample_rate_index = ((bits >> 10) & 0b11) as usize;
    let padding = ((bits >> 9) & 0b1) as usize;
    let bitrate = BITRATES_KBPS[bitrate_index];
    let sample_rate = SAMPLE_RATES[sample_rate_index];
    if bitrate == 0 || sample_rate == 0 {
        return None;
    }
    let frame_len = 144 * bitrate as usize * 1000 / sample_rate as usize + padding;
    off.checked_add(frame_len)
        .filter(|end| *end <= data.len())
        .map(|_| frame_len)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn syncsafe(value: u32) -> [u8; 4] {
        [
            ((value >> 21) & 0x7f) as u8,
            ((value >> 14) & 0x7f) as u8,
            ((value >> 7) & 0x7f) as u8,
            (value & 0x7f) as u8,
        ]
    }

    fn tagged(tag_body: &[u8], audio: &[u8]) -> Vec<u8> {
        let mut bytes = b"ID3\x04\x00\x00".to_vec();
        bytes.extend_from_slice(&syncsafe(tag_body.len() as u32));
        bytes.extend_from_slice(tag_body);
        bytes.extend_from_slice(audio);
        bytes
    }

    #[test]
    fn skips_a_normal_tag_and_keeps_lengths_relative() {
        let audio = b"mpeg-data";
        let bytes = tagged(b"TIT2....", audio);
        let mut source = SkipId3Source::new(Box::new(Cursor::new(bytes.clone()))).unwrap();
        assert_eq!(source.data_start() as usize, bytes.len() - audio.len());
        assert_eq!(source.byte_len(), Some(audio.len() as u64));
        assert!(source.is_seekable());

        let mut out = Vec::new();
        source.read_to_end(&mut out).unwrap();
        assert_eq!(out, audio);

        assert_eq!(source.seek(SeekFrom::Start(0)).unwrap(), 0);
        let mut first = [0u8; 4];
        source.read_exact(&mut first).unwrap();
        assert_eq!(&first, b"mpeg");
        assert_eq!(
            source.seek(SeekFrom::End(-1)).unwrap(),
            audio.len() as u64 - 1
        );
    }

    #[test]
    fn a_stream_without_a_tag_is_untouched() {
        let bytes = b"not an id3 file".to_vec();
        let mut source = SkipId3Source::new(Box::new(Cursor::new(bytes.clone()))).unwrap();
        assert_eq!(source.data_start(), 0);
        assert_eq!(source.byte_len(), Some(bytes.len() as u64));
        let mut out = Vec::new();
        source.read_to_end(&mut out).unwrap();
        assert_eq!(out, bytes);
    }

    #[test]
    fn a_non_syncsafe_size_is_not_trusted() {
        let mut bytes = b"ID3\x04\x00\x00".to_vec();
        bytes.extend_from_slice(&[0x80, 0, 0, 0]);
        bytes.extend_from_slice(b"audio");
        let source = SkipId3Source::new(Box::new(Cursor::new(bytes.clone()))).unwrap();
        assert_eq!(source.data_start(), 0);
    }

    #[test]
    fn an_inflated_size_falls_back_to_frame_sync_scan() {
        let mut audio = Vec::new();
        // Three complete MPEG-1 Layer III frames, 128 kbps at 44.1 kHz (417 bytes each).
        for _ in 0..3 {
            audio.extend(std::iter::repeat_n(0u8, 417));
            let start = audio.len() - 417;
            audio[start..start + 4].copy_from_slice(&[0xff, 0xfb, 0x90, 0x00]);
        }
        let mut bytes = b"ID3\x04\x00\x00".to_vec();
        bytes.extend_from_slice(&[0x7f, 0x7f, 0x7f, 0x7f]);
        bytes.extend_from_slice(&[0u8; 32]); // pretend tag body
        let audio_start = bytes.len();
        bytes.extend_from_slice(&audio);

        let mut source = SkipId3Source::new(Box::new(Cursor::new(bytes))).unwrap();
        assert_eq!(source.data_start() as usize, audio_start);
        let mut first = [0u8; 4];
        source.read_exact(&mut first).unwrap();
        assert_eq!(first, [0xff, 0xfb, 0x90, 0x00]);
    }
}
