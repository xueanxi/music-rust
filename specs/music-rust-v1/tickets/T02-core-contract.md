# T02 — core 契约层（冻结公共面）

blocked_by: T01
blocks: T03..T08

## 目标

一次性写完全部跨 crate 的类型与 trait，之后并行开发的 5 个 agent 都对着它编译。**本票合并后，任何字段/变体的改动都必须回到规格。**

## 范围（`crates/music-core/src/`）

- `model.rs`：`TrackId`、`FolderId`、`Track`、`TrackProblem`、`Folder`、`RepeatMode`、`PlaybackState`、`PlayerState`、`TrackMeta`、`SourceSpec`、`AudioChunk`、`AudioEvent`、`WindowState`，serde 约定照 `architecture.md` §4/§9.1。
- `timeline.rs`：`normalize_id(&Path) -> TrackId`、`sort_key(&str) -> String`、`compare_tracks(a, b, key, dir) -> Ordering`，规则照 `decisions.md` §4.1/§4.2。
- `volume.rs`：`volume_to_gain(u8) -> f32`（`(v/100)^2.5`），`effective_gain(volume, muted)`。
- `error.rs`：`DecodeError`、`AudioError`、`MetaError`、`WalkError`、`RepoError`、`ScanError`，变体照评审 S4 的建议集，并加 `impl Display` 的用户文案映射（`ui.md` §7）。
- `ports.rs`：`AudioSource`、`SourceFactory`、`Transport`、`AudioSink`、`DirWalker`、`MetadataReader`、`Clock`、`Scanner`、`ScanHandle`、`LibraryRepo`、`StateRepo`、`AtomicWriter`。
- `message.rs`：`Command`、`PlaybackEvent`、`ScanMsg`、`SaveRequest`、`ScanId`、`ViewKind`、`RowView`、`ScanProgress`、`E2eSnapshot`（`E2eSnapshot` 放 `music-core`，app 只填值）。
- `lib.rs` 重新导出上述类型。

## 验收（表驱动，100%）

- `timeline.rs` 的 12 条 TrackId 用例：大小写、长路径（>240）、NFC/NFD、junction、嵌套、UNC、末尾斜杠、`.`/`..`、硬链接、相对路径、非 UTF-8 文件名、重复添加。
- `volume.rs`：0/1/50/100 与 muted 的精确值（`assert_eq` 到 1e-6）。
- 排序：missing 最后、None duration 最后、同键按 id、全角/半角、大小写。
- serde golden：`Track`/`Folder`/`LibraryFile`/`StateFile` 的 JSON 与 `architecture.md` §9.1 逐字节一致（用 `include_str!` 的 golden 文件）。
- `cargo test -p music-core` 绿；`cargo tree -p music-core` 无 OS/UI 依赖。

## 禁止

- 不实现业务逻辑（library/queue/player/repo/scan 留给 T03/T04）。
- `ports.rs` 不写任何可执行语句（trait 只有签名），它不在 100% 名单里。
