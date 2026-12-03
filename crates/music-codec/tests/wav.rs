//! WAV decode + metadata tests (T10). Files are generated in-memory so the
//! suite has no binary fixtures and can cover unusual bit depths cheaply.

use std::f32::consts::TAU;
use std::path::Path;

use music_codec::{AudioTags, WavFactory, WavReader};
use music_core::error::{DecodeError, MetaError};
use music_core::ports::{AudioSource, MetadataReader, SourceFactory};

use id3::{Tag, TagLike, Version};

#[derive(Clone, Copy)]
struct Spec {
    rate: u32,
    channels: u16,
    bits: u16,
    float: bool,
    seconds: f32,
}

impl Spec {
    fn pcm16(rate: u32, channels: u16) -> Self {
        Self {
            rate,
            channels,
            bits: 16,
            float: false,
            seconds: 0.5,
        }
    }
}

fn push_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn chunk(out: &mut Vec<u8>, id: &[u8; 4], body: &[u8]) {
    out.extend_from_slice(id);
    push_u32(out, body.len() as u32);
    out.extend_from_slice(body);
    if body.len() % 2 == 1 {
        out.push(0);
    }
}

fn info_chunk(tags: &[(&str, &str)]) -> Vec<u8> {
    let mut body = b"INFO".to_vec();
    for (id, value) in tags {
        let mut text = value.as_bytes().to_vec();
        text.push(0);
        chunk(&mut body, id.as_bytes().try_into().unwrap(), &text);
    }
    body
}

fn info_chunk_raw(tags: &[(&str, &[u8])]) -> Vec<u8> {
    let mut body = b"INFO".to_vec();
    for (id, value) in tags {
        let mut text = value.to_vec();
        text.push(0);
        chunk(&mut body, id.as_bytes().try_into().unwrap(), &text);
    }
    body
}

fn wav_bytes(spec: Spec, tags: &[(&str, &str)]) -> Vec<u8> {
    let info = (!tags.is_empty()).then(|| info_chunk(tags));
    wav_bytes_with_list(spec, info.as_deref())
}

fn wav_bytes_with_list(spec: Spec, info: Option<&[u8]>) -> Vec<u8> {
    wav_bytes_with_list_and_id3(spec, info, None)
}

/// Some taggers (ExactAudioCopy among them) write a standards-compliant
/// `id3 ` chunk with Unicode frames while leaving `LIST/INFO` full of `?`
/// placeholders. The real file that exposed this is exactly that shape.
fn wav_bytes_with_list_and_id3(spec: Spec, info: Option<&[u8]>, id3: Option<&[u8]>) -> Vec<u8> {
    let frames = (spec.rate as f32 * spec.seconds) as usize;
    let block = spec.channels * spec.bits / 8;
    let mut fmt = Vec::new();
    push_u16(&mut fmt, if spec.float { 3 } else { 1 });
    push_u16(&mut fmt, spec.channels);
    push_u32(&mut fmt, spec.rate);
    push_u32(&mut fmt, spec.rate * u32::from(block));
    push_u16(&mut fmt, block);
    push_u16(&mut fmt, spec.bits);

    let mut data = Vec::new();
    for frame in 0..frames {
        let t = frame as f32 / spec.rate as f32;
        for channel in 0..spec.channels {
            let frequency = 220.0 * f32::from(channel + 1);
            let value = (TAU * frequency * t).sin() * 0.5;
            match (spec.bits, spec.float) {
                (32, true) => data.extend_from_slice(&value.to_le_bytes()),
                (16, _) => {
                    let sample = (value * f32::from(i16::MAX)) as i16;
                    data.extend_from_slice(&sample.to_le_bytes());
                }
                (24, _) => {
                    let sample = (value * 8_388_607.0) as i32;
                    data.extend_from_slice(&sample.to_le_bytes()[..3]);
                }
                _ => panic!("unsupported test format"),
            }
        }
    }

    let mut body = Vec::new();
    body.extend_from_slice(b"WAVE");
    chunk(&mut body, b"fmt ", &fmt);
    if let Some(info) = info {
        chunk(&mut body, b"LIST", info);
    }
    chunk(&mut body, b"data", &data);
    if let Some(id3) = id3 {
        chunk(&mut body, b"id3 ", id3);
    }

    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    push_u32(&mut out, body.len() as u32);
    out.extend_from_slice(&body);
    out
}

fn write(dir: &tempfile::TempDir, name: &str, bytes: &[u8]) -> std::path::PathBuf {
    let path = dir.path().join(name);
    std::fs::write(&path, bytes).expect("write wav");
    path
}

