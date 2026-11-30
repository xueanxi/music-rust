# MP3 fixtures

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
