//! Generates the deterministic MP3 fixtures used by the music-rust test suite.
//!
//! This is a standalone crate (excluded from the workspace) and the only writer of
//! `tests/fixtures`. Run from the repository root:
//!
//! ```text
//! cargo run --manifest-path tools/fixture-gen/Cargo.toml
//! cargo run --manifest-path tools/fixture-gen/Cargo.toml -- --verify
//! ```
//!
//! The source material is `raw/test2.mp3`. Only the first 20 complete MPEG-1 Layer III
//! frames are copied, so the normal fixtures are roughly 8.4 KB.

use anyhow::{anyhow, bail, Context, Result};
use id3::{ErrorKind, Tag, TagLike, Version};
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;

const FRAME_COUNT: usize = 20;
const TRUNCATED_PERCENT: usize = 60;
const GARBAGE_BYTES: usize = 4_096;
const FIXTURE_DIR: &str = "tests/fixtures";
const LONG_TITLE: &str =
    "这是一个特别特别长的歌曲标题用来测试歌曲列表在窄窗口下究竟如何截断和省略显示效果";

struct TagSpec {
    file: &'static str,
    title: &'static str,
    artist: &'static str,
    album: &'static str,
}

const TAGGED: [TagSpec; 9] = [
    TagSpec {
        file: "01-qingtian.mp3",
        title: "晴天",
        artist: "周杰伦",
        album: "叶惠美",
    },
    TagSpec {
        file: "02-yekong.mp3",
        title: "夜空中最亮的星",
        artist: "逃跑计划",
        album: "世界",
    },
    TagSpec {
        file: "03-daoxiang.mp3",
        title: "稻香",
        artist: "周杰伦",
        album: "魔杰座",
    },
    TagSpec {
        file: "04-pingfan.mp3",
        title: "平凡之路",
        artist: "朴树",
        album: "平凡之路",
    },
    TagSpec {
        file: "05-qifengle.mp3",
        title: "起风了",
        artist: "买辣椒也用券",
        album: "起风了",
    },
    TagSpec {
        file: "06-guangnian.mp3",
        title: "光年之外",
        artist: "邓紫棋",
        album: "光年之外",
    },
    TagSpec {
        file: "07-hello.mp3",
        title: "Hello, World",
        artist: "Various",
        album: "Various",
    },
    TagSpec {
        file: "08-yequ.mp3",
        title: "夜曲",
        artist: "周杰伦",
        album: "十一月的萧邦",
    },
    TagSpec {
        file: "09-long-title.mp3",
        title: LONG_TITLE,
        artist: "测试艺术家",
        album: "测试专辑",
    },
];

const NO_ID3: &str = "10-noid3.mp3";

const TRUNCATED: TagSpec = TagSpec {
    file: "11-truncated.mp3",
    title: "11-truncated",
    artist: "未知艺术家",
    album: "未知专辑",
};

const BAD_ID3: TagSpec = TagSpec {
    file: "12-bad-id3.mp3",
    title: "12-bad-id3",
    artist: "未知艺术家",
    album: "未知专辑",
};

const GARBAGE: TagSpec = TagSpec {
    file: "13-garbage.mp3",
    title: "13-garbage",
    artist: "未知艺术家",
    album: "未知专辑",
};

fn main() {
    if let Err(err) = run() {
        eprintln!("fixture-gen: {err:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let mut root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    root.pop();
    root.pop();

    let mut verify_only = false;
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--verify" => verify_only = true,
            "--root" => {
                i += 1;
                let value = args.get(i).ok_or_else(|| anyhow!("--root needs a path"))?;
                root = PathBuf::from(value);
            }
            "--help" | "-h" => {
                println!(
                    "usage: fixture-gen [--verify] [--root PATH]\n\
                     \n\
                     Default: regenerate tests/fixtures/lib and tests/fixtures/fixtures.lock,\n\
                     then verify every fixture. --verify only checks existing files."
                );
                return Ok(());
            }
            other => bail!("unknown argument: {other}"),
        }
        i += 1;
    }

    assert_eq!(
        LONG_TITLE.chars().count(),
        40,
        "09-long-title must contain exactly 40 characters"
    );

    if !verify_only {
        generate(&root)?;
    }
    let ok = verify(&root)?;
    if !ok {
        bail!("one or more fixtures failed verification");
    }
    Ok(())
}

