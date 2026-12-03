//! Write edited title/artist back into the original file.
//!
//! The three containers need different surgery:
//!
//! * MP3 — ID3v2.4 through the `id3` crate. Existing frames (album, cover art,
//!   …) are read first and written back, so only title/artist change. ID3v1 is
//!   removed because it cannot represent the new values faithfully.
//! * WAV — the `LIST/INFO` chunk is rebuilt (`INAM`/`IART`), and an embedded
//!   `id3 ` chunk, when present, is rewritten so it cannot override the new
//!   values. Every other chunk (including other `INFO` fields) is copied
//!   verbatim while the RIFF size is patched.
//! * WMA — the ASF `Content Description Object` is rebuilt, the header count and
//!   the File Properties *file size* field are updated, and the packet data is
//!   copied byte-for-byte.
//!
//! WAV/WMA rewrites stream to a sibling temp file and rename it over the
//! original, so a failure never leaves a half-written song behind. MP3 writes
//! through the `id3` crate, which keeps the audio in place.

use std::fs::{File, OpenOptions};
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use id3::{Tag, TagLike, Version};

use music_core::error::TagWriteError;
use music_core::model::TrackTags;
use music_core::ports::TagWriter;

/// A legitimate `LIST/INFO` body is a few hundred bytes. Cap the read so a
/// malformed file cannot make the editor allocate megabytes.
const MAX_WAV_INFO: u64 = 1 << 20;
/// Same cap as the ASF reader: a real header is a few KiB.
const MAX_ASF_HEADER: u64 = 4 << 20;

/// `75B22630-668E-11CF-A6D9-00AA0062CE6C`, little-endian byte order.
const ASF_HEADER_GUID: [u8; 16] = [
    0x30, 0x26, 0xb2, 0x75, 0x8e, 0x66, 0xcf, 0x11, 0xa6, 0xd9, 0x00, 0xaa, 0x00, 0x62, 0xce, 0x6c,
];
/// `8CABDCA1-A947-11CF-8EE4-00C00C205365`.
const ASF_FILE_PROPERTIES_GUID: [u8; 16] = [
    0xa1, 0xdc, 0xab, 0x8c, 0x47, 0xa9, 0xcf, 0x11, 0x8e, 0xe4, 0x00, 0xc0, 0x0c, 0x20, 0x53, 0x65,
];
/// `75B22633-668E-11CF-A6D9-00AA0062CE6C`.
const ASF_CONTENT_DESCRIPTION_GUID: [u8; 16] = [
    0x33, 0x26, 0xb2, 0x75, 0x8e, 0x66, 0xcf, 0x11, 0xa6, 0xd9, 0x00, 0xaa, 0x00, 0x62, 0xce, 0x6c,
];

/// Production [`TagWriter`] for the three containers the player supports.
#[derive(Clone, Copy, Debug, Default)]
pub struct AudioTagWriter;

impl AudioTagWriter {
    pub const fn new() -> Self {
        Self
    }
}

impl TagWriter for AudioTagWriter {
    fn write(&self, path: &Path, tags: &TrackTags) -> Result<(), TagWriteError> {
        let extension = path
            .extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or_default();
        if extension.eq_ignore_ascii_case("mp3") {
            write_mp3(path, tags)
        } else if extension.eq_ignore_ascii_case("wav") {
            write_wav(path, tags)
        } else if extension.eq_ignore_ascii_case("wma") {
            write_wma(path, tags)
        } else {
            Err(TagWriteError::Unsupported(extension.to_owned()))
        }
    }
}

// ---------------------------------------------------------------------------
// MP3 / ID3
// ---------------------------------------------------------------------------

fn write_mp3(path: &Path, tags: &TrackTags) -> Result<(), TagWriteError> {
    // `id3` treats an oversized tag as "the tag is the whole file" and would
    // replace the audio with a fresh tag. Refuse instead of destroying the
    // song, and require at least one byte after the declared tag so a
    // tag-only file cannot be mistaken for audio.
    check_mp3_tag_bounds(path)?;

    let mut tag = match Tag::read_from_path(path) {
        Ok(tag) => tag,
        Err(error) => match error.kind {
            // An untagged file is the normal case for a fresh rip: start a tag.
            id3::ErrorKind::NoTag => Tag::new(),
            // A corrupt tag cannot be edited safely; do not silently replace it
            // (that would throw away whatever frames are still readable).
            _ => return Err(id3_error(error)),
        },
    };
    apply_id3_tags(&mut tag, tags);
    id3::v1v2::write_to_path(path, &tag, Version::Id3v24).map_err(id3_error)
}

