# T14 — 播放中切歌自动跟随当前行

状态：**完成** ｜ 依赖：T12 ｜ 分支：`main`

## 目标

播放中切歌时，列表自动把当前播放行滚到视口中央并高亮该行，效果与「◎ 定位」相同，但不抢用户的视图和搜索。

## 行为

- 收到 `PlaybackEvent::TrackChanged` 时置一次性标记；同一帧算完 `rows` 后按 TrackId 找行，
  用 `TableBuilder::scroll_to_row(row, Align::Center)` 滚一次，并把选中行切到当前播放行。
- 不切换视图、不清空搜索。
- 当前行不在当前视图（如收藏视图里当前曲未收藏）或被搜索过滤掉时不动作、不提示，也不改选中。
- 单曲循环回到开头不产生 `TrackChanged`，不滚动。
- 手动「◎ 定位」保持原行为（切队列、清搜索、选中并滚动）。
- 一次性的：滚动后用户可自由滚动，不会被每帧拉回。

## 验收

- [x] kittest：100 行队列、当前第 48 行，`TrackChanged` 后第 48 行进入虚拟化视口并被选中
- [x] kittest：全部歌曲视图下同样跟随
- [x] kittest：跟随时滚动并高亮当前行，不切视图、不清搜索；过滤掉时不改选中、不提示
- [x] `docs/decisions.md` P21、`docs/ui.md` §5.3、`docs/testing.md` 同步
- [x] `cargo fmt --check`、`cargo clippy`、`cargo test --workspace` 全绿
