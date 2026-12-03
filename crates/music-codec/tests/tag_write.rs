//! Round-trip tests for [`AudioTagWriter`]: the edited values must survive a
//! re-read, the audio must still decode, and a refused write must leave the
//! original bytes untouched.

use std::path::{Path, PathBuf};

use music_codec::{AsfReader, AudioTagWriter, Id3Reader, Mp3Factory, WavReader};
use music_core::error::TagWriteError;
use music_core::model::TrackTags;
use music_core::ports::{MetadataReader, SourceFactory, TagWriter};
use sha2::{Digest, Sha256};

use id3::{Tag, TagLike, Version};

fn tags(title: &str, artist: &str) -> TrackTags {
    TrackTags {
        title: title.to_owned(),
        artist: artist.to_owned(),
    }
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
}

fn copy_to_temp(dir: &tempfile::TempDir, source: &Path, name: &str) -> PathBuf {
    let target = dir.path().join(name);
    std::fs::copy(source, &target).expect("copy fixture");
    target
}

fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

// ---------------------------------------------------------------------------
// MP3
// ---------------------------------------------------------------------------

#[test]
fn mp3_round_trip_keeps_album_and_audio() {
    let dir = tempfile::tempdir().unwrap();
    let path = copy_to_temp(&dir, &fixture("lib/01-qingtian.mp3"), "song.mp3");

    AudioTagWriter
        .write(&path, &tags("新标题", "新艺术家"))
        .expect("write mp3 tags");

    let meta = Id3Reader.read(&path).expect("read back");
    assert_eq!(meta.title.as_deref(), Some("新标题"));
    assert_eq!(meta.artist.as_deref(), Some("新艺术家"));
    assert_eq!(meta.album.as_deref(), Some("叶惠美"), "album must survive");

    let mut source = Mp3Factory.open(&path).expect("audio still opens");
    let (chunk, _) = source.next_chunk(256).expect("audio still decodes");
    assert!(!chunk.is_empty());
}

#[test]
fn mp3_untagged_file_gets_a_fresh_tag() {
    let dir = tempfile::tempdir().unwrap();
    let path = copy_to_temp(&dir, &fixture("lib/10-noid3.mp3"), "fresh.mp3");
    assert!(matches!(Id3Reader.read(&path), Err(_) | Ok(_)));

    AudioTagWriter
        .write(&path, &tags("新的标题", "新的艺术家"))
        .expect("write into an untagged file");

    let meta = Id3Reader.read(&path).expect("read back");
    assert_eq!(meta.title.as_deref(), Some("新的标题"));
    assert_eq!(meta.artist.as_deref(), Some("新的艺术家"));

    let mut source = Mp3Factory.open(&path).expect("audio still opens");
    let (chunk, _) = source.next_chunk(256).expect("audio still decodes");
    assert!(!chunk.is_empty());
}

#[test]
fn mp3_empty_artist_removes_the_frame() {
    let dir = tempfile::tempdir().unwrap();
    let path = copy_to_temp(&dir, &fixture("lib/01-qingtian.mp3"), "song.mp3");

    AudioTagWriter
        .write(&path, &tags("只有标题", ""))
        .expect("write mp3 tags");

    let meta = Id3Reader.read(&path).expect("read back");
    assert_eq!(meta.title.as_deref(), Some("只有标题"));
    assert_eq!(meta.artist, None);
}

#[test]
fn mp3_oversized_tag_is_refused_and_the_file_is_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let path = copy_to_temp(&dir, &fixture("lib/12-bad-id3.mp3"), "bad.mp3");
    let before = std::fs::read(&path).unwrap();

    let error = AudioTagWriter
        .write(&path, &tags("新标题", "新艺术家"))
        .expect_err("an oversized ID3 size must not be rewritten");
    assert!(matches!(error, TagWriteError::Corrupt(_)), "{error:?}");
    assert_eq!(
        digest(&std::fs::read(&path).unwrap()),
        digest(&before),
        "a refused write must leave every byte alone"
    );
}

// ---------------------------------------------------------------------------
// WAV
// ---------------------------------------------------------------------------

