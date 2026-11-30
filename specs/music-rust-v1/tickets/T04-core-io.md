# T04 — core：repo / scan

blocked_by: T02
blocks: T08

## 目标

把“落盘”与“扫描编排”写成可注入、可 100% 覆盖的代码；真实 FFI 只在 T06b 出现。

## 范围

### `repo.rs`

```rust
pub struct JsonRepo<W: AtomicWriter> { dir: PathBuf, w: W }
impl LibraryRepo for JsonRepo<W> { ... }
impl StateRepo for JsonRepo<W> { ... }
```

- 序列化/反序列化、版本检查（`>1` → `VersionUnsupported`）、`.bak` 回退、坏文件归档（`library.corrupt-<ts>.json`，保留 3 个）。
- 写失败 ≥3 次 → `RepoError::Write`；`AtomicWriter` 由平台实现，测试用 `FailingWriter` 覆盖 ACCESS_DENIED/SHARING_VIOLATION/只读。
- 加载时过滤 `state.queue` 中不在库里的 id（P20）、重建 `favorites` 集合。

### `scan/walker.rs`

`FsWalker` 用 `walkdir` 实现 `DirWalker`：`follow_links(false)`（不跟 symlink/junction）、不可读项产出 `Err(WalkError)` 且继续、只收 `.mp3`（大小写不敏感）、长路径加 `\?\` 前缀、根目录中途消失不 panic。

### `scan/mod.rs`

```rust
pub struct ThreadedScanner { walker: Arc<dyn DirWalker>, reader: Arc<dyn MetadataReader>, workers: usize }
impl Scanner for ThreadedScanner { ... }
```

- 4 个 worker，`ScanId` 代际，`Cancel` 通过 `Arc<AtomicBool>`；每 200 条 `Batch` 一次。
- 目录错误 → `WalkError` 计数并 `FolderFailed`；不中断遍历。
- `Finished{ok}` 由“是否发生致命错误”决定；`ok=false` 时 UI 不做差集。
- 元数据缺失 → 回退文件名（T11）；`MetaError::NoTag` 不算失败，`Corrupt` 记 `MetaUnreadable`。

## 验收

- 表驱动：正常树、空目录、嵌套、无权限、超长路径、遍历中删除、符号链接环、坏 ID3、无 ID3、截断文件。
- repo：正常保存、无旧文件、目标只读、tmp 残留、双坏回退、版本过高、队列引用不存在的 id。
- `repo.rs`/`scan.rs` 100%；`cargo test -p music-core` 绿。

## 禁止

- `std::fs::remove_*` 出现在 `music-core`（P12.1）；扫描只读。
