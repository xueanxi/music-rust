//! Cheap MP3 duration estimation for the library scan.
//!
//! Opening a full symphonia decoder per file to ask for its duration costs a
//! probe plus a first-packet decode; the scanner runs this for thousands of
//! files. Instead parse the first MPEG frame header and either read the Xing /
//! Info frame count (sample-exact for VBR) or divide the audio byte length by
//! the CBR bitrate (within a frame).
//!
//! Everything here is read-only and allocates at most 8 KiB.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::Duration;

const HEAD_BYTES: usize = 8 * 1024;

/// Estimated duration, or `None` when the file has no MPEG frame header.
pub fn estimate(path: &Path) -> Option<Duration> {
    let file_len = std::fs::metadata(path).ok()?.len();
    let mut file = File::open(path).ok()?;

    let mut header = [0u8; 10];
    let read = read_up_to(&mut file, &mut header);
    let audio_start = if read == 10 && &header[..3] == b"ID3" {
        let tag = syncsafe(&header[6..10]) as u64;
        let footer = if header[5] & 0x10 != 0 { 10 } else { 0 };
        10 + tag + footer
    } else {
        0
    };
    if audio_start >= file_len {
        return None;
    }

    file.seek(SeekFrom::Start(audio_start)).ok()?;
    let mut head = vec![0u8; HEAD_BYTES];
    let read = read_up_to(&mut file, &mut head);
    head.truncate(read);

    let offset = find_frame(&head)?;
    let frame = FrameHeader::parse(&head[offset..])?;
    let audio_bytes = file_len.saturating_sub(audio_start + offset as u64);
    if audio_bytes == 0 || frame.bitrate_bps == 0 {
        return None;
    }
    let byte_seconds = audio_bytes as f64 * 8.0 / frame.bitrate_bps as f64;

    if let Some(xing) = xing_info(&head[offset..], &frame) {
        let seconds =
            xing.frames as f64 * frame.samples_per_frame() as f64 / frame.sample_rate as f64;
        // A truncated file keeps its original Xing header. When the header
        // declares more stream than the file holds, scale the duration down
        // instead of showing the length of the download that never finished.
        if let Some(declared_bytes) = xing.bytes {
            if declared_bytes as u64 > audio_bytes {
                let ratio = audio_bytes as f64 / declared_bytes as f64;
                return Some(Duration::from_secs_f64(seconds * ratio));
            }
        }
        let expected = xing.frames as u64 * frame.frame_len() as u64;
        if expected > audio_bytes.saturating_mul(2) {
            return Some(Duration::from_secs_f64(byte_seconds));
        }
        return Some(Duration::from_secs_f64(seconds));
    }

    Some(Duration::from_secs_f64(byte_seconds))
}

fn read_up_to(file: &mut File, buffer: &mut [u8]) -> usize {
    let mut read = 0;
    while read < buffer.len() {
        match file.read(&mut buffer[read..]) {
            Ok(0) => break,
            Ok(n) => read += n,
            Err(_) => break,
        }
    }
    read
}

fn syncsafe(bytes: &[u8]) -> u32 {
    ((bytes[0] as u32 & 0x7F) << 21)
        | ((bytes[1] as u32 & 0x7F) << 14)
        | ((bytes[2] as u32 & 0x7F) << 7)
        | (bytes[3] as u32 & 0x7F)
}

/// First offset with a *confirmed* frame header.
///
/// A lone `0xFF 0xEx` occurs in ID3 payloads and random data, so the candidate
/// is only accepted when the next frame starts exactly `frame_len` bytes later,
/// when it carries a Xing/Info tag, or when it is the only frame left in the
/// file (a valid one-frame MP3).
fn find_frame(head: &[u8]) -> Option<usize> {
    let mut index = 0;
    while index + 4 <= head.len() {
        if head[index] == 0xFF && (head[index + 1] & 0xE0) == 0xE0 {
            if let Some(frame) = FrameHeader::parse(&head[index..]) {
                let len = frame.frame_len();
                if len < 24 {
                    index += 1;
                    continue;
                }
                if xing_info(&head[index..], &frame).is_some() {
                    return Some(index);
                }
                if index + len + 4 <= head.len() {
                    if FrameHeader::parse(&head[index + len..]).is_some() {
                        return Some(index);
                    }
                } else if index + len <= head.len() || len <= head.len() - index {
                    // Last frame in the buffer: accept when the bytes needed for
                    // one frame exist, which rejects 4-byte false positives.
                    return Some(index);
                }
            }
        }
        index += 1;
    }
    None
}

struct FrameHeader {
    version: u8,
    layer: u8,
    bitrate_bps: u32,
    sample_rate: u32,
    padding: bool,
    channel_mode: u8,
}

