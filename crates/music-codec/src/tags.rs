//! ID3 tag reading for the library scanner.
//!
//! symphonia folds ID3 parsing into format probing, so a malformed tag makes the whole file look
//! unplayable. The scanner therefore reads tags through the `id3` crate, which fails *only* the
//! tag read (research/audio.md §3). `NoTag` and corrupt tags are reported as different errors so
//! the caller can treat an untagged file as normal and a corrupt tag as `MetaUnreadable`.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use id3::{ErrorKind, Tag, TagLike};

use music_core::error::MetaError;
use music_core::model::TrackMeta;
use music_core::ports::MetadataReader;

/// Dispatches metadata reads by container.
///
/// MP3 goes through [`Id3Reader`], WAV through [`WavReader`]; anything else keeps the historical
/// MP3 behaviour so a future format can be added by extending this match only.
#[derive(Clone, Copy, Debug, Default)]
pub struct AudioTags {
    id3: Id3Reader,
    wav: crate::wav::WavReader,
    asf: crate::asf::AsfReader,
}

impl AudioTags {
    pub const fn new() -> Self {
        Self {
            id3: Id3Reader,
            wav: crate::wav::WavReader,
            asf: crate::asf::AsfReader,
        }
    }

    fn extension_is(path: &Path, expected: &str) -> bool {
        path.extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case(expected))
    }
}

impl MetadataReader for AudioTags {
    fn duration(&self, path: &Path) -> Option<std::time::Duration> {
        if Self::extension_is(path, "wav") {
            self.wav.duration(path)
        } else if Self::extension_is(path, "wma") {
            self.asf.duration(path)
        } else {
            self.id3.duration(path)
        }
    }

    fn read(&self, path: &Path) -> Result<TrackMeta, MetaError> {
        if Self::extension_is(path, "wav") {
            self.wav.read(path)
        } else if Self::extension_is(path, "wma") {
            self.asf.read(path)
        } else {
            self.id3.read(path)
        }
    }

    fn size(&self, path: &Path) -> Option<u64> {
        std::fs::metadata(path).ok().map(|metadata| metadata.len())
    }
}

/// Reads ID3v2.2/2.3/2.4 tags (UTF-8 and UTF-16 with BOM) through the `id3` crate.
///
/// Frames that declare ISO-8859-1 but carry GBK (the common Chinese-tagger case) are
/// repaired through [`crate::text::repair_latin1`] before they reach the library.
#[derive(Clone, Copy, Debug, Default)]
pub struct Id3Reader;

impl Id3Reader {
    pub const fn new() -> Self {
        Self
    }
}

impl MetadataReader for Id3Reader {
    fn duration(&self, path: &Path) -> Option<std::time::Duration> {
        crate::duration::estimate(path)
    }

    fn read(&self, path: &Path) -> Result<TrackMeta, MetaError> {
        // `id3` silently returns an empty tag when the declared tag size runs past EOF (the
        // `12-bad-id3` fixture inflates it to 2^28-1). Treat that structural impossibility as
        // corruption instead of "no tags".
        check_header(path)?;

        let tag = match Tag::read_from_path(path) {
            Ok(tag) => tag,
            Err(err) => {
                return Err(match err.kind {
                    ErrorKind::NoTag => MetaError::NoTag,
                    // The `id3` crate only raises `Io` while opening/reading the file itself; a
                    // malformed tag is reported as `Parsing`/`StringDecoding`/etc.
                    ErrorKind::Io(io) => MetaError::Io(io),
                    _ => MetaError::Corrupt(err.description),
                });
            }
        };

        Ok(TrackMeta {
            title: tag_text(tag.title()),
            artist: first_artist(&tag),
            album: tag_text(tag.album()),
            // Estimated from the first MPEG frame (Xing count or CBR length);
            // decodeability is still only proven on first play.
            duration: crate::duration::estimate(path),
        })
    }
}