fn push_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn riff_chunk(out: &mut Vec<u8>, id: &[u8; 4], body: &[u8]) {
    out.extend_from_slice(id);
    push_u32(out, body.len() as u32);
    out.extend_from_slice(body);
    if body.len() & 1 == 1 {
        out.push(0);
    }
}

fn info_body(fields: &[(&[u8; 4], &str)]) -> Vec<u8> {
    let mut body = b"INFO".to_vec();
    for (id, value) in fields {
        let mut text = value.as_bytes().to_vec();
        text.push(0);
        riff_chunk(&mut body, id, &text);
    }
    body
}

fn wav_bytes(info: Option<&[u8]>) -> Vec<u8> {
    wav_bytes_with_id3(info, None)
}

fn wav_bytes_with_id3(info: Option<&[u8]>, id3: Option<&[u8]>) -> Vec<u8> {
    let mut fmt = Vec::new();
    push_u16(&mut fmt, 1); // PCM
    push_u16(&mut fmt, 1); // mono
    push_u32(&mut fmt, 8_000);
    push_u32(&mut fmt, 16_000);
    push_u16(&mut fmt, 2);
    push_u16(&mut fmt, 16);

    let data = vec![0x5au8; 2_000]; // 1000 frames = 125 ms
    let mut out = b"RIFF".to_vec();
    push_u32(&mut out, 0); // patched below
    out.extend_from_slice(b"WAVE");
    riff_chunk(&mut out, b"fmt ", &fmt);
    riff_chunk(&mut out, b"data", &data);
    if let Some(info) = info {
        riff_chunk(&mut out, b"LIST", info);
    }
    if let Some(id3) = id3 {
        riff_chunk(&mut out, b"id3 ", id3);
    }
    let size = (out.len() - 8) as u32;
    out[4..8].copy_from_slice(&size.to_le_bytes());
    out
}

fn id3_tag(title: &str, artist: &str, album: &str) -> Vec<u8> {
    let mut tag = Tag::new();
    tag.set_title(title);
    tag.set_artist(artist);
    tag.set_album(album);
    let mut bytes = Vec::new();
    tag.write_to(&mut bytes, Version::Id3v24)
        .expect("encode id3");
    bytes
}

fn wav_data(bytes: &[u8]) -> &[u8] {
    let mut pos = 12usize;
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().unwrap()) as usize;
        if id == b"data" {
            return &bytes[pos + 8..pos + 8 + size];
        }
        pos += 8 + size + (size & 1);
    }
    panic!("no data chunk");
}

#[test]
fn wav_round_trip_keeps_other_info_and_audio() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("song.wav");
    let before = wav_bytes(Some(&info_body(&[
        (b"INAM", "旧标题"),
        (b"IART", "旧艺术家"),
        (b"IPRD", "旧专辑"),
    ])));
    std::fs::write(&path, &before).unwrap();
    let audio_before = wav_data(&before).to_vec();
    let duration_before = WavReader.duration(&path);

    AudioTagWriter
        .write(&path, &tags("新标题", "新艺术家"))
        .expect("write wav tags");

    let after = std::fs::read(&path).unwrap();
    let meta = WavReader.read(&path).expect("read back");
    assert_eq!(meta.title.as_deref(), Some("新标题"));
    assert_eq!(meta.artist.as_deref(), Some("新艺术家"));
    assert_eq!(meta.album.as_deref(), Some("旧专辑"), "IPRD must survive");
    assert_eq!(WavReader.duration(&path), duration_before);
    assert_eq!(
        wav_data(&after),
        audio_before,
        "data chunk must be untouched"
    );
    assert_eq!(&after[..4], b"RIFF");
    assert_eq!(
        u32::from_le_bytes(after[4..8].try_into().unwrap()) as usize,
        after.len() - 8,
        "RIFF size must cover the new LIST chunk"
    );
}

#[test]
fn wav_untagged_file_gets_info_and_keeps_duration() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("plain.wav");
    std::fs::write(&path, wav_bytes(None)).unwrap();
    let duration_before = WavReader.duration(&path);

    AudioTagWriter
        .write(&path, &tags("标题", "艺术家"))
        .expect("write wav tags");

    let meta = WavReader.read(&path).expect("read back");
    assert_eq!(meta.title.as_deref(), Some("标题"));
    assert_eq!(meta.artist.as_deref(), Some("艺术家"));
    assert_eq!(WavReader.duration(&path), duration_before);
}