fn generate(root: &Path) -> Result<()> {
    let source = root.join("raw/test2.mp3");
    let data = fs::read(&source).with_context(|| format!("read {}", source.display()))?;

    let audio_start = id3_audio_start(&data)
        .with_context(|| format!("{} is not a valid ID3v2 file", source.display()))?;
    let audio = first_frames(&data, audio_start, FRAME_COUNT)?;
    println!(
        "source: {} ({} bytes, ID3v2 audio start {}, {} frames, {} bytes of audio)",
        source.display(),
        data.len(),
        audio_start,
        FRAME_COUNT,
        audio.len()
    );

    let fixtures = root.join(FIXTURE_DIR);
    let lib = fixtures.join("lib");
    if lib.exists() {
        fs::remove_dir_all(&lib).with_context(|| format!("clean {}", lib.display()))?;
    }
    fs::create_dir_all(&lib).with_context(|| format!("create {}", lib.display()))?;

    for spec in &TAGGED {
        write_tagged(&lib.join(spec.file), audio, spec)?;
    }

    fs::write(lib.join(NO_ID3), audio).context("write 10-noid3")?;

    let truncated_path = lib.join(TRUNCATED.file);
    write_tagged(&truncated_path, audio, &TRUNCATED)?;
    let full = fs::read(&truncated_path)?;
    let cut = full.len() * TRUNCATED_PERCENT / 100;
    fs::write(&truncated_path, &full[..cut]).context("truncate 11-truncated")?;

    let bad_path = lib.join(BAD_ID3.file);
    write_tagged(&bad_path, audio, &BAD_ID3)?;
    let mut bad = fs::read(&bad_path)?;
    if bad.get(0..3) != Some(b"ID3") {
        bail!("12-bad-id3 was not written with an ID3v2 header");
    }
    // Inflate the syncsafe size to the maximum (2^28 - 1 bytes). Readers trust it and
    // run past EOF; the audio frames after the real tag are untouched.
    bad[6..10].copy_from_slice(&[0x7F; 4]);
    fs::write(&bad_path, &bad).context("corrupt 12-bad-id3 ID3 size")?;

    let garbage = garbage_bytes(GARBAGE_BYTES);
    write_tagged(&lib.join(GARBAGE.file), &garbage, &GARBAGE)?;

    write_lock(&fixtures)?;
    write_readme(&fixtures)?;
    println!(
        "wrote 13 fixtures and fixtures.lock under {}",
        fixtures.display()
    );
    Ok(())
}

fn write_tagged(path: &Path, audio: &[u8], spec: &TagSpec) -> Result<()> {
    fs::write(path, audio).with_context(|| format!("write audio to {}", path.display()))?;
    let mut tag = Tag::new();
    tag.set_title(spec.title);
    tag.set_artist(spec.artist);
    tag.set_album(spec.album);
    tag.write_to_path(path, Version::Id3v24)
        .with_context(|| format!("write ID3v2.4 tag to {}", path.display()))?;
    Ok(())
}

/// Deterministic non-MPEG noise. 0xFF is removed so no accidental frame sync can appear.
fn garbage_bytes(len: usize) -> Vec<u8> {
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let mut out = Vec::with_capacity(len);
    while out.len() < len {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let byte = (state >> 33) as u8;
        out.push(if byte == 0xFF { 0xFE } else { byte });
    }
    out
}