/// Set the two editable fields without disturbing any other ID3 frame.
fn apply_id3_tags(tag: &mut Tag, tags: &TrackTags) {
    tag.set_title(tags.title.clone());
    if tags.artist.is_empty() {
        tag.remove_artist();
    } else {
        tag.set_artist(tags.artist.clone());
    }
}

/// Reject a declared ID3v2 size that reaches or passes EOF.
fn check_mp3_tag_bounds(path: &Path) -> Result<(), TagWriteError> {
    let mut file = File::open(path)?;
    let file_len = file.metadata()?.len();
    let mut header = [0u8; 10];
    let mut read = 0usize;
    while read < header.len() {
        match file.read(&mut header[read..])? {
            0 => break,
            count => read += count,
        }
    }
    if read < 3 || &header[..3] != b"ID3" {
        return Ok(());
    }
    if read < 10 {
        return Err(TagWriteError::Corrupt("ID3v2 头被截断".to_owned()));
    }
    let mut size = 0u64;
    for &byte in &header[6..10] {
        if byte & 0x80 != 0 {
            return Err(TagWriteError::Corrupt("ID3v2 大小不是 syncsafe".to_owned()));
        }
        size = (size << 7) | u64::from(byte);
    }
    let footer = if header[5] & 0x10 != 0 { 10 } else { 0 };
    let declared_end = 10u64.saturating_add(size).saturating_add(footer);
    if declared_end >= file_len {
        return Err(TagWriteError::Corrupt(format!(
            "ID3v2 标签大小 {size} 覆盖了整个文件"
        )));
    }
    Ok(())
}

fn id3_error(error: id3::Error) -> TagWriteError {
    match error.kind {
        id3::ErrorKind::Io(io) => TagWriteError::Io(io),
        _ => TagWriteError::Corrupt(error.description),
    }
}

// ---------------------------------------------------------------------------
// WAV / RIFF LIST-INFO
// ---------------------------------------------------------------------------

fn write_wav(path: &Path, tags: &TrackTags) -> Result<(), TagWriteError> {
    let mut input = File::open(path)?;
    let file_len = input.metadata()?.len();
    let mut header = [0u8; 12];
    input.read_exact(&mut header)?;
    if &header[..4] != b"RIFF" || &header[8..12] != b"WAVE" {
        return Err(TagWriteError::Corrupt("不是 RIFF/WAVE 文件".to_owned()));
    }

    // A WAV can carry a proper ID3 chunk next to LIST/INFO. It must be updated
    // in the same write: otherwise the reader (which prefers ID3) would keep
    // showing the old title after a successful edit.
    let embedded_id3 = Tag::read_from_path(path)
        .ok()
        .map(|mut tag| {
            apply_id3_tags(&mut tag, tags);
            let mut bytes = Vec::new();
            tag.write_to(&mut bytes, Version::Id3v24)
                .map_err(id3_error)?;
            Ok::<Vec<u8>, TagWriteError>(bytes)
        })
        .transpose()?;

    replace_with_temp(path, |writer| {
        writer.write_all(b"RIFF")?;
        writer.write_all(&0u32.to_le_bytes())?;
        writer.write_all(b"WAVE")?;

        // Other INFO fields (album, comment, …) survive the rewrite; only the
        // two edited fields are replaced.
        let mut kept_info = Vec::new();
        let mut pos = 12u64;
        while pos + 8 <= file_len {
            input.seek(SeekFrom::Start(pos))?;
            let mut chunk = [0u8; 8];
            input.read_exact(&mut chunk)?;
            let id: [u8; 4] = chunk[..4].try_into().expect("four-byte chunk id");
            let size = u32::from_le_bytes(chunk[4..8].try_into().expect("four-byte chunk size"));
            let body = pos + 8;
            let end = body
                .checked_add(u64::from(size))
                .ok_or_else(|| TagWriteError::Corrupt("WAV 块大小溢出".to_owned()))?;
            if end > file_len {
                return Err(TagWriteError::Corrupt("WAV 块越过文件末尾".to_owned()));
            }

            let is_info = id == *b"LIST" && size >= 4 && wav_list_is_info(&mut input, body)?;
            if is_info {
                if u64::from(size) > MAX_WAV_INFO {
                    return Err(TagWriteError::Corrupt("WAV INFO 块过大".to_owned()));
                }
                let mut info = vec![0u8; size as usize];
                input.seek(SeekFrom::Start(body))?;
                input.read_exact(&mut info)?;
                kept_info.extend_from_slice(&info_subchunks_without_title(&info[4..])?);
            } else if id.eq_ignore_ascii_case(b"id3 ") && embedded_id3.is_some() {
                write_chunk(
                    writer,
                    b"id3 ",
                    embedded_id3.as_deref().expect("checked embedded id3"),
                )?;
            } else {
                writer.write_all(&chunk)?;
                input.seek(SeekFrom::Start(body))?;
                copy_bytes(&mut input, writer, u64::from(size))?;
                if size & 1 == 1 {
                    writer.write_all(&[0])?;
                }
            }

            // Skip the source's pad byte when it is present; the copy above
            // always writes its own pad so output stays word-aligned.
            pos = end;
            if size & 1 == 1 && pos < file_len {
                pos += 1;
            }
        }
        if pos != file_len {
            return Err(TagWriteError::Corrupt(
                "WAV 尾部有残缺数据，已取消保存".to_owned(),
            ));
        }

        let info = build_wav_info(&kept_info, tags);
        write_chunk(writer, b"LIST", &info)?;

        let total = writer.stream_position()?;
        let riff_size = total
            .checked_sub(8)
            .filter(|size| *size <= u64::from(u32::MAX))
            .ok_or_else(|| TagWriteError::Corrupt("WAV 超过 RIFF 4 GB 限制".to_owned()))?;
        writer.seek(SeekFrom::Start(4))?;
        writer.write_all(&(riff_size as u32).to_le_bytes())?;
        Ok(())
    })
}