#[test]
fn wav_empty_artist_removes_iart() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("song.wav");
    std::fs::write(
        &path,
        wav_bytes(Some(&info_body(&[(b"INAM", "旧"), (b"IART", "旧")]))),
    )
    .unwrap();

    AudioTagWriter
        .write(&path, &tags("新标题", ""))
        .expect("write wav tags");

    let meta = WavReader.read(&path).expect("read back");
    assert_eq!(meta.title.as_deref(), Some("新标题"));
    assert_eq!(meta.artist, None);
}

#[test]
fn wav_edit_updates_embedded_id3_so_it_cannot_override_the_list() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("eac.wav");
    let info = info_body(&[
        (b"INAM", "????"),
        (b"IART", "???"),
        (b"IPRD", "????? Disc1"),
    ]);
    let id3 = id3_tag("分手快乐", "梁静茹", "恋爱的力量 Disc1");
    let before = wav_bytes_with_id3(Some(&info), Some(&id3));
    let audio_before = wav_data(&before).to_vec();
    std::fs::write(&path, &before).unwrap();
    let duration_before = WavReader.duration(&path);

    let initial = WavReader.read(&path).expect("embedded id3 tags");
    assert_eq!(initial.title.as_deref(), Some("分手快乐"));
    assert_eq!(initial.artist.as_deref(), Some("梁静茹"));

    AudioTagWriter
        .write(&path, &tags("新标题", "新艺术家"))
        .expect("write wav tags");

    let after = std::fs::read(&path).unwrap();
    assert_eq!(
        wav_data(&after),
        audio_before,
        "data chunk must be untouched"
    );
    assert_eq!(WavReader.duration(&path), duration_before);

    let meta = WavReader.read(&path).expect("read back");
    assert_eq!(meta.title.as_deref(), Some("新标题"));
    assert_eq!(meta.artist.as_deref(), Some("新艺术家"));
    assert_eq!(meta.album.as_deref(), Some("恋爱的力量 Disc1"));

    let embedded = Tag::read_from_path(&path).expect("embedded id3 still parses");
    assert_eq!(embedded.title(), Some("新标题"));
    assert_eq!(embedded.artist(), Some("新艺术家"));
    assert_eq!(embedded.album(), Some("恋爱的力量 Disc1"));
}

#[test]
fn wav_garbage_and_truncated_chunks_are_left_untouched() {
    let dir = tempfile::tempdir().unwrap();

    let garbage = dir.path().join("garbage.wav");
    std::fs::write(&garbage, b"definitely not a riff file").unwrap();
    let before = std::fs::read(&garbage).unwrap();
    let error = AudioTagWriter
        .write(&garbage, &tags("x", "y"))
        .expect_err("garbage must be refused");
    assert!(matches!(error, TagWriteError::Corrupt(_)));
    assert_eq!(std::fs::read(&garbage).unwrap(), before);

    let truncated = dir.path().join("truncated.wav");
    let mut bytes = wav_bytes(None);
    bytes.truncate(bytes.len() - 10); // data chunk now points past EOF
    std::fs::write(&truncated, &bytes).unwrap();
    let error = AudioTagWriter
        .write(&truncated, &tags("x", "y"))
        .expect_err("a truncated chunk must be refused");
    assert!(matches!(error, TagWriteError::Corrupt(_)));
    assert_eq!(std::fs::read(&truncated).unwrap(), bytes);
}

// ---------------------------------------------------------------------------
// WMA / ASF
// ---------------------------------------------------------------------------

fn asf_file_size(bytes: &[u8]) -> u64 {
    let header_size = u64::from_le_bytes(bytes[16..24].try_into().unwrap()) as usize;
    let count = u32::from_le_bytes(bytes[24..28].try_into().unwrap());
    let mut pos = 30usize;
    for _ in 0..count {
        let guid = &bytes[pos..pos + 16];
        let size = u64::from_le_bytes(bytes[pos + 16..pos + 24].try_into().unwrap()) as usize;
        if guid == ASF_FILE_PROPERTIES_GUID {
            return u64::from_le_bytes(bytes[pos + 24 + 16..pos + 24 + 24].try_into().unwrap());
        }
        pos += size;
        assert!(pos <= header_size);
    }
    panic!("no file properties object");
}