fn write_lock(fixtures: &Path) -> Result<()> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(fixtures.join("lib"))? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            entries.push(entry.path());
        }
    }
    entries.sort();
    let mut out = String::from("# sha256  size  path\n");
    for path in entries {
        let bytes = fs::read(&path)?;
        let name = path
            .file_name()
            .ok_or_else(|| anyhow!("bad fixture path {}", path.display()))?
            .to_string_lossy();
        writeln!(out, "{}  {}  lib/{}", hex_sha256(&bytes), bytes.len(), name)?;
    }
    fs::write(fixtures.join("fixtures.lock"), out).context("write fixtures.lock")?;
    Ok(())
}

fn write_readme(fixtures: &Path) -> Result<()> {
    let readme = r#"# MP3 fixtures

Generated test material for music-rust. Do not edit these files by hand.

## Provenance

All files in `lib/` are derived from `raw/test2.mp3` (ID3v2.4, 44.1 kHz stereo,
4.1 MB), which is the only source material. The generator copies the first 20
complete MPEG-1 Layer III frames after the ID3v2 tag (8,358 bytes, about 8.4 KB)
and writes the titles/artists/albums below. No other audio source is used.

This is a short technical excerpt for local automated testing only. It is
**not** for redistribution, publication, or any public build.

## Contents

`duration` is the real track length; the UI shows sub-second tracks as `0:00`.
A 20-frame fixture is 0.522 s.

| file | title | artist | duration | notes |
|---|---|---|---|---|
| 01-qingtian.mp3 | 晴天 | 周杰伦 | 0:00 | normal |
| 02-yekong.mp3 | 夜空中最亮的星 | 逃跑计划 | 0:00 | normal |
| 03-daoxiang.mp3 | 稻香 | 周杰伦 | 0:00 | normal |
| 04-pingfan.mp3 | 平凡之路 | 朴树 | 0:00 | normal |
| 05-qifengle.mp3 | 起风了 | 买辣椒也用券 | 0:00 | normal |
| 06-guangnian.mp3 | 光年之外 | 邓紫棋 | 0:00 | normal |
| 07-hello.mp3 | Hello, World | Various | 0:00 | normal |
| 08-yequ.mp3 | 夜曲 | 周杰伦 | 0:00 | normal |
| 09-long-title.mp3 | 40 个汉字 | 测试艺术家 | 0:00 | normal, long title |
| 10-noid3.mp3 | — | — | 0:00 | no ID3 tag at all |
| 11-truncated.mp3 | 11-truncated | 未知艺术家 | ~0.29 s | plays, ends early, no problem flag; first 60% of tagged bytes |
| 12-bad-id3.mp3 | 12-bad-id3 | 未知艺术家 | 0:00 | ID3v2 size inflated to 2^28-1, audio intact |
| 13-garbage.mp3 | 13-garbage | 未知艺术家 | — | valid tag, body has 4,096 non-MPEG bytes |

`fixtures.lock` records the sha256 and byte size of every file in `lib/`.

## Known limitations

- Every 20-frame fixture decodes to 0.522 s (19 packets: the source starts with a
  Xing/Info frame that symphonia discards). The UI displays it as `0:00`.
- `11-truncated.mp3` keeps about 0.29 s of frame slots (the verifier decodes 10
  packets, ~0.26 s, after the Xing frame). **Truncation is not detectable via a
  symphonia error**: symphonia 0.6.1 maps an incomplete final frame to a clean
  end-of-stream (`Ok(None)`) with fewer packets. A caller that must report
  `DecodeFailed` has to compare the decoded packet count/duration with a complete
  reference; it cannot wait for an error.
- `13-garbage.mp3` is the opposite case: the ID3v2.4 tag is valid, so tag reading
  succeeds, but the body has no MPEG frames and symphonia's probe fails outright.
  It yields `DecodeFailed`, not a short successful decode.

## Regenerating

From the repository root:

```text
cargo run --release --manifest-path tools/fixture-gen/Cargo.toml
cargo run --release --manifest-path tools/fixture-gen/Cargo.toml -- --verify
```

`tools/fixture-gen` is the only writer of this directory. Tests must copy
`lib/` into a `tempfile::tempdir()` and never modify the checked-in fixtures.
"#;
    fs::write(fixtures.join("README.md"), readme).context("write fixtures README")?;
    Ok(())
}