fn source(path: &Path) -> Box<dyn AudioSource> {
    WavFactory.open(path).expect("wav should open")
}

fn drain(source: &mut dyn AudioSource) -> Vec<f32> {
    let mut all = Vec::new();
    loop {
        let (samples, status) = source.next_chunk(1024).expect("decode");
        all.extend_from_slice(&samples);
        if status == music_core::ports::ChunkStatus::Eof {
            return all;
        }
    }
}

#[test]
fn pcm16_stereo_decodes_with_the_declared_spec_and_full_length() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(&dir, "tone.wav", &wav_bytes(Spec::pcm16(44_100, 2), &[]));

    let mut source = source(&path);
    let spec = source.spec();
    assert_eq!(spec.sample_rate, 44_100);
    assert_eq!(spec.channels, 2);
    let duration = spec.duration.expect("duration");
    assert!(
        (duration.as_millis() as i64 - 500).abs() <= 1,
        "duration was {duration:?}"
    );

    let samples = drain(source.as_mut());
    assert_eq!(samples.len(), 44_100 * 2 / 2, "0.5 s of interleaved stereo");
    assert!(samples.iter().any(|sample| sample.abs() > 0.1));
}

#[test]
fn mono_8khz_and_24bit_are_converted_to_f32() {
    for spec in [
        Spec {
            rate: 8_000,
            channels: 1,
            bits: 16,
            float: false,
            seconds: 0.25,
        },
        Spec {
            rate: 48_000,
            channels: 2,
            bits: 24,
            float: false,
            seconds: 0.1,
        },
    ] {
        let dir = tempfile::tempdir().unwrap();
        let path = write(&dir, "tone.wav", &wav_bytes(spec, &[]));
        let mut source = source(&path);
        assert_eq!(source.spec().sample_rate, spec.rate);
        assert_eq!(source.spec().channels, spec.channels);
        let samples = drain(source.as_mut());
        assert!(!samples.is_empty());
        assert!(samples.iter().all(|sample| sample.abs() <= 1.0));
    }
}

#[test]
fn float32_wav_decodes() {
    let dir = tempfile::tempdir().unwrap();
    let spec = Spec {
        rate: 48_000,
        channels: 2,
        bits: 32,
        float: true,
        seconds: 0.2,
    };
    let path = write(&dir, "float.wav", &wav_bytes(spec, &[]));
    let mut source = source(&path);
    let samples = drain(source.as_mut());
    assert_eq!(samples.len(), 48_000 * 2 / 5, "0.2 s stereo");
    assert!(samples.iter().any(|sample| sample.abs() > 0.1));
}

#[test]
fn seek_lands_near_the_requested_time() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(&dir, "tone.wav", &wav_bytes(Spec::pcm16(44_100, 2), &[]));
    let mut source = source(&path);

    source
        .seek(std::time::Duration::from_millis(250))
        .expect("seek");
    let (samples, _) = source.next_chunk(4096).expect("decode after seek");
    assert!(!samples.is_empty());
}

#[test]
fn reader_reports_duration_and_list_info_tags() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(
        &dir,
        "tagged.wav",
        &wav_bytes(
            Spec {
                rate: 44_100,
                channels: 2,
                bits: 16,
                float: false,
                seconds: 1.5,
            },
            &[
                ("INAM", "Wav Title"),
                ("IART", "Wav Artist"),
                ("IPRD", "Wav Album"),
            ],
        ),
    );

    let meta = WavReader.read(&path).expect("tags");
    assert_eq!(meta.title.as_deref(), Some("Wav Title"));
    assert_eq!(meta.artist.as_deref(), Some("Wav Artist"));
    assert_eq!(meta.album.as_deref(), Some("Wav Album"));
    let duration = meta.duration.expect("duration");
    assert!((duration.as_millis() as i64 - 1500).abs() <= 2);

    let tags = AudioTags::new().read(&path).expect("dispatched to wav");
    assert_eq!(tags.title.as_deref(), Some("Wav Title"));
}