fn asf_header_size(bytes: &[u8]) -> usize {
    u64::from_le_bytes(bytes[16..24].try_into().unwrap()) as usize
}

#[test]
fn wma_round_trip_adds_content_description_and_keeps_packets() {
    let dir = tempfile::tempdir().unwrap();
    let path = copy_to_temp(&dir, &fixture("wma/tone.wma"), "tone.wma");
    let before = std::fs::read(&path).unwrap();
    let old_header = asf_header_size(&before);
    let old_count = u32::from_le_bytes(before[24..28].try_into().unwrap());
    let duration_before = AsfReader.duration(&path);
    assert!(
        AsfReader.read(&path).is_err(),
        "the fixture intentionally has no title/artist"
    );

    AudioTagWriter
        .write(&path, &tags("新标题", "新艺术家"))
        .expect("write wma tags");

    let after = std::fs::read(&path).unwrap();
    let new_header = asf_header_size(&after);
    let meta = AsfReader.read(&path).expect("read back");
    assert_eq!(meta.title.as_deref(), Some("新标题"));
    assert_eq!(meta.artist.as_deref(), Some("新艺术家"));
    assert_eq!(AsfReader.duration(&path), duration_before);
    assert_eq!(
        u32::from_le_bytes(after[24..28].try_into().unwrap()),
        old_count + 1,
        "the missing Content Description object is appended"
    );
    assert_eq!(asf_file_size(&after), after.len() as u64);
    assert_eq!(
        digest(&before[old_header..]),
        digest(&after[new_header..]),
        "the packet data must be copied byte-for-byte"
    );
}

const ASF_HEADER_GUID: [u8; 16] = [
    0x30, 0x26, 0xb2, 0x75, 0x8e, 0x66, 0xcf, 0x11, 0xa6, 0xd9, 0x00, 0xaa, 0x00, 0x62, 0xce, 0x6c,
];
const ASF_FILE_PROPERTIES_GUID: [u8; 16] = [
    0xa1, 0xdc, 0xab, 0x8c, 0x47, 0xa9, 0xcf, 0x11, 0x8e, 0xe4, 0x00, 0xc0, 0x0c, 0x20, 0x53, 0x65,
];
const ASF_CONTENT_GUID: [u8; 16] = [
    0x33, 0x26, 0xb2, 0x75, 0x8e, 0x66, 0xcf, 0x11, 0xa6, 0xd9, 0x00, 0xaa, 0x00, 0x62, 0xce, 0x6c,
];

fn asf_object(guid: [u8; 16], payload: &[u8]) -> Vec<u8> {
    let mut out = guid.to_vec();
    out.extend_from_slice(&((payload.len() + 24) as u64).to_le_bytes());
    out.extend_from_slice(payload);
    out
}

fn asf_header(objects: &[Vec<u8>]) -> Vec<u8> {
    let body: Vec<u8> = objects.concat();
    let mut out = ASF_HEADER_GUID.to_vec();
    out.extend_from_slice(&((30 + body.len()) as u64).to_le_bytes());
    out.extend_from_slice(&(objects.len() as u32).to_le_bytes());
    out.extend_from_slice(&[1, 2]);
    out.extend_from_slice(&body);
    out
}