/// ID3v2.4 allows a text frame to carry multiple null-separated values. The model has one artist
/// string, so keep the first value (the list UI has nowhere to put the rest).
pub(crate) fn first_artist(tag: &Tag) -> Option<String> {
    let value = tag.artists()?.into_iter().find(|value| !value.is_empty())?;
    tag_text(Some(value))
}

/// Trimmed tag value, with legacy GBK hidden behind a Latin-1 declaration repaired.
pub(crate) fn tag_text(value: Option<&str>) -> Option<String> {
    let value = value?;
    let repaired = crate::text::repair_latin1(value);
    let value = repaired.as_deref().unwrap_or(value);
    (!value.is_empty() && !crate::text::is_damage_only(value)).then(|| value.to_owned())
}

/// Rejects an ID3v2 header whose syncsafe size points past the end of the file.
fn check_header(path: &Path) -> Result<(), MetaError> {
    let mut file = File::open(path)?;
    let file_len = file.metadata()?.len();
    let mut header = [0u8; 10];
    let mut read = 0;
    while read < header.len() {
        match file.read(&mut header[read..])? {
            0 => break,
            n => read += n,
        }
    }
    if read < 3 || &header[..3] != b"ID3" {
        return Ok(());
    }
    if read < 10 {
        return Err(MetaError::Corrupt("truncated ID3v2 header".to_owned()));
    }
    let mut size = 0u64;
    for &byte in &header[6..10] {
        if byte & 0x80 != 0 {
            return Err(MetaError::Corrupt("ID3v2 size is not syncsafe".to_owned()));
        }
        size = (size << 7) | u64::from(byte);
    }
    let footer = if header[5] & 0x10 != 0 { 10 } else { 0 };
    let declared_end = 10u64.saturating_add(size).saturating_add(footer);
    if declared_end > file_len {
        return Err(MetaError::Corrupt(format!(
            "ID3v2 tag size {size} points past EOF ({file_len} bytes)"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// Builds a minimal ID3 tag and returns it as bytes.
    fn tag_bytes(version: u8, frames: &[(&str, &[u8])]) -> Vec<u8> {
        let mut body = Vec::new();
        for (id, content) in frames {
            body.extend_from_slice(id.as_bytes());
            let size = content.len() as u32;
            if version == 4 {
                body.extend_from_slice(&syncsafe(size));
            } else {
                body.extend_from_slice(&size.to_be_bytes());
            }
            body.extend_from_slice(&[0, 0]);
            body.extend_from_slice(content);
        }

        let mut tag = Vec::new();
        tag.extend_from_slice(b"ID3");
        tag.extend_from_slice(&[version, 0, 0]);
        tag.extend_from_slice(&syncsafe(body.len() as u32));
        tag.extend_from_slice(&body);
        tag
    }

    fn syncsafe(value: u32) -> [u8; 4] {
        [
            ((value >> 21) & 0x7f) as u8,
            ((value >> 14) & 0x7f) as u8,
            ((value >> 7) & 0x7f) as u8,
            (value & 0x7f) as u8,
        ]
    }

    fn utf16_content(text: &str) -> Vec<u8> {
        let mut out = vec![0x01, 0xff, 0xfe]; // UTF-16 with LE BOM
        for unit in text.encode_utf16() {
            out.extend_from_slice(&unit.to_le_bytes());
        }
        out.extend_from_slice(&[0, 0]);
        out
    }

    fn utf8_content(text: &str) -> Vec<u8> {
        let mut out = vec![0x03];
        out.extend_from_slice(text.as_bytes());
        out
    }

    fn write_mp3(tag: &[u8]) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tagged.mp3");
        let mut file = std::fs::File::create(&path).unwrap();
        file.write_all(tag).unwrap();
        // Audio content is irrelevant for tag reading; a frame-ish prefix keeps the file
        // plausible and makes sure the reader follows the declared tag size.
        file.write_all(&[0xff, 0xfb, 0x90, 0x00]).unwrap();
        (dir, path)
    }

    #[test]
    fn reads_utf16_id3v23_with_bom() {
        let tag = tag_bytes(
            3,
            &[
                ("TIT2", &utf16_content("晴天")),
                ("TPE1", &utf16_content("周杰伦")),
                ("TALB", &utf16_content("叶惠美")),
            ],
        );
        let (_dir, path) = write_mp3(&tag);
        let meta = Id3Reader.read(&path).unwrap();
        assert_eq!(meta.title.as_deref(), Some("晴天"));
        assert_eq!(meta.artist.as_deref(), Some("周杰伦"));
        assert_eq!(meta.album.as_deref(), Some("叶惠美"));
        assert_eq!(meta.duration, None);
    }

    #[test]
    fn reads_utf8_id3v24() {
        let tag = tag_bytes(
            4,
            &[
                ("TIT2", &utf8_content("夜空中最亮的星")),
                ("TPE1", &utf8_content("逃跑计划")),
                ("TALB", &utf8_content("世界")),
            ],
        );
        let (_dir, path) = write_mp3(&tag);
        let meta = Id3Reader.read(&path).unwrap();
        assert_eq!(meta.title.as_deref(), Some("夜空中最亮的星"));
        assert_eq!(meta.artist.as_deref(), Some("逃跑计划"));
        assert_eq!(meta.album.as_deref(), Some("世界"));
    }

    #[test]
    fn reads_gbk_id3v23_that_declares_latin1() {
        // Encoding byte 0x00 claims ISO-8859-1, but Chinese taggers wrote GBK behind it.
        // Decoding by the declaration yields `ÎÒ¾ÍÔÚÄãÉí±ß`; the reader repairs it.
        let title = [
            0x00, 0xce, 0xd2, 0xbe, 0xcd, 0xd4, 0xda, 0xc4, 0xe3, 0xc9, 0xed, 0xb1, 0xdf,
        ];
        let artist = [0x00, 0xc8, 0xce, 0xcf, 0xcd, 0xc6, 0xeb];
        let tag = tag_bytes(3, &[("TIT2", &title), ("TPE1", &artist)]);
        let (_dir, path) = write_mp3(&tag);
        let meta = Id3Reader.read(&path).unwrap();
        assert_eq!(meta.title.as_deref(), Some("我就在你身边"));
        assert_eq!(meta.artist.as_deref(), Some("任贤齐"));
    }

    #[test]
    fn multi_value_artist_keeps_first_value() {
        let mut content = vec![0x03];
        content.extend_from_slice("甲\0乙".as_bytes());
        let tag = tag_bytes(4, &[("TPE1", &content)]);
        let (_dir, path) = write_mp3(&tag);
        let meta = Id3Reader.read(&path).unwrap();
        assert_eq!(meta.artist.as_deref(), Some("甲"));
    }

    #[test]
    fn audio_tags_reports_file_size() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sized.mp3");
        std::fs::write(&path, [0u8; 1_024]).unwrap();
        assert_eq!(AudioTags::new().size(&path), Some(1_024));
        assert_eq!(
            AudioTags::new().size(&dir.path().join("absent.mp3")),
            None,
            "a missing file has no known size"
        );
    }

    #[test]
    fn missing_tag_is_no_tag_not_corruption() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("untagged.mp3");
        std::fs::write(&path, [0xff, 0xfb, 0x90, 0x00]).unwrap();
        assert!(matches!(Id3Reader.read(&path), Err(MetaError::NoTag)));
    }

    #[test]
    fn corrupt_tag_is_corruption_not_no_tag() {
        // A header that claims a huge tag body but has only a few bytes behind it.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("corrupt.mp3");
        let mut bytes = b"ID3\x04\x00\x00\x7f\x7f\x7f\x7f".to_vec();
        bytes.extend_from_slice(&[0xff, 0xfb, 0x90, 0x00]);
        std::fs::write(&path, bytes).unwrap();
        let got = Id3Reader.read(&path);
        eprintln!("12-bad-id3 tag result: {got:?}");
        assert!(matches!(got, Err(MetaError::Corrupt(_))));
    }
}