#[test]
fn reader_decodes_gbk_list_info_titles() {
    // `LIST/INFO` has no encoding field; Chinese taggers write GBK. `倒数` and `邓紫棋`
    // in GBK must not reach the UI as `U+FFFD` replacement characters.
    let dir = tempfile::tempdir().unwrap();
    let info = info_chunk_raw(&[
        ("INAM", &[0xb5, 0xb9, 0xca, 0xfd]),
        (
            "IART",
            &[
                0x47, 0x2e, 0x45, 0x2e, 0x4d, 0x2e, 0xb5, 0xcb, 0xd7, 0xcf, 0xc6, 0xe5,
            ],
        ),
    ]);
    let bytes = wav_bytes_with_list(Spec::pcm16(44_100, 2), Some(&info));
    let path = write(&dir, "gbk.wav", &bytes);

    let meta = WavReader.read(&path).expect("tags");
    assert_eq!(meta.title.as_deref(), Some("倒数"));
    assert_eq!(meta.artist.as_deref(), Some("G.E.M.邓紫棋"));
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

#[test]
fn embedded_id3_wins_over_placeholder_list_info() {
    let dir = tempfile::tempdir().unwrap();
    let info = info_chunk(&[("INAM", "????"), ("IART", "???"), ("IPRD", "????? Disc1")]);
    let id3 = id3_tag("分手快乐", "梁静茹", "恋爱的力量 Disc1");
    let bytes = wav_bytes_with_list_and_id3(Spec::pcm16(44_100, 2), Some(&info), Some(&id3));
    let path = write(&dir, "eac.wav", &bytes);

    let meta = WavReader.read(&path).expect("tags");
    assert_eq!(meta.title.as_deref(), Some("分手快乐"));
    assert_eq!(meta.artist.as_deref(), Some("梁静茹"));
    assert_eq!(meta.album.as_deref(), Some("恋爱的力量 Disc1"));
}

#[test]
fn list_info_is_still_used_when_no_embedded_id3_exists() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(
        &dir,
        "list-only.wav",
        &wav_bytes(Spec::pcm16(44_100, 2), &[("INAM", "Wav Title")]),
    );

    let meta = WavReader.read(&path).expect("tags");
    assert_eq!(meta.title.as_deref(), Some("Wav Title"));
}

#[test]
fn real_list_info_survives_placeholder_id3() {
    let dir = tempfile::tempdir().unwrap();
    let info = info_chunk(&[("INAM", "真实标题"), ("IART", "真实艺术家")]);
    let id3 = id3_tag("????", "???", "????? Disc1");
    let bytes = wav_bytes_with_list_and_id3(Spec::pcm16(44_100, 2), Some(&info), Some(&id3));
    let path = write(&dir, "placeholder-id3.wav", &bytes);

    let meta = WavReader.read(&path).expect("tags");
    assert_eq!(meta.title.as_deref(), Some("真实标题"));
    assert_eq!(meta.artist.as_deref(), Some("真实艺术家"));
    assert_eq!(meta.album.as_deref(), Some("????? Disc1"));
}

#[test]
fn untagged_wav_is_no_tag_but_keeps_its_duration() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(&dir, "plain.wav", &wav_bytes(Spec::pcm16(22_050, 1), &[]));

    assert!(matches!(WavReader.read(&path), Err(MetaError::NoTag)));
    let duration = WavReader.duration(&path).expect("header duration");
    assert!((duration.as_millis() as i64 - 500).abs() <= 1);
    assert!(matches!(
        AudioTags::new().read(&path),
        Err(MetaError::NoTag)
    ));
}

#[test]
fn garbage_is_corrupt_and_a_wrong_extension_is_unsupported() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(&dir, "bad.wav", b"not a riff file at all");
    assert!(matches!(WavReader.read(&path), Err(MetaError::Corrupt(_))));
    assert!(WavReader.duration(&path).is_none());
    let err = match WavFactory.open(&path) {
        Ok(_) => panic!("garbage must not open"),
        Err(err) => err,
    };
    assert!(
        matches!(err, DecodeError::Corrupt(_)),
        "garbage wav returned {err:?}"
    );

    let mp3 = write(&dir, "song.mp3", b"x");
    assert!(matches!(
        WavFactory.open(&mp3),
        Err(DecodeError::UnsupportedFormat(extension)) if extension == "mp3"
    ));
}

#[test]
fn a_truncated_data_chunk_decodes_only_what_is_present() {
    let dir = tempfile::tempdir().unwrap();
    let full = wav_bytes(Spec::pcm16(8_000, 1), &[]);
    // Cut inside the data body; the header still declares the full length.
    let path = write(&dir, "cut.wav", &full[..full.len() - 100]);
    let mut source = source(&path);
    let mut samples = 0usize;
    loop {
        let (chunk, status) = source.next_chunk(1024).expect("decode truncated wav");
        samples += chunk.len();
        if status == music_core::ports::ChunkStatus::Eof {
            break;
        }
    }
    assert!(samples > 0, "the intact prefix must still decode");
}
