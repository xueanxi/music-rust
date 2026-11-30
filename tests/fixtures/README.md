# MP3 fixtures

Generated test material for music-rust. Do not edit these files by hand.

## Provenance

All files in `lib/` are derived from `raw/test2.mp3` (ID3v2.4, 44.1 kHz stereo,
4.1 MB), which is the only source material. The generator copies the first 20
complete MPEG-1 Layer III frames after the ID3v2 tag (about 8.4 KB of audio) and
writes the tags listed below. No third-party audio is added.

This is synthetic, non-musical test data extracted for local automated testing
only. It is **not** for redistribution, publication, or any public build.

## Contents

| file | title | artist | notes |
|---|---|---|---|
| 01-qingtian.mp3 | 晴天 | 周杰伦 | normal |
| 02-yekong.mp3 | 夜空中最亮的星 | 逃跑计划 | normal |
| 03-daoxiang.mp3 | 稻香 | 周杰伦 | normal |
| 04-pingfan.mp3 | 平凡之路 | 朴树 | normal |
| 05-qifengle.mp3 | 起风了 | 买辣椒也用券 | normal |
| 06-guangnian.mp3 | 光年之外 | 邓紫棋 | normal |
| 07-hello.mp3 | Hello, World | Various | normal |
| 08-yequ.mp3 | 夜曲 | 周杰伦 | normal |
| 09-long-title.mp3 | 40 个汉字 | 测试艺术家 | normal, long title |
| 10-noid3.mp3 | — | — | no ID3 tag at all |
| 11-truncated.mp3 | 11-truncated | 未知艺术家 | first 60% of the tagged bytes |
| 12-bad-id3.mp3 | 12-bad-id3 | 未知艺术家 | ID3v2 size inflated to 2^28-1, audio intact |

`fixtures.lock` records the sha256 and byte size of every file in `lib/`.

## Regenerating

From the repository root:

```text
cargo run --release --manifest-path tools/fixture-gen/Cargo.toml
cargo run --release --manifest-path tools/fixture-gen/Cargo.toml -- --verify
```

`tools/fixture-gen` is the only writer of this directory. Tests must copy
`lib/` into a `tempfile::tempdir()` and never modify the checked-in fixtures.
