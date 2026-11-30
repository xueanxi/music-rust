# T03 — core：library / queue / player

blocked_by: T02
blocks: T08

## 目标

把全部“决策逻辑”写成不碰线程、不碰真实 IO 的纯代码，这是 100% 覆盖率的主战场。

## 范围

### `library.rs`

```rust
impl Library {
    pub fn add_folder(&mut self, path: PathBuf) -> AddFolder;         // 已存在/嵌套 → 合并
    pub fn remove_folder(&mut self, id: &FolderId) -> Vec<TrackId>;   // 只删记录，见 P12.1
    pub fn apply_batch(&mut self, folder: &FolderId, tracks: Vec<Track>);
    pub fn finish_scan(&mut self, folder: &FolderId, ok: bool);       // ok 才做差集
    pub fn toggle_favorite(&mut self, id: &TrackId);
    pub fn clean_missing(&mut self) -> Vec<TrackId>;
    pub fn set_problem(&mut self, id: &TrackId, p: TrackProblem);
}
```

### `queue.rs`

`Queue::{set_items, push, remove, move_item, next, prev, on_eof, set_repeat, set_shuffle, current_id, len}`，随机袋用 `TrackId`，不变量照 `architecture.md` §4.3。

### `player.rs`

```rust
pub struct PlayerCore { /* state, queue, current, volume, muted, failed_streak */ }

impl PlayerCore {
    pub fn new(volume: u8, muted: bool) -> Self;
    pub fn apply(&mut self, cmd: Command, t: &mut dyn Transport) -> Vec<PlaybackEvent>;
    pub fn pump(&mut self, now: Instant, t: &mut dyn Transport) -> Vec<PlaybackEvent>;
    pub fn state(&self) -> PlaybackState;
    pub fn position(&self) -> Duration;
}
```

`pump` 负责：填充传输（`next_chunk` → `submit`，满则保留）、每 200 ms 发 `Position`、读取 `poll_event()`、Eof/失败处理。语义矩阵照 `architecture.md` §6。

### `null_sink.rs`

`NullSink` 实现 `AudioSink`（生产 `MUSIC_AUDIO=null` 与测试共用）：内部队列上限 10 块、`submit` 满则退回、`position()` 由 `Clock` 推进、`set_gain` 只记录、`poll_event` 返回 None；`pause` 冻结、`resume` 继续。

### `test_support.rs`（feature `test-support`）

`FakeClock`（可手动推进、Clone 共享）、`FakeTransport`（可脚本化每个 chunk/事件/失败）、`FakeAudioSource`（正弦波）、`MemoryRepo`、`FakeWalker`、`FakeMetadataReader`。这是 T05/T06a/T08 测试的公共底座。

## 验收

- 单测覆盖：prev/next/Eof × repeat(Off/All/One) × shuffle 的全矩阵（表驱动）。
- 失败：连续 3 首失败停止；`DeviceInvalidated` → Paused 且位置保留。
- 关停：`Command::Shutdown` 后 `pump` 立即返回且不再 submit。
- proptest：随机 10 000 步（增删/重排/替换/切 repeat/切 shuffle/移除当前项）后四条不变量成立。
- `cargo llvm-cov -p music-core` 中 `library.rs`/`queue.rs`/`player.rs` 100% 行与分支。

## 禁止

- 不起线程、不读文件、不 `sleep`；时间一律 `Clock`/`Instant` 参数注入。
