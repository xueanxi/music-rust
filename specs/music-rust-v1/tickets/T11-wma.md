# T11 — WMA 格式（v1.1 增量）

状态：**完成** ｜ 依赖：T09 ｜ 分支：`main`（本地直接提交）

## 目标

在不打包第三方解码器的前提下支持 WMA：Windows 自带 Media Foundation 负责解码，
ASF 头负责扫描期的时长/标签；播放、队列、收藏、UI 仍走既有接口。

## 范围

- `music-codec/src/asf.rs`
  - ASF header 解析：`File Properties` 的 `play duration − preroll`；
  - `Content Description`（title/author）与 `Extended Content` 的 `WM/AlbumTitle`；
  - `AudioTags` 增加 `wma` 分派；扫描线程不初始化 COM。
- `music-platform/src/wma.rs`
  - `WmaFactory` / `WmaSource`：`IMFSourceReader` + `MFStartup`（进程一次），
    输出 16-bit PCM 转 f32；`seek` 后按首包时间戳丢弃到目标；
  - 复用 WASAPI 的线程级 COM 守卫（MTA），SourceReader 只在播放线程创建/使用。
- `music-app`
  - 工厂列表加入 `WmaFactory`；扩展名自动注入 walker/scanner。

## 验收

- [x] 3 s WMA9（44.1 kHz/2ch/128k）解码出完整 PCM，时长 2.9–3.2 s
- [x] seek 1.5 s 后剩余音频 1.2–1.7 s；seek 0 从头开始
- [x] 非 `.wma` 扩展名 → `UnsupportedFormat`；缺失文件不 panic
- [x] ASF 合成头测试：时长（含 preroll）、title/artist/album、无标签 `NoTag`、截断/错误 GUID → `Corrupt`
- [x] 扫描注册 `wma` 后收录，未注册时忽略（由扩展名注入保证）
- [x] E2E：WMA 扫描 1 行、`0:03`、autoplay 播放、退出后时长落盘
- [x] `verify.ps1 -Full` / `-E2E` / `-Mem` 全绿
