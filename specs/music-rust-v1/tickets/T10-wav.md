# T10 — WAV 格式（v1.1 增量）

状态：**完成** ｜ 依赖：T09 ｜ 分支：`main`（本地直接提交）

## 目标

在“解码器可插拔”的既有接口上增加 WAV，且证明新增格式不需要改动 UI、队列、
收藏与持久化；扫描与播放共用同一份扩展名清单。

## 范围

- `music-codec`
  - 抽出 `symphonia_source::SymphoniaSource`（probe/解码/f32/seek），MP3 与 WAV 共用；
  - `wav::WavFactory`：`wav` 扩展名门禁，probe hint `wav`；
  - `wav::WavReader`：RIFF 解析出 `duration`（`data` 大小 ÷ `byte_rate`）与
    `LIST/INFO` 的 INAM/IART/IPRD；无标签 → `NoTag`，结构损坏 → `Corrupt`；
  - `tags::AudioTags`：按扩展名分派 Id3/Wav 读取器。
- `music-core`
  - `FsWalker::with_extensions`、`ThreadedScanner::with_extensions`；
    `music-core` 不出现 `wav` 字面量，默认仍是 MP3（测试兼容）。
- `music-app`
  - 工厂列表 `[Mp3Factory, WavFactory]`，扩展名由 `SourceFactory::extensions` 汇总，
    同时注入 walker、scanner 和 `RealTransport`。

## 验收

- [x] PCM16 8k/mono、44.1k/stereo、24-bit、float32 解码为交错 f32，长度与头部一致
- [x] 精确 seek 到 250 ms 后可继续解码
- [x] 时长 = `data` / `byte_rate`（1.5 s 夹具误差 ≤ 2 ms）；截断文件按现有字节计算
- [x] INFO 标签映射 title/artist/album；无标签 `NoTag` + 时长仍可用
- [x] 非 WAV 扩展名 → `UnsupportedFormat`；伪造 WAV → `Corrupt`
- [x] 扫描器注册 `wav` 后收录 `.wav`/`.WAV`，未注册时忽略
- [x] E2E：临时 WAV → 扫描 1 行、`0:02`、autoplay 播放、退出后时长落盘
- [x] `verify.ps1 -Full` / `-E2E` / `-Mem` 全绿