/// True when the `LIST` body starts with the `INFO` form type.
fn wav_list_is_info(input: &mut File, body: u64) -> Result<bool, TagWriteError> {
    input.seek(SeekFrom::Start(body))?;
    let mut kind = [0u8; 4];
    input.read_exact(&mut kind)?;
    Ok(&kind == b"INFO")
}

/// Copy every `INFO` sub-chunk except `INAM`/`IART`, preserving the raw bytes
/// (and therefore the original GBK/UTF-8 encoding of fields we do not edit).
fn info_subchunks_without_title(body: &[u8]) -> Result<Vec<u8>, TagWriteError> {
    let mut kept = Vec::new();
    let mut pos = 0usize;
    while pos + 8 <= body.len() {
        let id = &body[pos..pos + 4];
        let size = u32::from_le_bytes(body[pos + 4..pos + 8].try_into().expect("size")) as usize;
        let start = pos + 8;
        let end = start
            .checked_add(size)
            .filter(|end| *end <= body.len())
            .ok_or_else(|| TagWriteError::Corrupt("WAV INFO 子块越过末尾".to_owned()))?;
        if id != b"INAM" && id != b"IART" {
            kept.extend_from_slice(&body[pos..end]);
            if size & 1 == 1 && end < body.len() {
                kept.push(body[end]);
            }
        }
        pos = end + (size & 1);
    }
    Ok(kept)
}

fn build_wav_info(kept: &[u8], tags: &TrackTags) -> Vec<u8> {
    let mut body = b"INFO".to_vec();
    body.extend_from_slice(kept);
    push_info_field(&mut body, b"INAM", &tags.title);
    if !tags.artist.is_empty() {
        push_info_field(&mut body, b"IART", &tags.artist);
    }
    body
}

/// RIFF `INFO` strings are NUL-terminated; UTF-8 is the one encoding the
/// scanner's shared decoder reads back unambiguously.
fn push_info_field(body: &mut Vec<u8>, id: &[u8; 4], value: &str) {
    let mut text = value.as_bytes().to_vec();
    text.push(0);
    body.extend_from_slice(id);
    body.extend_from_slice(&(text.len() as u32).to_le_bytes());
    body.extend_from_slice(&text);
    if text.len() & 1 == 1 {
        body.push(0);
    }
}