/// Returns the offset of the first audio byte according to the ID3v2 header.
fn id3_audio_start(data: &[u8]) -> Result<usize> {
    if data.len() < 10 || &data[0..3] != b"ID3" {
        bail!("missing ID3v2 header");
    }
    let flags = data[5];
    let mut size = 0usize;
    for (shift, &byte) in data[6..10].iter().enumerate() {
        if byte & 0x80 != 0 {
            bail!("non-syncsafe ID3v2 size byte");
        }
        size |= (byte as usize) << (7 * (3 - shift));
    }
    let footer = if flags & 0x10 != 0 { 10 } else { 0 };
    let start = 10usize
        .checked_add(size)
        .and_then(|v| v.checked_add(footer))
        .ok_or_else(|| anyhow!("ID3v2 size overflow"))?;
    if start > data.len() {
        bail!("ID3v2 size {} points past EOF ({} bytes)", size, data.len());
    }
    Ok(start)
}

const BITRATES_KBPS: [u32; 16] = [
    0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 0,
];
const SAMPLE_RATES: [u32; 4] = [44_100, 48_000, 32_000, 0];

/// Length of a complete MPEG-1 Layer III frame starting at `off`, if the header is valid.
fn frame_len_at(data: &[u8], off: usize) -> Option<usize> {
    let header = data.get(off..off + 4)?;
    if header[0] != 0xFF || !matches!(header[1], 0xFB | 0xFA | 0xF3 | 0xF2) {
        return None;
    }
    let h = u32::from_be_bytes([header[0], header[1], header[2], header[3]]);
    if h >> 21 != 0x7FF {
        return None;
    }
    let version = (h >> 19) & 0b11;
    let layer = (h >> 17) & 0b11;
    if version != 0b11 || layer != 0b01 {
        return None;
    }
    let bitrate_index = ((h >> 12) & 0b1111) as usize;
    let sample_rate_index = ((h >> 10) & 0b11) as usize;
    let padding = ((h >> 9) & 0b1) as usize;
    let bitrate = BITRATES_KBPS[bitrate_index];
    let sample_rate = SAMPLE_RATES[sample_rate_index];
    if bitrate == 0 || sample_rate == 0 {
        return None;
    }
    let len = 144 * bitrate as usize * 1000 / sample_rate as usize + padding;
    if off.checked_add(len)? <= data.len() {
        Some(len)
    } else {
        None
    }
}

/// Finds a run of at least three consecutive valid frames, to avoid false syncs in tag data.
fn find_audio_start(data: &[u8], from: usize) -> Option<usize> {
    let mut off = from;
    while off + 4 <= data.len() {
        if let Some(len) = frame_len_at(data, off) {
            if let Some(len2) = frame_len_at(data, off + len) {
                if frame_len_at(data, off + len + len2).is_some() {
                    return Some(off);
                }
            }
        }
        off += 1;
    }
    None
}

fn first_frames(data: &[u8], audio_start: usize, count: usize) -> Result<&[u8]> {
    let first = find_audio_start(data, audio_start)
        .ok_or_else(|| anyhow!("no valid MPEG-1 Layer III frame at or after {audio_start}"))?;
    let mut off = first;
    for index in 0..count {
        let len = frame_len_at(data, off)
            .ok_or_else(|| anyhow!("frame {index} at {off} is not a complete valid frame"))?;
        off += len;
    }
    Ok(&data[first..off])
}

#[derive(Debug)]
struct DecodeReport {
    packets: usize,
    frames: usize,
}

#[derive(Debug)]
enum DecodeFailure {
    Probe(String),
    Demux(String),
    Decode(String),
    Empty,
}