fn asf_utf16(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

fn asf_file_properties() -> Vec<u8> {
    let mut payload = vec![0u8; 80];
    payload[40..48].copy_from_slice(&50_000_000u64.to_le_bytes());
    payload[56..64].copy_from_slice(&3_000u64.to_le_bytes());
    asf_object(ASF_FILE_PROPERTIES_GUID, &payload)
}

fn asf_content(title: &str, artist: &str, copyright: &str) -> Vec<u8> {
    let values = [title, artist, copyright, "", ""];
    let mut payload = Vec::new();
    for value in values {
        payload.extend_from_slice(&(asf_utf16(value).len() as u16).to_le_bytes());
    }
    for value in values {
        payload.extend_from_slice(&asf_utf16(value));
    }
    asf_object(ASF_CONTENT_GUID, &payload)
}

fn asf_content_strings(bytes: &[u8]) -> Vec<String> {
    let count = u32::from_le_bytes(bytes[24..28].try_into().unwrap());
    let mut pos = 30usize;
    for _ in 0..count {
        let guid = &bytes[pos..pos + 16];
        let size = u64::from_le_bytes(bytes[pos + 16..pos + 24].try_into().unwrap()) as usize;
        if guid == ASF_CONTENT_GUID {
            let payload = &bytes[pos + 24..pos + size];
            let mut lengths = [0usize; 5];
            for (index, length) in lengths.iter_mut().enumerate() {
                *length = u16::from_le_bytes(payload[index * 2..index * 2 + 2].try_into().unwrap())
                    as usize;
            }
            let mut offset = 10usize;
            let mut values = Vec::new();
            for length in lengths {
                let end = offset + length;
                let text = String::from_utf16_lossy(
                    &payload[offset..end]
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|pair| u16::from_le_bytes(*pair))
                        .collect::<Vec<_>>(),
                );
                values.push(text.trim_end_matches('\0').to_owned());
                offset = end;
            }
            return values;
        }
        pos += size;
    }
    panic!("no content description object");
}

#[test]
fn wma_round_trip_replaces_existing_content_and_keeps_its_other_fields() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tagged.wma");
    let header = asf_header(&[
        asf_file_properties(),
        asf_content("旧标题", "旧艺术家", "版权"),
    ]);
    let mut bytes = header;
    bytes.extend_from_slice(b"packet-data");
    // Patch the File Properties total size to match the synthetic file.
    let total = bytes.len() as u64;
    let mut pos = 30;
    let count = u32::from_le_bytes(bytes[24..28].try_into().unwrap());
    for _ in 0..count {
        if bytes[pos..pos + 16] == ASF_FILE_PROPERTIES_GUID {
            bytes[pos + 24 + 16..pos + 24 + 24].copy_from_slice(&total.to_le_bytes());
            break;
        }
        let size = u64::from_le_bytes(bytes[pos + 16..pos + 24].try_into().unwrap()) as usize;
        pos += size;
    }
    std::fs::write(&path, &bytes).unwrap();

    AudioTagWriter
        .write(&path, &tags("新标题", "新艺术家"))
        .expect("write wma tags");

    let after = std::fs::read(&path).unwrap();
    let meta = AsfReader.read(&path).expect("read back");
    assert_eq!(meta.title.as_deref(), Some("新标题"));
    assert_eq!(meta.artist.as_deref(), Some("新艺术家"));
    assert_eq!(
        AsfReader.duration(&path),
        Some(std::time::Duration::from_secs(2))
    );
    assert_eq!(
        asf_content_strings(&after),
        vec![
            "新标题".to_owned(),
            "新艺术家".to_owned(),
            "版权".to_owned(),
            String::new(),
            String::new(),
        ],
        "copyright/description/rating must survive"
    );
    assert_eq!(asf_file_size(&after), after.len() as u64);
    assert!(after.ends_with(b"packet-data"));
}

#[test]
fn wma_oversized_title_is_refused_and_the_file_is_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let path = copy_to_temp(&dir, &fixture("wma/tone.wma"), "tone.wma");
    let before = std::fs::read(&path).unwrap();

    let long_title = "字".repeat(40_000);
    let error = AudioTagWriter
        .write(&path, &tags(&long_title, "艺术家"))
        .expect_err("a title that cannot fit the u16 ASF length must be refused");
    assert!(matches!(error, TagWriteError::TextTooLong));
    assert_eq!(
        digest(&std::fs::read(&path).unwrap()),
        digest(&before),
        "a refused write must leave every byte alone"
    );
}

#[test]
fn wma_garbage_is_left_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("garbage.wma");
    std::fs::write(&path, b"short").unwrap();
    let before = std::fs::read(&path).unwrap();
    let error = AudioTagWriter
        .write(&path, &tags("x", "y"))
        .expect_err("garbage must be refused");
    assert!(matches!(error, TagWriteError::Corrupt(_)));
    assert_eq!(std::fs::read(&path).unwrap(), before);
}
