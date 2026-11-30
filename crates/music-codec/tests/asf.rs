//! Synthetic ASF header tests for the WMA metadata reader.

use std::path::Path;

use music_codec::{AsfReader, AudioTags};
use music_core::error::MetaError;
use music_core::ports::MetadataReader;

const HEADER: [u8; 16] = [
    0x30, 0x26, 0xb2, 0x75, 0x8e, 0x66, 0xcf, 0x11, 0xa6, 0xd9, 0x00, 0xaa, 0x00, 0x62, 0xce, 0x6c,
];
const FILE_PROPERTIES: [u8; 16] = [
    0xa1, 0xdc, 0xab, 0x8c, 0x47, 0xa9, 0xcf, 0x11, 0x8e, 0xe4, 0x00, 0xc0, 0x0c, 0x20, 0x53, 0x65,
];
const CONTENT: [u8; 16] = [
    0x33, 0x26, 0xb2, 0x75, 0x8e, 0x66, 0xcf, 0x11, 0xa6, 0xd9, 0x00, 0xaa, 0x00, 0x62, 0xce, 0x6c,
];
const EXTENDED: [u8; 16] = [
    0x40, 0xa4, 0xd0, 0xd2, 0x07, 0xe3, 0xd2, 0x11, 0x97, 0xf0, 0x00, 0xa0, 0xc9, 0x5e, 0xa8, 0x50,
];

fn object(guid: [u8; 16], payload: &[u8]) -> Vec<u8> {
    let mut out = guid.to_vec();
    out.extend_from_slice(&((payload.len() + 24) as u64).to_le_bytes());
    out.extend_from_slice(payload);
    out
}

fn header(objects: &[Vec<u8>]) -> Vec<u8> {
    let body: Vec<u8> = objects.concat();
    let mut out = HEADER.to_vec();
    out.extend_from_slice(&((30 + body.len()) as u64).to_le_bytes());
    out.extend_from_slice(&(objects.len() as u32).to_le_bytes());
    out.extend_from_slice(&[1, 2]);
    out.extend_from_slice(&body);
    out
}

fn file_properties(play_ticks: u64, preroll_ms: u64) -> Vec<u8> {
    let mut payload = vec![0u8; 80];
    payload[40..48].copy_from_slice(&play_ticks.to_le_bytes());
    payload[56..64].copy_from_slice(&preroll_ms.to_le_bytes());
    object(FILE_PROPERTIES, &payload)
}

fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

fn content(title: &str, artist: &str) -> Vec<u8> {
    let values = [title, artist, "", "", ""];
    let mut payload = Vec::new();
    for value in values {
        payload.extend_from_slice(&(utf16(value).len() as u16).to_le_bytes());
    }
    for value in values {
        payload.extend_from_slice(&utf16(value));
    }
    object(CONTENT, &payload)
}

fn extended(entries: &[(&str, &str)]) -> Vec<u8> {
    let mut payload = (entries.len() as u16).to_le_bytes().to_vec();
    for (name, value) in entries {
        let name = utf16(name);
        let value = utf16(value);
        payload.extend_from_slice(&(name.len() as u16).to_le_bytes());
        payload.extend_from_slice(&name);
        payload.extend_from_slice(&0u16.to_le_bytes()); // VT_UNICODE
        payload.extend_from_slice(&(value.len() as u16).to_le_bytes());
        payload.extend_from_slice(&value);
    }
    object(EXTENDED, &payload)
}

fn write(dir: &tempfile::TempDir, bytes: &[u8]) -> std::path::PathBuf {
    let path = dir.path().join("sample.wma");
    std::fs::write(&path, bytes).expect("write");
    path
}

#[test]
fn duration_is_play_time_minus_preroll_and_tags_are_read() {
    let dir = tempfile::tempdir().unwrap();
    let bytes = header(&[
        file_properties(50_000_000, 3_000),
        content("Song", "Artist"),
        extended(&[("WM/AlbumTitle", "Album"), ("WM/Genre", "Rock")]),
    ]);
    let path = write(&dir, &bytes);

    let meta = AsfReader.read(&path).expect("tags");
    assert_eq!(meta.title.as_deref(), Some("Song"));
    assert_eq!(meta.artist.as_deref(), Some("Artist"));
    assert_eq!(meta.album.as_deref(), Some("Album"));
    let duration = meta.duration.expect("duration");
    assert_eq!(duration, std::time::Duration::from_secs(2));
    assert_eq!(AsfReader.duration(&path), Some(duration));

    let dispatched = AudioTags::new().read(&path).expect("wma dispatch");
    assert_eq!(dispatched.title.as_deref(), Some("Song"));
}

#[test]
fn untagged_wma_is_no_tag_but_keeps_duration() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(&dir, &header(&[file_properties(30_340_000, 3_000)]));

    assert!(matches!(AsfReader.read(&path), Err(MetaError::NoTag)));
    assert_eq!(
        AsfReader.duration(&path),
        Some(std::time::Duration::from_millis(34))
    );
}

#[test]
fn extended_only_tags_are_enough() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(
        &dir,
        &header(&[
            file_properties(10_000_000, 0),
            extended(&[("WM/AlbumTitle", "Only")]),
        ]),
    );

    let meta = AsfReader.read(&path).expect("album");
    assert_eq!(meta.album.as_deref(), Some("Only"));
    assert_eq!(meta.title, None);
}

#[test]
fn unknown_objects_are_skipped() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(
        &dir,
        &header(&[
            object([0xAA; 16], b"ignored"),
            file_properties(40_000_000, 0),
            content("Later", ""),
        ]),
    );

    let meta = AsfReader.read(&path).expect("tags");
    assert_eq!(meta.title.as_deref(), Some("Later"));
    assert_eq!(meta.duration, Some(std::time::Duration::from_secs(4)));
}

#[test]
fn truncated_and_malformed_headers_are_corrupt() {
    let dir = tempfile::tempdir().unwrap();

    assert!(matches!(
        AsfReader.read(&write(&dir, b"short")),
        Err(MetaError::Corrupt(_))
    ));

    let mut wrong = header(&[file_properties(1, 0)]);
    wrong[0] = 0;
    assert!(matches!(
        AsfReader.read(&write(&dir, &wrong)),
        Err(MetaError::Corrupt(_))
    ));

    let mut bad_size = header(&[file_properties(1, 0)]);
    bad_size[16..24].copy_from_slice(&u64::MAX.to_le_bytes());
    assert!(matches!(
        AsfReader.read(&write(&dir, &bad_size)),
        Err(MetaError::Corrupt(_))
    ));

    let mut tiny_object = HEADER.to_vec();
    tiny_object.extend_from_slice(&(24u64 + 30).to_le_bytes());
    tiny_object.extend_from_slice(&1u32.to_le_bytes());
    tiny_object.extend_from_slice(&[0, 0]);
    tiny_object.extend_from_slice(&[0; 16]);
    tiny_object.extend_from_slice(&8u64.to_le_bytes());
    assert!(matches!(
        AsfReader.read(&write(&dir, &tiny_object)),
        Err(MetaError::Corrupt(_))
    ));
}

#[test]
fn content_description_shorter_than_its_length_table_is_corrupt() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(&dir, &header(&[object(CONTENT, &[0, 0, 0])]));
    assert!(matches!(AsfReader.read(&path), Err(MetaError::Corrupt(_))));
}

#[test]
fn a_path_that_is_not_a_file_is_an_io_error() {
    assert!(matches!(
        AsfReader.read(Path::new("does-not-exist.wma")),
        Err(MetaError::Io(_))
    ));
}
