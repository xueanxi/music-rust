# T15 — 最近播放（历史播放列表）

状态：**完成** ｜ 依赖：T07/T08 ｜ 分支：`t15-history-playlist`

## 目标

侧栏增加第四个视图「最近播放」：自动记录最近听过的歌曲，最多 200 首，重播上移，
作为“我最近听过什么”的入口，替用户省掉“这首歌叫什么来着”的记忆负担。

## 产品行为（P22）

- 侧栏顺序：全部歌曲 / 收藏 / **最近播放** / 播放队列（播放队列下移一格）。
- 记录时机：`PlaybackEvent::TrackChanged`，即播放线程确认打开成功之后；打开失败不记。
- 去重：每首只留一条，重复播放移到最前（列表 = 最近听过的 200 首不同歌曲）。
- 上限：200 首；满了静默丢最旧，不提示。
- 顺序：固定“最近在前”；**不参与列头排序**，列头不可点、不显示 ▲/▼。
- 列与行内操作：与其它视图完全一致（♡ / # / 标题 / 艺术家 / 时长 / 🗑）。
- 双击：按 P5 把当前视图（过滤后）整体成队列，从该行往下播。
- 清空：**不提供清空入口**；只能等 200 条自然淘汰，或删除歌曲/移除文件夹。
- 跨重启保留；删除歌曲、移除文件夹、清理失效项后对应历史条目静默消失（不显示灰行）；
  仍标记 `Missing` 的曲目保留在历史里并照常灰显。
- 空态：「还没有播放记录。双击任意歌曲开始播放。」

## 实现要点

- `music-core/src/history/`：`History`（`record` / `from_ids` / `retain` / `ids`），
  `HISTORY_CAP = 200`；纯逻辑，无 IO、无时钟。
- `StateFile.history: Vec<TrackId>`，字段带 `#[serde(default)]`（version 仍为 1，旧文件可读）。
- `JsonRepo::sanitize_state` 用库内 id 过滤历史（P20 同款），并去重、截断到上限。
- `ViewKind::History`；`AppBackend::history()`；`LiveBackend` 在 `TrackChanged` 时
  `record` 并 `SaveRequest::State`（沿用 2 s 防抖），删歌/移除文件夹/清理失效项后 `prune_history`。
- 表格新增 `sortable` 开关：`History` 与 `Queue` 都用不可点的纯列头——顺带修掉“队列视图点列头
  会偷偷改掉别的视图排序”的老问题。
- 无新依赖、无新线程；内存增量 ≤ 200 个 `TrackId`。

## 验收

- [x] `history::tests`：首条在前、重播上移、去重、200 上限淘汰最旧、`from_ids` 去重/截断、`retain` 保序
- [x] `repo::tests`：历史按曲库过滤 + 去重、加载时截断到 200、缺 `history` 键的旧 `state.json` 仍能读
- [x] `backend::tests`：`TrackChanged` 入列并写进 `state_file()`；删歌/移除文件夹/清理失效项后历史瘦身
- [x] kittest：侧栏四项顺序、最近在前、列头无排序箭头且点击不改排序、双击按历史顺序成队列
- [x] `contract` golden 与 `architecture.md` §9.1 同步；`docs/ui.md`/`docs/decisions.md`/`README.md` 同步
- [x] `cargo fmt --check`、`cargo clippy --workspace --all-targets -D warnings`、`cargo test --workspace` 全绿
