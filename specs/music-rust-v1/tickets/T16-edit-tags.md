# T16 — 右键编辑歌曲信息（标题 / 艺术家）

状态：**完成** ｜ 依赖：T13（删歌的“先关解码器再写盘”握手）｜ 分支：`t16-edit-tags`

> 历史说明：本 ticket 记录首次实现时的“右键直接编辑”行为。当前入口已由
> `docs/decisions.md` P23/P26 取代为右键菜单「改名 / 识别歌曲」；编辑弹窗与标签写回契约不变。

## 目标

右键歌曲行直接打开「编辑歌曲信息」弹窗，修改标题与艺术家；保存后把新值写回**原文件**，
并同步更新曲库行、`library.json` 与提示条。放弃/Esc 不碰磁盘。

## 产品行为（P23）

- 右键歌曲行 → **直接**打开弹窗，不出现上下文菜单（P8 仍禁止右键菜单）。
- 弹窗：标题“编辑歌曲信息”，小字文件名；字段 `标题` / `艺术家` 默认填当前值。
- 按钮 `放弃` / `保存`（主按钮强调色）；`Esc` = 放弃，`Enter` = 保存。
- 标题 trim 后为空 → 行内“标题不能为空”，弹窗不关、不写盘；艺术家可为空（清除该字段）。
- 缺失行右键只提示 `该文件已缺失：<文件名>`，不打开弹窗。
- 修改正在播放/暂停的曲目：播放线程先 flush + 关闭解码器，状态回 `Idle`；保存后不自动续播。
- 成功：更新该行 title/artist、清除 `MetaUnreadable`、持久化 `library.json`，提示
  `已保存：<文件名>`；失败：原行与文件都不变，提示 `保存失败：<文件名>（<错误>）`。
- 支持 MP3 / WAV / WMA；其他扩展名返回 `Unsupported`。

## 实现要点

- `music-core`：新增 `TrackTags { title, artist }`、`TagWriteError`、`TagWriter` 端口；
  `Command::UpdateTrackTags` 与 `PlaybackEvent::TrackTagsReady`（冻结枚举同步改
  `architecture.md` §5）。
- `PlayerCore::apply`：当前曲目先 `flush` + `close`，清 pending/position/duration，
  `enter_idle`，再 ack；非当前曲目直接 ack。队列与当前 id 不变，保存后按 Play 可重开。
- `music-codec/src/tag_write.rs`：
  - MP3：`id3` 读旧标签保留其他帧，写 v2.4，`v1v2` 移除 ID3v1；写前校验 ID3 声明长度
    必须小于文件长度（夹具 `12-bad-id3` 的长度覆盖整文件，`id3` 会把整文件当标签区，
    必须拒绝，否则会吞掉音频）。
  - WAV：单遍复制所有块，跳过并重建 `LIST/INFO`；保留其他 INFO 子块与 `data` 原字节，
    `INAM`/`IART` 用 UTF-8 + NUL，回填 RIFF 大小。
  - WMA：解析 ASF 头，替换/新增 Content Description（保留版权/描述/评分原始 UTF-16），
    更新头大小、对象数、File Properties 的 file size；包数据逐字节复制。5 个长度字段
    是 `u16`，超长文本返回 `TextTooLong`（UI 每字段限 512 字符）。
  - WAV/WMA 写同目录临时文件后 `rename`，失败删除临时文件；原文件字节不变。
- `LiveBackend`：持有 `Arc<dyn TagWriter>`；收到 `TrackTagsReady` 后写文件，成功更新
  内存行并 `SaveRequest::Library`，失败只提示。`wiring.rs` 注入 `AudioTagWriter`。
- UI：`TableAction::Edit`（`response.secondary_clicked()`）、`UiState.editor:
  Option<TrackEdit>`、`dialogs::show_editor`；文本字段用 `WidgetInfo::text_edit` 附带
  可访问名称（`标题`/`艺术家`），保留当前值。
- 无新依赖、无线程；Windows 上 `id3` 原地平移只在解码器关闭后发生。

## 验收

- [x] `player::tests`：当前曲目写标签关闭解码器并回 Idle、队列/当前项保留；非当前曲目不关闭
- [x] `music-codec/tests/tag_write.rs`：MP3/WAV/WMA 往返、保留其他字段与音频、空艺术家、
      坏 ID3/WAV/WMA 字节不变、Unsupported 扩展名
- [x] `music-app/tests/tag_write_media.rs`：重写后的 WMA 仍被 Media Foundation 解码
- [x] `backend::tests`：ack 写文件并更新行/持久化/提示；失败保留原行并提示
- [x] `ui_editor.rs`：右键预填、放弃/Esc 不发命令、保存发一条 trim 后命令、空标题拦截、
      缺失行只提示
- [x] `docs/decisions.md`（P8 澄清 + P23）、`docs/ui.md`（§4.2/§5/§6/§7/§8）、
      `docs/architecture.md`（§3.4/§5/§11）、`docs/testing.md`、`README.md` 同步
- [x] `cargo fmt --check`、`cargo clippy --workspace --all-targets -D warnings`、
      `cargo test --workspace` 全绿；覆盖率门槛通过（全局 93.10%，白名单 7 文件 100%）
