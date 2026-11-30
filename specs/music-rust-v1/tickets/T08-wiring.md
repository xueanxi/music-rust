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