fn write_chunk(writer: &mut impl Write, id: &[u8; 4], body: &[u8]) -> Result<(), TagWriteError> {
    let size =
        u32::try_from(body.len()).map_err(|_| TagWriteError::Corrupt("RIFF 块过大".to_owned()))?;
    writer.write_all(id)?;
    writer.write_all(&size.to_le_bytes())?;
    writer.write_all(body)?;
    if body.len() & 1 == 1 {
        writer.write_all(&[0])?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// WMA / ASF Content Description
// ---------------------------------------------------------------------------

fn write_wma(path: &Path, tags: &TrackTags) -> Result<(), TagWriteError> {
    let mut input = File::open(path)?;
    let file_len = input.metadata()?.len();
    if file_len < 30 {
        return Err(TagWriteError::Corrupt("ASF 文件过短".to_owned()));
    }
    let mut head = [0u8; 30];
    input.read_exact(&mut head)?;
    if head[..16] != ASF_HEADER_GUID {
        return Err(TagWriteError::Corrupt("不是 ASF/WMA 文件".to_owned()));
    }
    let header_size = u64::from_le_bytes(head[16..24].try_into().expect("header size"));
    let object_count = u32::from_le_bytes(head[24..28].try_into().expect("object count"));
    if !(30..=file_len).contains(&header_size) {
        return Err(TagWriteError::Corrupt("ASF 头大小超出文件范围".to_owned()));
    }
    let body_len = header_size - 30;
    if body_len > MAX_ASF_HEADER {
        return Err(TagWriteError::Corrupt("ASF 头过大".to_owned()));
    }
    let mut body = vec![0u8; body_len as usize];
    input.read_exact(&mut body)?;

    let mut objects: Vec<Vec<u8>> = Vec::new();
    let mut pos = 0usize;
    for _ in 0..object_count {
        if pos + 24 > body.len() {
            break;
        }
        let size = u64::from_le_bytes(body[pos + 16..pos + 24].try_into().expect("size"));
        if size < 24 {
            return Err(TagWriteError::Corrupt("ASF 对象过短".to_owned()));
        }
        let end = usize::try_from(size)
            .ok()
            .and_then(|size| pos.checked_add(size))
            .ok_or_else(|| TagWriteError::Corrupt("ASF 对象大小溢出".to_owned()))?;
        if end > body.len() {
            return Err(TagWriteError::Corrupt("ASF 对象越过头部".to_owned()));
        }
        objects.push(body[pos..end].to_vec());
        pos = end;
    }
    if objects.is_empty() {
        return Err(TagWriteError::Corrupt("ASF 头没有对象".to_owned()));
    }

    let content_index = objects
        .iter()
        .position(|object| object[..16] == ASF_CONTENT_DESCRIPTION_GUID);
    let Some(file_properties_index) = objects
        .iter()
        .position(|object| object[..16] == ASF_FILE_PROPERTIES_GUID)
    else {
        return Err(TagWriteError::Corrupt("ASF 缺少文件属性对象".to_owned()));
    };

    // Keep the copyright/description/rating strings byte-for-byte.
    let mut preserved: [Vec<u8>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    if let Some(index) = content_index {
        preserved = asf_content_tail(&objects[index][24..])?;
    }
    let values: [Vec<u8>; 5] = [
        utf16_nul(&tags.title),
        utf16_nul(&tags.artist),
        preserved[0].clone(),
        preserved[1].clone(),
        preserved[2].clone(),
    ];
    if values
        .iter()
        .any(|value| value.len() > usize::from(u16::MAX))
    {
        return Err(TagWriteError::TextTooLong);
    }
    let mut payload = Vec::new();
    for value in &values {
        payload.extend_from_slice(&(value.len() as u16).to_le_bytes());
    }
    for value in &values {
        payload.extend_from_slice(value);
    }
    let content = asf_object(ASF_CONTENT_DESCRIPTION_GUID, &payload);
    match content_index {
        Some(index) => objects[index] = content,
        None => objects.push(content),
    }

    let new_header_size = 30 + objects.iter().map(Vec::len).sum::<usize>();
    let new_file_size = new_header_size as u64 + (file_len - header_size);
    let file_properties = &mut objects[file_properties_index];
    if file_properties.len() < 24 + 24 {
        return Err(TagWriteError::Corrupt("ASF 文件属性对象过短".to_owned()));
    }
    // Payload: file id (16) then total file size (8).
    file_properties[24 + 16..24 + 24].copy_from_slice(&new_file_size.to_le_bytes());

    let mut header = Vec::with_capacity(new_header_size);
    header.extend_from_slice(&ASF_HEADER_GUID);
    header.extend_from_slice(&(new_header_size as u64).to_le_bytes());
    header.extend_from_slice(&(objects.len() as u32).to_le_bytes());
    header.extend_from_slice(&[1, 2]);
    for object in &objects {
        header.extend_from_slice(object);
    }

    replace_with_temp(path, |writer| {
        writer.write_all(&header)?;
        input.seek(SeekFrom::Start(header_size))?;
        copy_bytes(&mut input, writer, file_len - header_size)
    })
}

/// Read the five length-prefixed strings and return the last three raw.
fn asf_content_tail(payload: &[u8]) -> Result<[Vec<u8>; 3], TagWriteError> {
    if payload.len() < 10 {
        return Err(TagWriteError::Corrupt("ASF 内容描述对象已截断".to_owned()));
    }
    let mut lengths = [0usize; 5];
    for (index, length) in lengths.iter_mut().enumerate() {
        let offset = index * 2;
        *length = usize::from(u16::from_le_bytes(
            payload[offset..offset + 2].try_into().expect("length"),
        ));
    }
    let mut offset = 10usize;
    let mut tail: [Vec<u8>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    for (index, length) in lengths.into_iter().enumerate() {
        let end = offset
            .checked_add(length)
            .filter(|end| *end <= payload.len())
            .ok_or_else(|| TagWriteError::Corrupt("ASF 内容描述长度越界".to_owned()))?;
        if index >= 2 {
            tail[index - 2] = payload[offset..end].to_vec();
        }
        offset = end;
    }
    Ok(tail)
}

fn utf16_nul(text: &str) -> Vec<u8> {
    let mut out: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
    out.extend_from_slice(&[0, 0]);
    out
}

fn asf_object(guid: [u8; 16], payload: &[u8]) -> Vec<u8> {
    let mut object = Vec::with_capacity(24 + payload.len());
    object.extend_from_slice(&guid);
    object.extend_from_slice(&((24 + payload.len()) as u64).to_le_bytes());
    object.extend_from_slice(payload);
    object
}

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

/// Write a complete replacement through a sibling temp file, then rename it
/// over the original. A failure removes the temp file and leaves the song
/// untouched.
fn replace_with_temp(
    path: &Path,
    write: impl FnOnce(&mut BufWriter<File>) -> Result<(), TagWriteError>,
) -> Result<(), TagWriteError> {
    let temp = temp_path(path);
    let result: Result<(), TagWriteError> = (|| {
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&temp)?;
        let mut writer = BufWriter::new(file);
        write(&mut writer)?;
        writer.flush()?;
        writer.get_ref().sync_all()?;
        Ok(())
    })();
    if let Err(error) = result {
        let _ = std::fs::remove_file(&temp);
        return Err(error);
    }
    if let Err(error) = std::fs::rename(&temp, path) {
        let _ = std::fs::remove_file(&temp);
        return Err(TagWriteError::Io(error));
    }
    Ok(())
}

fn temp_path(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "track".to_owned());
    path.with_file_name(format!(".{name}.music-rust.tmp"))
}

fn copy_bytes(input: &mut File, output: &mut impl Write, count: u64) -> Result<(), TagWriteError> {
    let mut limited = input.take(count);
    let copied = io::copy(&mut limited, output)?;
    if copied != count {
        return Err(TagWriteError::Corrupt("文件意外结束".to_owned()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn info_fields_are_nul_terminated_and_padded() {
        let mut body = Vec::new();
        push_info_field(&mut body, b"INAM", "ab");
        // id + size + "ab\0" + one pad byte
        assert_eq!(body.len(), 4 + 4 + 3 + 1);
        assert_eq!(&body[..4], b"INAM");
        assert_eq!(u32::from_le_bytes(body[4..8].try_into().unwrap()), 3);
        assert_eq!(&body[8..11], b"ab\0");
        assert_eq!(body[11], 0);
    }

    #[test]
    fn utf16_fields_end_with_a_nul_code_unit() {
        assert_eq!(utf16_nul("A"), vec![0x41, 0x00, 0x00, 0x00]);
        assert_eq!(utf16_nul(""), vec![0x00, 0x00]);
    }

    #[test]
    fn unsupported_extension_is_rejected_without_touching_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("song.ogg");
        std::fs::write(&path, b"OggS").unwrap();
        let error = AudioTagWriter
            .write(
                &path,
                &TrackTags {
                    title: "x".into(),
                    artist: "y".into(),
                },
            )
            .unwrap_err();
        assert!(matches!(error, TagWriteError::Unsupported(ext) if ext == "ogg"));
        assert_eq!(std::fs::read(&path).unwrap(), b"OggS");
    }
}
