# T07 — app shell：三视图、表格、播放条、对话框

blocked_by: T02, T06b
blocks: T08

## 目标

做出“能看、能点、能测”的界面骨架，数据可以先用内存假数据；线程与真实 IO 留给 T08。

## 范围（`crates/music-app/src/`）

- `app.rs`：`App`（纯 UI，签名 `fn ui(&mut self, ui: &mut egui::Ui)`，不出现 eframe/Frame/HWND）持有 `UiState` 与 `Box<dyn AppBackend>`，每帧产出 `Vec<Command>`（`take_commands()`）；`EframeApp` 只做转发。接缝定义见 `architecture.md` §2.3。
- T07 自带 `FakeBackend`（内存数据）以支持 kittest；T08 再实现真实 backend。
- `ui/theme.rs`：颜色/字号/间距常量，全部来自 `ui.md` §2/§3。
- `ui/sidebar.rs`、`ui/topbar.rs`（搜索 + 文件夹 popover + 添加按钮）、`ui/table.rs`（虚拟化表格、列头排序、行内 ♡、缺失/失败行样式）、`ui/transport.rs`（进度、播放控制、循环三态、随机、音量）、`ui/dialogs.rs`（确认框）、`ui/toast.rs`。
- 空态、扫描中计数、提示条文案照 `ui.md` §4/§7。
- 键盘：空格仅在 `!ctx.wants_keyboard_input()` 时切歌；列表内 ↑/↓/Enter。

## 实现约束

- 表格优先 `egui_extras::TableBuilder`（虚拟化）；若 0.37 的 API 不可用，退回 `ScrollArea::show_rows`，并在 `ui/table.rs` 顶部注释里写明原因。
- 行高 40、列宽 `# 40 / 标题 flex / 艺术家 200 / 时长 64`。
- 组件不得直接调用 `std::fs` / 网络 / 线程；只能改 `App` 状态并 push `Command`。

## 验收

- `egui_kittest` 基础用例：渲染 12 行、点击选中、双击产出 `SetQueue+Play`、空格在搜索框有焦点时不产生命令、切视图、打开两个对话框。
- 离屏截图 3 张（三视图），确认中文正常、无方框、行高不抖。
- `cargo clippy -p music-app -- -D warnings` 绿。

## 禁止

- 不实现扫描/播放/持久化；不新增规格外的控件。