impl DecodeFailure {
    fn label(&self) -> String {
        match self {
            DecodeFailure::Probe(msg) => format!("probe: {msg}"),
            DecodeFailure::Demux(msg) => {
                if let Some(rest) = msg.strip_prefix("unexpected EOF ") {
                    format!("EOF {rest}")
                } else {
                    format!("demux: {msg}")
                }
            }
            DecodeFailure::Decode(msg) => format!("decode: {msg}"),
            DecodeFailure::Empty => "no packets".to_string(),
        }
    }

    fn looks_like_eof(&self) -> bool {
        let label = self.label().to_ascii_lowercase();
        label.contains("eof")
            || label.contains("end of stream")
            || label.contains("unexpected end")
            || label.contains("truncat")
    }
}

fn decode_file(path: &Path) -> Result<DecodeReport, DecodeFailure> {
    decode_file_expect(path, None)
}

fn decode_file_expect(
    path: &Path,
    expected_packets: Option<usize>,
) -> Result<DecodeReport, DecodeFailure> {
    let file = fs::File::open(path).map_err(|e| DecodeFailure::Probe(e.to_string()))?;
    decode_source(Box::new(file), expected_packets)
}

fn decode_memory(
    bytes: &[u8],
    expected_packets: Option<usize>,
) -> Result<DecodeReport, DecodeFailure> {
    decode_source(Box::new(Cursor::new(bytes.to_vec())), expected_packets)
}

