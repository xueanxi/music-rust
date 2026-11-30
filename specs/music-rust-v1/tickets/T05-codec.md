# T05 — codec：symphonia 解码 + id3 标签

blocked_by: T02
blocks: T08

## 目标

实现 `SourceFactory`/`AudioSource`（symphonia）与 `MetadataReader`（id3），并处理“ID3 损坏导致整个文件 probe 失败”的现实问题。

## 范围

`crates/music-codec/src/`：

- `mp3.rs`：`Mp3Factory`（扩展名 `mp3`）、`Mp3Source`。
  - `symphonia` 必须 `default-features = false, features = ["mp3","id3v2","id3v1"]`（默认不含 mp3，否则 `Unsupported`）。
  - 0.6 API：`probe.probe()`、`Hint::with_extension(&mut self)`、`next_packet() -> Result<Option<Packet>>`、`GenericAudioBufferRef`、`track.codec_params: Option<CodecParameters>`。
  - 输出交错 f32；`next_chunk(max_frames)` 按帧切；`ChunkStatus::Eof`。
  - `seek`：`format.seek(SeekTo::Time{..}, &mut decoder)` 后 `decoder.reset()`，并 decode-and-discard 到精确目标（实测 seek 精度约 -36 ms，需在测试里断言 ≤ 50 ms）。
- `skip_id3.rs`：`SkipId3Source` 包装 `MediaSource`，解析 10 字节头 + syncsafe 长度跳过标签；当首次 `probe` 返回 `Corrupt`/`UnexpectedEof` 且文件以 `ID3` 开头时重试一次（T17）。
- `tags.rs`：`Id3Reader` 实现 `MetadataReader`；`NoTag` 与 `Corrupt` 区分；UTF-16 BOM、v2.3/v2.4、多值 TPE1 取第一个。
- `pcm.rs`：把 `GenericAudioBufferRef` 转 f32（i16/i24/u8 分支）。

## 验收

- `raw/test2.mp3`（4.1 MB）：probe 出 44 100 Hz / 2ch / 262.743 s；解码前 5 s 的 PCM 前缀 sha256 与 golden 一致；`seek(30s)` 后位置误差 ≤ 50 ms。
- 13 个夹具（T09a 生成；未生成前用 raw 临时顶替）：坏 ID3 仍能播（跳标签重试）；无 ID3 返回 `NoTag`；**截断文件（11-truncated）以 `ChunkStatus::Eof` 正常结束，不得返回错误**；`13-garbage` probe 必须失败；未知扩展名返回 `UnsupportedFormat`。
- 需要长音频的用例（seek、进度、时长）只用 `raw/test2.mp3`；夹具只有 0.5 s。
- 标签：中文 UTF-16、中文 UTF-8、无标签、损坏标签四类。
- `cargo test -p music-codec` 绿。

## 禁止

- 不把 `symphonia` 暴露到 `music-core`；不在 codec 里做重采样或增益。