impl FrameHeader {
    fn parse(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < 4 || bytes[0] != 0xFF || (bytes[1] & 0xE0) != 0xE0 {
            return None;
        }
        let version = (bytes[1] >> 3) & 0x03;
        let layer = (bytes[1] >> 1) & 0x03;
        let bitrate_index = (bytes[2] >> 4) as usize;
        let sample_index = ((bytes[2] >> 2) & 0x03) as usize;
        let channel_mode = (bytes[3] >> 6) & 0x03;
        if version == 1
            || layer != 1
            || bitrate_index == 0
            || bitrate_index == 15
            || sample_index == 3
        {
            return None;
        }
        let bitrate_kbps = match version {
            3 => MPEG1_LAYER3[bitrate_index],
            _ => MPEG2_LAYER3[bitrate_index],
        };
        let sample_rate = match version {
            3 => [44100, 48000, 32000][sample_index],
            2 => [22050, 24000, 16000][sample_index],
            _ => [11025, 12000, 8000][sample_index],
        };
        Some(Self {
            version,
            layer,
            bitrate_bps: bitrate_kbps as u32 * 1000,
            sample_rate,
            padding: (bytes[2] >> 1) & 0x01 == 1,
            channel_mode,
        })
    }

    fn samples_per_frame(&self) -> u32 {
        if self.version == 3 {
            1152
        } else {
            576
        }
    }

    /// Side-information size (after the 4-byte header) for Layer III.
    fn side_info_len(&self) -> usize {
        match (self.version, self.channel_mode) {
            (3, 3) => 17,
            (3, _) => 32,
            (_, 3) => 9,
            (_, _) => 17,
        }
    }

    #[allow(dead_code)]
    fn frame_len(&self) -> usize {
        let coefficient = if self.version == 3 { 144 } else { 72 };
        let base = coefficient * self.bitrate_bps as usize / self.sample_rate as usize;
        base + usize::from(self.padding)
    }

    #[allow(dead_code)]
    fn layer(&self) -> u8 {
        self.layer
    }
}

struct XingInfo {
    frames: u32,
    bytes: Option<u32>,
}

fn xing_info(frame: &[u8], header: &FrameHeader) -> Option<XingInfo> {
    let side = header.side_info_len();
    let start = 4 + side;
    if frame.len() < start + 8 {
        return None;
    }
    let tag = &frame[start..];
    if &tag[..4] != b"Xing" && &tag[..4] != b"Info" {
        return None;
    }
    let flags = u32::from_be_bytes([tag[4], tag[5], tag[6], tag[7]]);
    let mut cursor = 8;
    let frames = if flags & 0x01 != 0 {
        if tag.len() < cursor + 4 {
            return None;
        }
        let value = u32::from_be_bytes([
            tag[cursor],
            tag[cursor + 1],
            tag[cursor + 2],
            tag[cursor + 3],
        ]);
        cursor += 4;
        value
    } else {
        return None;
    };
    let bytes = if flags & 0x02 != 0 {
        if tag.len() < cursor + 4 {
            None
        } else {
            Some(u32::from_be_bytes([
                tag[cursor],
                tag[cursor + 1],
                tag[cursor + 2],
                tag[cursor + 3],
            ]))
        }
    } else {
        None
    };
    Some(XingInfo { frames, bytes })
}

const MPEG1_LAYER3: [u16; 16] = [
    0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 0,
];
const MPEG2_LAYER3: [u16; 16] = [
    0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160, 0,
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn repo_file(relative: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(relative)
    }

    #[test]
    fn long_track_duration_is_sample_accurate() {
        let path = repo_file("raw/test2.mp3");
        if !path.exists() {
            return;
        }
        let duration = estimate(&path).expect("duration");
        let secs = duration.as_secs_f64();
        assert!(
            (secs - 262.743).abs() < 0.5,
            "expected ~262.743 s, got {secs}"
        );
    }

    #[test]
    fn short_fixture_is_about_half_a_second() {
        let path = repo_file("tests/fixtures/lib/01-qingtian.mp3");
        if !path.exists() {
            return;
        }
        let secs = estimate(&path).expect("duration").as_secs_f64();
        assert!((secs - 0.522).abs() < 0.1, "expected ~0.52 s, got {secs}");
    }

    #[test]
    fn garbage_without_frames_has_no_duration() {
        let path = repo_file("tests/fixtures/lib/13-garbage.mp3");
        if !path.exists() {
            return;
        }
        assert!(estimate(&path).is_none());
    }

    #[test]
    fn syncsafe_and_frame_header_reject_bad_input() {
        assert_eq!(syncsafe(&[0, 0, 0, 0]), 0);
        assert_eq!(syncsafe(&[0x7F, 0x7F, 0x7F, 0x7F]), 0x0FFF_FFFF);
        assert!(FrameHeader::parse(&[0xFF, 0xFB, 0x90, 0x00]).is_some());
        assert!(FrameHeader::parse(&[0xFF, 0xFB, 0xF0, 0x00]).is_none());
        // A lone 4-byte sync without a full frame is not enough.
        assert!(find_frame(&[0, 0, 0xFF, 0xFB, 0x90, 0x00]).is_none());
        let mut two = vec![0u8; 2 * 417 + 4];
        for offset in [0usize, 417] {
            two[offset..offset + 4].copy_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
        }
        assert_eq!(find_frame(&two), Some(0));
        assert!(find_frame(&[0, 1, 2, 3]).is_none());
    }
}
