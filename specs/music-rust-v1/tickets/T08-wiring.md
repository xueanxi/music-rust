# T08 — 接线：线程、持久化、拖放、E2E 快照

blocked_by: T03, T04, T05, T06a, T06b, T07
blocks: T09

## 目标

把 T03–T07 的零件接成真正会跑的播放器：五条线程、扫描会话、防抖落盘、环境变量钩子、E2E 快照。

## 范围（`crates/music-app/src/`）

- `config.rs`：`AppConfig::from_env() -> AppConfig`
  - 数据目录回退（T19）、`MUSIC_AUDIO`、`MUSIC_WINDOW_POS`、`MUSIC_E2E_DUMP`、`MUSIC_LOG`、`MUSIC_NO_SINGLE_INSTANCE`（仅 tempdir 生效）。
  - 纯函数，表驱动测试覆盖每个分支。
- `wiring.rs`：装配
  - `Library` + `JsonRepo<Win32Writer>` + `ThreadedScanner`（`FsWalker` + `Id3Reader`）。
  - `PlayerCore` + `RealTransport`（`Mp3Factory` + `WasapiSink|NullSink`）。
  - 通道：`Command`（unbounded）、`PlaybackEvent`（bounded 256）、`ScanMsg`（bounded 512）、`SaveRequest`（bounded 64）。
- `playback_thread.rs`：循环
  ```
  loop {
    drain commands (coalesce Seek)
    if playing { pump(&mut transport) }
    publish position atomically
    forward events
    sleep 5ms
  }
  ```
  关停协议照 `architecture.md` §7；`Shutdown` 时 flush → stop → 退出。
- `persist_thread.rs`：`SaveRequest` 防抖（library 500 ms / state 2 s），退出时同步 flush；写失败把错误送回 UI。
- `scan_bridge.rs`：把 `ScanMsg` 转成 `Library` 变更；`ScanId` 代际丢弃；`Finished{ok:false}` 不置 missing。
- `drop.rs`：`DropPort` 生产实现（`egui` raw input）。
- `e2e.rs`：`MUSIC_E2E_DUMP` 每 100 ms 原子写 `E2eSnapshot`（含 pid、state、position、rows 前 200、scan、window_rect、message）。
- `main.rs`：启动顺序照 `architecture.md` §10.1，`#![windows_subsystem = "windows"]`。

## 验收

- `config.rs` 表驱动：env 组合 12 种（含相对路径、只读目录回退、非法 POS 值）。
- `scan_bridge`：旧代际消息被丢弃、`ok=false` 不改 problem、移除文件夹后其消息不再生效。
- 关停：`shutdown_while_buffer_full_terminates_within_1s`（用 `FakeTransport` 把队列塞满）。
- 手动：`cargo run -p music-app` 能播放 `raw/test2.mp3`；退出后 `data/` 出现两个 JSON 与日志。
- `cargo clippy -p music-app -- -D warnings` 绿。

## 禁止

- 不在 UI 线程做文件 IO（除关停时的最后一次同步保存）。
- 不新增规格外的环境变量。

## 实现记录（T08b）

- `config.rs`、`playback_thread.rs`、`persist_thread.rs`、`scan_bridge.rs` 由 T08a 交付；本轮补齐宿主。
- 实际文件与票面略有合并：`backend.rs`（`LiveBackend` + `HostRequest`）、`host.rs`（eframe 宿主、拖放、关停、E2E 快照）、`wiring.rs`（装配）。`e2e.rs` / `drop.rs` 没有单独成文件，逻辑分别在 `host::write_e2e` / `host::dropped_folders`，理由是无法在 `App::ui` 里拿到 HWND 与 `DroppedFileHandle`。
- 启动顺序：配置 → 文件日志 → 数据目录 → 载入 library/state（P20 过滤队列）→ persist 线程 → `PlayerCore`+`RealTransport` → playback 线程 → scanner → `LiveBackend`（启动全部文件夹扫描）→ `App` → eframe。
- 窗口：`restore_rect` 物理像素 → `with_position/with_inner_size`（按 DPI 折算点）→ 窗口出现后 `SetWindowPos` 复写精确物理矩形 → `GetWindowRect` 自检。E2E 先隐藏创建，`WS_EX_NOACTIVATE` + `SW_SHOWNOACTIVATE` 后再显示，实测前台窗口不变。
- 关停：`WM_CLOSE` → `ViewportCommand::Close` 前同步 `HostRequest::Shutdown`（取消扫描、写两份 JSON、flush）→ playback join ≤1 s → `clear_instance`。
- 代码补丁（实现中发现）：`Id3Reader` 增加首帧时长估算（`music-codec/src/duration.rs`），否则整库显示 `--:--`；`MetadataReader` 增加默认 `duration()` 供无标签文件使用；音量滑条首帧像素量化会把 70 改成 72，改为仅拖动/键盘才发 `SetVolume`。
- 证据：`cargo test --workspace --all-targets` 全绿（含 4 个进程 E2E）；内存 900×600 / 5000 行 release 实测 median 46.77 MB / peak 46.92 MB；覆盖率全局 92.20%（排除 10 个桌面胶水文件），白名单 7/7 100%。