fn decode_source(
    source: Box<dyn MediaSource>,
    expected_packets: Option<usize>,
) -> Result<DecodeReport, DecodeFailure> {
    let mss = MediaSourceStream::new(source, Default::default());
    let mut hint = Hint::new();
    hint.with_extension("mp3");
    let mut format = symphonia::default::get_probe()
        .probe(
            &hint,
            mss,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(|e| DecodeFailure::Probe(e.to_string()))?;

    let (track_id, mut decoder) = {
        let track = format
            .default_track(TrackType::Audio)
            .ok_or_else(|| DecodeFailure::Probe("no audio track".into()))?;
        let params = track
            .codec_params
            .as_ref()
            .ok_or_else(|| DecodeFailure::Probe("track has no codec parameters".into()))?;
        let audio_params = params
            .audio()
            .ok_or_else(|| DecodeFailure::Probe("track is not audio".into()))?;
        let decoder = symphonia::default::get_codecs()
            .make_audio_decoder(audio_params, &AudioDecoderOptions::default())
            .map_err(|e| DecodeFailure::Probe(format!("decoder: {e}")))?;
        (track.id, decoder)
    };

    let mut packets = 0usize;
    let mut frames = 0usize;
    loop {
        let packet = match format.next_packet() {
            Ok(Some(packet)) => packet,
            Ok(None) => break,
            Err(SymError::ResetRequired) => {
                return Err(DecodeFailure::Demux("reset required".into()))
            }
            Err(err) => return Err(DecodeFailure::Demux(err.to_string())),
        };
        if packet.track_id != track_id {
            continue;
        }
        packets += 1;
        match decoder.decode(&packet) {
            Ok(_) => frames += 1,
            Err(SymError::DecodeError(msg)) => return Err(DecodeFailure::Decode(msg.to_string())),
            Err(SymError::IoError(err)) => return Err(DecodeFailure::Decode(err.to_string())),
            Err(err) => return Err(DecodeFailure::Decode(err.to_string())),
        }
    }
    if packets == 0 {
        return Err(DecodeFailure::Empty);
    }
    if let Some(expected) = expected_packets {
        if packets < expected {
            return Err(DecodeFailure::Demux(format!(
                "unexpected EOF after {packets}/{expected} packets"
            )));
        }
    }
    Ok(DecodeReport { packets, frames })
}

fn decoded_enough(report: &DecodeReport, expected: usize) -> bool {
    report.packets >= expected && report.frames >= expected
}

fn verify(root: &Path) -> Result<bool> {
    let fixtures = root.join(FIXTURE_DIR);
    let lib = fixtures.join("lib");
    let mut all_ok = true;

    println!();
    println!(
        "{:<22} {:<8} {:<26} {:<10} verdict",
        "file", "probe", "decode", "id3"
    );
    println!("{}", "-".repeat(74));

    let mut full_packets = None;
    for spec in &TAGGED {
        let path = lib.join(spec.file);
        let direct = decode_file_expect(&path, full_packets);
        if full_packets.is_none() {
            if let Ok(report) = &direct {
                full_packets = Some(report.packets);
            }
        }
        let expected = full_packets.unwrap_or(FRAME_COUNT.saturating_sub(1));
        let id3 = check_tag(&path, Some(spec), false);
        let decode_ok = matches!(&direct, Ok(report) if decoded_enough(report, expected));
        let ok = decode_ok && id3.ok;
        all_ok &= ok;
        print_row(
            spec.file,
            probe_label(&direct),
            decode_label(&direct),
            &id3.label,
            ok,
        );
    }

    let expected_packets = full_packets
        .ok_or_else(|| anyhow!("could not establish the reference decoded packet count"))?;

    {
        let path = lib.join(NO_ID3);
        let direct = decode_file_expect(&path, Some(expected_packets));
        let id3 = check_tag(&path, None, false);
        let decode_ok = matches!(&direct, Ok(report) if decoded_enough(report, expected_packets));
        let ok = decode_ok && id3.ok;
        all_ok &= ok;
        print_row(
            NO_ID3,
            probe_label(&direct),
            decode_label(&direct),
            &id3.label,
            ok,
        );
    }

    {
        let path = lib.join(TRUNCATED.file);
        let direct = decode_file_expect(&path, Some(expected_packets));
        let id3 = check_tag(&path, Some(&TRUNCATED), false);
        let decode_failed_as_expected = match &direct {
            Err(err) => err.looks_like_eof(),
            Ok(_) => false,
        };
        let ok = decode_failed_as_expected && id3.ok;
        all_ok &= ok;
        print_row(
            TRUNCATED.file,
            probe_label(&direct),
            decode_label(&direct),
            &id3.label,
            ok,
        );
    }

    {
        let path = lib.join(BAD_ID3.file);
        let bytes = fs::read(&path)?;
        let direct = decode_file(&path);
        let probe_failed = matches!(&direct, Err(DecodeFailure::Probe(_)));
        let stripped = find_audio_start(&bytes, 10)
            .ok_or_else(|| anyhow!("12-bad-id3 has no intact audio frames"))?;
        let intact = decode_memory(&bytes[stripped..], Some(expected_packets));
        let id3 = check_tag(&path, None, true);
        let audio_ok = matches!(&intact, Ok(report) if decoded_enough(report, expected_packets));
        let ok = probe_failed && audio_ok && id3.ok;
        all_ok &= ok;
        print_row(
            BAD_ID3.file,
            if direct.is_ok() {
                "ok".into()
            } else {
                "fail".into()
            },
            match &intact {
                Ok(report) => format!("{} pkts*", report.packets),
                Err(err) => err.label(),
            },
            &id3.label,
            ok,
        );
    }

    {
        let path = lib.join(GARBAGE.file);
        let direct = decode_file(&path);
        let id3 = check_tag(&path, Some(&GARBAGE), false);
        let probe_failed = matches!(&direct, Err(DecodeFailure::Probe(_)));
        let zero_packets = direct.is_err();
        let ok = probe_failed && zero_packets && id3.ok;
        all_ok &= ok;
        print_row(
            GARBAGE.file,
            probe_label(&direct),
            "0 pkts".into(),
            &id3.label,
            ok,
        );
    }

    println!("{}", "-".repeat(74));
    println!(
        "* 12-bad-id3 decoded after stripping the tag; 19/20 packets expected (Xing/Info frame)"
    );
    println!();

    let lock_ok = verify_lock(&fixtures)?;
    all_ok &= lock_ok;
    println!("fixtures.lock: {}", if lock_ok { "ok" } else { "MISMATCH" });

    println!("verification: {}", if all_ok { "PASS" } else { "FAIL" });
    Ok(all_ok)
}

struct TagCheck {
    label: String,
    ok: bool,
}

fn check_tag(path: &Path, expected: Option<&TagSpec>, expect_error: bool) -> TagCheck {
    match Tag::read_from_path(path) {
        Ok(tag) => {
            if expect_error {
                return TagCheck {
                    label: "UNEXPECTED".into(),
                    ok: false,
                };
            }
            let Some(expected) = expected else {
                return TagCheck {
                    label: "UNEXPECTED".into(),
                    ok: false,
                };
            };
            let title = tag.title().unwrap_or("<none>");
            let artist = tag.artist().unwrap_or("<none>");
            let album = tag.album().unwrap_or("<none>");
            let ok =
                title == expected.title && artist == expected.artist && album == expected.album;
            TagCheck {
                label: if ok {
                    "ok".into()
                } else {
                    format!("mismatch: {title} / {artist} / {album}")
                },
                ok,
            }
        }
        Err(err) => {
            if expected.is_some() && !expect_error {
                TagCheck {
                    label: err.to_string(),
                    ok: false,
                }
            } else if expected.is_none() && !expect_error {
                let ok = matches!(err.kind, ErrorKind::NoTag);
                TagCheck {
                    label: if ok { "NoTag".into() } else { err.to_string() },
                    ok,
                }
            } else {
                TagCheck {
                    label: "error".into(),
                    ok: true,
                }
            }
        }
    }
}

fn probe_label(result: &Result<DecodeReport, DecodeFailure>) -> String {
    match result {
        Ok(_) => "ok".into(),
        Err(DecodeFailure::Probe(_)) => "fail".into(),
        Err(_) => "ok".into(),
    }
}

fn decode_label(result: &Result<DecodeReport, DecodeFailure>) -> String {
    match result {
        Ok(report) => format!("{} pkts", report.packets),
        Err(err) => err.label(),
    }
}

fn print_row(file: &str, probe: String, decode: String, id3: &str, ok: bool) {
    println!(
        "{:<22} {:<8} {:<26} {:<10} {}",
        file,
        probe,
        trim(&decode, 26),
        trim(id3, 10),
        if ok { "PASS" } else { "FAIL" }
    );
}

fn trim(value: &str, width: usize) -> String {
    if value.chars().count() <= width {
        value.to_string()
    } else {
        let prefix: String = value.chars().take(width.saturating_sub(1)).collect();
        format!("{prefix}…")
    }
}

fn verify_lock(fixtures: &Path) -> Result<bool> {
    let lock_path = fixtures.join("fixtures.lock");
    let lock =
        fs::read_to_string(&lock_path).with_context(|| format!("read {}", lock_path.display()))?;
    let mut expected = std::collections::BTreeMap::new();
    for line in lock.lines() {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let mut parts = line.split_whitespace();
        let hash = parts
            .next()
            .ok_or_else(|| anyhow!("bad lock line: {line}"))?;
        let size: u64 = parts
            .next()
            .ok_or_else(|| anyhow!("bad lock line: {line}"))?
            .parse()
            .with_context(|| format!("bad size in lock line: {line}"))?;
        let path = parts
            .next()
            .ok_or_else(|| anyhow!("bad lock line: {line}"))?;
        expected.insert(path.to_string(), (hash.to_string(), size));
    }

    let mut actual = std::collections::BTreeMap::new();
    for entry in fs::read_dir(fixtures.join("lib"))? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let bytes = fs::read(entry.path())?;
        actual.insert(
            format!("lib/{name}"),
            (hex_sha256(&bytes), bytes.len() as u64),
        );
    }
    Ok(expected == actual)
}

fn hex_sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        write!(out, "{byte:02x}").expect("writing to String cannot fail");
    }
    out
}
