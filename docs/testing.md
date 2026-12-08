# 测试与验收（music-rust v1 · v2）

铁律：**所有测试不出声、不在任何显示器上出现窗口、不抢焦点**（`AGENTS.md`）。GUI 窗口一律 `MUSIC_WINDOW_POS=-3000,0` 并回读矩形自检。

## 1. 分层

| 层 | 位置 | 跑什么 | 是否需要桌面 |
|---|---|---|---|
| 单元 | `src/**/tests.rs`（`#[cfg(test)]`） | 纯逻辑、表驱动 | 否 |
| 属性 | `crates/music-core/tests/props.rs` | 队列不变量，10 000 步 | 否 |
| 契约 | `crates/{music-codec,music-platform}/tests/` | PCM 哈希、sink 契约、原子写 | 否 |
| UI | `crates/music-app/tests/ui_*.rs` | `egui_kittest` 驱动真实 `App` | 否（无窗口） |
| E2E | `crates/music-app/tests/e2e.rs` | 启动真实 exe，读 `E2eSnapshot` | 是（离屏） |
| 门禁 | `tools/*.ps1` | 覆盖率、内存、性能、fmt/clippy | 否 |

约定：单元测试必须放在模块目录下的 `tests.rs`（`src/foo/mod.rs` + `src/foo/tests.rs`），便于覆盖率按文件名排除测试代码；测试辅助放 `test_support.rs`。

**构建盘空间**：egui 依赖树 + kittest 的 debug 产物实测约 2.6 GB；`tools/verify.ps1` 第一步检查构建盘空闲 ≥ 5 GB，不足直接失败（实测磁盘写满会让 rustc 报 `IO failure on output stream` 并留下半个 target）。

## 2. 覆盖率门禁

```
cargo llvm-cov --workspace --all-targets --lcov --output-path target/coverage.lcov
cargo llvm-cov report --json --summary-only > target/coverage.json
```

- 全局：`--fail-under-lines 90` 作为粗闸（实测该参数只做聚合判断，不支持分支覆盖——stable 上分支数据永远是 0）。
- **逐文件 100% 由 `tools/coverage.ps1` 的正向白名单实现**：脚本直接解析 lcov 的 `SF:`/`DA:`，路径做 `\`→`/` 归一与大小写不敏感匹配，白名单文件若在 lcov 中找不到记录直接失败（防重命名后静默漏检）。
- **不要依赖 `--ignore-filename-regex` 做门禁**：它匹配的是反斜杠原始路径，`core/src` 这类写法会静默不匹配（fail-open，危险方向）。正则只用于给人看的汇总表。
- 白名单：`timeline.rs`、`volume.rs`、`library/mod.rs`、`queue/mod.rs`、`player/mod.rs`、`scan/mod.rs`、`repo/mod.rs`。每个文件配表驱动用例清单（用例名 ↔ 分支）。
- `model.rs` **不在**白名单：它只有结构体与 derive，llvm-cov 不产生可执行行记录（首次门禁实测 `MISSING`）；其契约由 `tests/contract.rs` 的精确字符串 golden 保证。
- 不白名单：`ports.rs`（只有签名）、`model.rs`/`error.rs`（只有 derive）、`ui/*.rs`（渲染代码行数虚高，靠 kittest 交互覆盖）。
- `tools/coverage-exclude.txt` 只允许：`music-app/src/{main,wiring,playback_thread,persist_thread}.rs`、`music-platform/src/{window,single_instance,dialog,font,http,shell}.rs`、`music-platform/src/audio/wasapi.rs`、`music-platform/src/wma.rs`、`music-core/src/test_support.rs`；前一组由桌面会话的 E2E 与手动 MC-5/MC-12/MC-13 覆盖，`test_support.rs` 只在 `test-support` feature 下编译、本身就是测试代码。它们都不计入全局数字，但仍会被 `cargo llvm-cov` 统计在 lcov 里；脚本按后缀匹配扣除并打印 `excluded from global`。
- 基线：`tools/coverage-baseline.json` 入仓；全局下降 > 0.5% 失败。
- 所有覆盖率命令必须 `--workspace`，不允许只跑单个 crate。

## 3. 夹具

### 3.1 目录

```
tests/fixtures/
  README.md            来源与授权（全部合成，无第三方版权）
  source.mp3           唯一素材：raw/test2.mp3（4.1 MB，本地使用）
  lib/                 13 个生成文件（每个 ~20 KB）
  fixtures.lock        sha256 清单
```

### 3.2 生成器

`tools/fixture-gen`（独立 crate，不参与 workspace 构建）：

1. 读 `source.mp3`，解析 ID3v2 头得到音频起点；
2. 顺序扫描 MPEG-1 Layer III 帧头，截取前 20 个完整帧（约 10–20 KB）；
3. 用 `id3` crate 写入 v2.4 标签（UTF-8）；
4. 按表生成 13 个文件；截断文件 = 正常文件的 60% 字节；坏 ID3 = 把标签长度字段改大（音频完好）。

### 3.3 预期表（E1 的唯一依据）

夹具全部由 `raw/test2.mp3` 截取 20 个 MPEG 帧生成，**时长约 0.52 s（界面显示 `0:00`）**；需要长音频的用例（seek、进度）直接用 `raw/test2.mp3`，不要用夹具。

| 文件 | title | artist | problem | 可播放 | 用途 |
|---|---|---|---|---|---|
| 01-qingtian.mp3 | 晴天 | 周杰伦 | — | 是 | 常规行 |
| 02-yekong.mp3 | 夜空中最亮的星 | 逃跑计划 | — | 是 | 常规行 |
| 03-daoxiang.mp3 | 稻香 | 周杰伦 | — | 是 | E2 播放目标 |
| 04-pingfan.mp3 | 平凡之路 | 朴树 | — | 是 | 常规行 |
| 05-qifengle.mp3 | 起风了 | 买辣椒也用券 | — | 是 | 常规行 |
| 06-guangnian.mp3 | 光年之外 | 邓紫棋 | — | 是 | 常规行 |
| 07-hello.mp3 | Hello, World | Various | — | 是 | 英文名 |
| 08-yequ.mp3 | 夜曲 | 周杰伦 | — | 是 | 常规行 |
| 09-long-title.mp3 | （40 个汉字标题） | 测试艺术家 | — | 是 | 省略号/行高 |
| 10-noid3.mp3 | 10-noid3 | 未知艺术家 | — | 是 | 无标签回退文件名 |
| 11-truncated.mp3 | 11-truncated | 未知艺术家 | — | 是（提前结束） | 截断映射为干净 EOS，**不可**据此判失败 |
| 12-bad-id3.mp3 | 12-bad-id3 | 未知艺术家 | MetaUnreadable | 是（T17 跳标签） | 坏标签仍可播 |
| 13-garbage.mp3 | 13-garbage | 未知艺术家 | DecodeFailed | 否 | 自动跳下一首 |

E1 断言 `row_count == 13`，逐行比对 title/artist/problem；时长由 codec 的首帧估算（Xing/Info 帧数或 CBR 字节数）给出，夹具约 0.52 s → 显示 `0:00`，测试只断言“非 `--:--`”（`12-bad-id3`、`13-garbage` 除外）。

所有用例先 `copy_dir` 到 `tempfile::tempdir()`，**绝不修改 `tests/fixtures`**（E5 删文件只删副本）。

## 4. 覆盖率之外的行为测试

- 关停：`shutdown_while_buffer_full_terminates_within_1s`。
- 设备丢失：`device_invalidated_pauses_and_keeps_position`。
- 差集：`scan_failure_does_not_mark_missing`、`removed_folder_messages_are_dropped`。
- 只读：`remove_folder_leaves_disk_untouched`（sha256 清单前后比对）。
- 标签写入（`music-codec/tests/tag_write.rs`）：MP3 往返保留专辑且音频仍可解码、无标签文件新建标签、空艺术家移除帧；WAV 往返保留 `IPRD` 与 `data` 块、无标签文件新建 `LIST/INFO`；WAV 同时含 `LIST/INFO` 占位 `????` 与内嵌 `id3 ` 块时，编辑后两者同步为新标题且 ID3 其他帧保留；WMA 往返新增/替换 Content Description、保留版权等字段，且包头之后的数据逐字节一致；超长标题（超过 ASF `u16` 长度上限）返回 `TextTooLong` 且文件字节不变。坏 ID3（长度覆盖整文件）、坏 WAV、坏 WMA 一律 `Corrupt`，并用字节比对断言原文件未被修改。
- 写入后仍可播放：`music-app/tests/tag_write_media.rs` 用 Media Foundation 打开重写后的 WMA，断言采样率与首块音频。
- WAV 双标签来源（`music-codec/tests/wav.rs`）：仅有 `LIST/INFO` 时照常读取；同时存在内嵌 ID3 时优先 ID3；ID3 字段全是 `?` 占位时保留 INFO 的真实值。
- 播放握手：`update_tags_closes_the_current_decoder_and_keeps_the_queue`、`update_tags_for_a_non_current_track_does_not_touch_the_decoder`；后端 `tag_ack_writes_the_file_then_updates_library_and_persists`、`failed_tag_write_keeps_the_row_and_reports_the_error`。

## 5. UI 测试（egui_kittest）

- `Harness::new_eframe` 驱动真实 `App`；依赖注入：`MemoryRepo`、`FakeTransport`、`NullSink`、`FixedClock`、系统字体（mmap，与生产一致）。
- **`egui` 依赖必须显式开 `default_fonts`**：`egui_kittest` 会把 egui 以 `default-features = false` 拉进来，缺这个 feature 时所有测试 panic “No glyph for 'p' … Installed fonts: []”。
- 用 `Harness::new_ui_state(|ui, app: &mut App| app.ui(ui), App::new())` 才能拿到 `harness.state()`；`Harness::new_ui` 返回 `Harness<()>`，断不到状态。
- 覆盖：四视图空态、13 行列表、搜索过滤/无结果、排序切换、选中/双击播放、收藏、文件夹 popover、两个确认对话框、缺失行、文本框中按空格不切歌、↑/↓ 调音量与 ←/→ 切歌（列表焦点下仍调音量、焦点在音量滑块时不重复步进、文本框内不抢键）、行高与列宽（读节点矩形）、音量拖动、定位当前歌曲（切队列并滚动到当前行）、切歌自动跟随并高亮当前行（不切视图/不改搜索，过滤掉时不改选中）、删除确认与四视图垃圾桶、最近播放（最近在前、列头不可点、双击成队列）。
- 右键编辑与识别（`ui_editor.rs` / `ui_identify.rs`）：右键先弹出 `改名` / `识别歌曲` / `定位音乐文件` 菜单；`改名` 打开且标题/艺术家/文件名预填、`放弃` 与 `Esc` 不产生命令、`保存` 只发一条 trim 后的 `UpdateTrackTags`、空艺术家允许、空标题保持弹窗并显示“标题不能为空”、缺失行只提示不打开。识别覆盖请求排队、忙碌互斥、成功转 `UpdateTrackTags`、失败提示、缺失文件不请求。文本字段用 `accesskit_node_builder().set_label(...)` 命名（保留 `TextEdit` 自己的值元数据），kittest 以 `TextInput` + `标题`/`艺术家` 定位。
- 右键定位（`ui_reveal.rs`）：右键菜单同时提供 `改名` / `识别歌曲` / `定位音乐文件`；`定位音乐文件` 为正常行排队一条 `RevealTrack{path}` 并选中该行、不发命令，缺失行只提示 `该文件已缺失：<文件名>` 且不发起请求；`reveal_failed` 只弹 `无法打开文件夹：<文件名>`。真正打开资源管理器会创建可见窗口，留给 MC-13 人工验证。
- AHA 协议（`music-app/src/song_id.rs`）：marker 恰好 8 空格、成功 JSON 的多艺术家拼接、无匹配、坏 JSON、429/422/5xx 错误映射、MIME 与 99 MiB 限额。`music-platform/src/http.rs` 是 Win32 glue，排除覆盖率；其 URL/multipart 构造由单元测试覆盖，真实上传用 `raw/test2.mp3` 手工验证（MC-12）。
- **不做图像快照**：egui 0.37 的 `kittest` 快照渲染器需要 `wgpu` feature（实测缺它会 panic "No default renderer available"），而 wgpu 会引入 260 MB 级内存与大量编译时间；跨机器字体版本差异也让像素基线不可靠。
- 视觉检查用真实进程的离屏 `PrintWindow` 截图（glow 后端实测可截、非黑屏），产物落 `target/screenshots/`，只作人工审阅，不进 CI 门禁。
- kittest 注意：只有可见行在树里；相同文案可能出现两次（sizing pass），点击用 `get_all_by_label().next()`，只判断存在性用 `query_all_by_label`（`get_all` 在零匹配时会 panic）；`Harness::run()` 在应用无条件 `request_repaint()` 时会 `ExceededMaxSteps`，测试构建需关闭该行为。

## 6. E2E（进程级）

`crates/music-app/tests/e2e.rs`（8 个用例，串行执行，实测总耗时 < 30 s）：

```
for each scenario:
  dir = tempdir(); copy fixtures/lib -> dir/lib（或直接写 library.json）
  env: MUSIC_DATA_DIR=dir/data, MUSIC_AUDIO=null, MUSIC_WINDOW_POS=-3000,0,
       MUSIC_E2E_DUMP=dir/snapshot.json, MUSIC_LOG=warn
  spawn env!("CARGO_BIN_EXE_music-rust")   // 不设 MUSIC_NO_SINGLE_INSTANCE：
                                          // instance.json 的 hwnd 就是关闭入口
  poll snapshot.json（≤20 s）直到条件满足
  校验 window_rect.right < 0（绝不出现屏幕）
  PostMessageW(hwnd, WM_CLOSE) → 等待退出 ≤20 s，exit code 0
```

**串行**：全局单实例互斥体是 per user 的，八条 E2E 在默认 `cargo test --workspace` 的并行 libtest 下会互相抢占。`e2e.rs` 用进程内 `E2E_LOCK` 串行化；`-E2E` 另外传 `--test-threads=1`。

**焦点安全**：仅“放在屏幕外”并不等于不抢焦点——创建可见窗口本身会激活它。E2E 模式下：
1. `ViewportBuilder::with_position(-3000,0)` 创建，窗口从第一帧起就在屏幕外；
2. 找到 HWND 后 `SetWindowLongPtrW(GWLP_EXSTYLE, … | WS_EX_NOACTIVATE)`，再 `SetWindowPos(SWP_NOACTIVATE|SWP_FRAMECHANGED)`，最后 `ShowWindow(SW_SHOWNOACTIVATE)`；
3. 只用 `PostMessage`/快照文件驱动，**禁用 `SendInput`/`SetCursorPos`/`SetForegroundWindow`/`AttachThreadInput`**（实测 `SendInput` 的绝对坐标以真实桌面为基准，负坐标被钳到 0，会点到用户正在用的窗口）；
4. 实测 `GetForegroundWindow()` 在启动前后不变（`make_no_activate` + `SHOWNOACTIVATE`）。

窗口不隐藏创建：`with_visible(false)` 的窗口不再收到重绘，快照与播放进度会停住（T09 实测），
所以必须“可见但在屏幕外”。

| # | 场景 | 现状 |
|---|---|---|
| E1 | 导入文件夹 | **自动**：13 行；title/duration 与 §3.3 一致（`12-bad-id3` 为 `meta_unreadable`）；`scan.scanning == false`；关停后 `library.json` 有 13 条且时长已落盘 |
| E2 | 播放 | **自动**：`MUSIC_E2E_AUTOPLAY=1` + 长曲（`raw/test2.mp3`，262 s）→ `state == Playing`、`position_ms > 100`、`current == Some(0)`；0.52 s 夹具会在两次快照之间播完，不能用于该断言 |
| E3 | 收藏 | kittest 覆盖点击切换；**重启后仍收藏**仍为手工（MC-2） |
| E4 | 重启恢复 | **窗口几何自动**：移动/缩放后**立即关闭（不等 2 s 防抖）**，`state.json` 也必须精确记录 `x/y/w/h`；同一数据目录二次启动后外框尺寸恢复为保存值（测试用 `MUSIC_WINDOW_POS` 保持离屏，位置/多屏/DPI 换算由 `restore_rect` 表驱动单测覆盖；副屏上大于工作区的保存尺寸也不会被截断，192 DPI 启动落位后会读回并按保存的物理尺寸二次校正）；queue/volume 恢复仍为手工（MC-3） |
| E5 | 缺失与清理 | **部分自动**：不存在的文件夹 → `scan.failed_folders == 1`、toast「文件夹无法访问」、进程仍可用；删单文件后的 `missing` 行/清理为手工（MC-4） |
| E6 | 单实例 | **自动**：第二个进程在 10 s 内以 0 退出，第一个仍存活 |
| E7 | WAV | **自动**：临时目录写 2 s PCM16 WAV → 扫描 1 行、`duration_text == "0:02"`、autoplay 播放且 `position_ms > 200`，关停后 `library.json` 时长在 1.9–2.1 s |
| E8 | WMA | **自动**：3 s WMA 夹具（`tests/fixtures/wma/tone.wma`，MF 编码）→ 扫描 1 行、`0:03`、autoplay 播放，关停后时长在 2.9–3.2 s |
| E9 | 任务栏图标 | **自动**：窗口离屏且不激活 → `WM_GETICON` 大/小与类图标均非空，大图标位图与嵌入 ICO 逐像素一致；`music-rust.exe` 的 PE 图标资源也与嵌入 ICO 逐像素一致；300 ms 后句柄不变，证明后续帧不会覆盖回默认图标 |

`MUSIC_E2E_AUTOPLAY=<行号>` 是第二个、也是最后一个测试钩子（`MUSIC_E2E_DUMP` 或
`MUSIC_PERF=1` 时生效），用于在无输入注入能力的前提下触发播放。

## 7. 内存基线

- 进程定位按 **PID**（由 snapshot 提供），不按进程名。
- 读数：`K32GetProcessMemoryInfo` + `PROCESS_MEMORY_COUNTERS_EX2.PrivateWorkingSetSize`（与任务管理器“内存(专用工作集)”同源）。
  - **不要**用 `PrivateUsage`：那是提交量，实测同一进程 `60.4 MB` vs 专用工作集 `43.7 MB`，差 17 MB，会把“达标”误判成“超标”。
  - **不要**用 PDH 计数器名：中文系统上 `Working Set - Private` 是本地化名称，且非管理员可能被拒。
- 校准参考（2026-11-30，本机，egui 0.37 探查程序，1143×797、5000 行、约 200 个汉字字形）：专用工作集 43.7 MB / 提交量 60.4 MB / 总工作集 88.7 MB。规格的 720×480 目标（P25）应低于此值，但差多少必须由首次基线给出。
- 稳态：首帧后 8 s 开始，每 250 ms × 40 次，取中位数（无扫描、无保存、不在滚动）。
- 峰值：全程 100 ms 轮询取最大值；用例必须包含“强制保存 + 全量滚动 + 一次重扫”。
- 机器：写死基准机（主机名、CPU、GPU/驱动、Defender 状态），记录在 `docs/memory-log.md` 表头；换机必须重测并标注。
- 夹具：`library.json` 的 sha256 一并记录。
- 门禁：稳态 ≤ 50 MB，峰值 ≤ 80 MB；相对基线 +3 MB 为软告警（需在 PR 说明）。
- **空闲基线看不到播放期开销**：解码缓冲区曾经只推进游标、不回收已交付样本，播放时按 PCM 速率增长 20.7 MB/min（4:22 的歌 +90 MB），切歌才回落。这类问题必须用「播放中」的曲线测，不能只看空闲。
  - `MUSIC_AUDIO=null` **不能**用于播放期测量：`NullSink` 无消费者，队列满 10 块后 `PlayerCore::fill` 一直持有 `pending`、不再调 `next_chunk`，而位置仍随 `IAudioClock` 前进，曲线是平的。实测设备 sink 在近静音（gain≈0）时同样会停摆。
  - 因此解码保留量的门禁放在 crate 内单元测试：`a_whole_track_does_not_accumulate_in_the_decode_buffer`（MP3，262 s 参考曲）、`a_whole_stream_does_not_accumulate_in_the_decode_buffer`（WMA，含 997 帧非对齐请求）。两个用例在修复前分别录得 23,171,422 与 264,600 个样本的峰值。
  - 进程级播放期数字只能人工在**可闻**音量下采（离屏、设备 sink、专用工作集），见 `docs/memory-log.md`「播放期内存」。

## 8. 性能预算

| 指标 | 预算 | 测法 |
|---|---|---|
| 冷启动到可交互（5000 首） | ≤ 1.5 s | 进程创建 → snapshot 首次出现且 `scan.done` |
| 5000 首扫描（warm cache） | ≤ 3 s | `scan.started_at` → `finished_at`，写入日志 |
| 滚动帧率 | ≥ 55 fps | kittest 之外的用户态测量：`MUSIC_PERF=1` 时每帧耗时写日志，取 P95 |
| 双击到出声 | ≤ 150 ms | 命令时间戳 → 第一次 `position_ms > 0` |
| seek 响应 | ≤ 100 ms | 命令时间戳 → 位置跳变 |
| 曲库保存 | ≤ 50 ms | persist 线程日志 |

采集入口：`tools/perf.ps1`（release，离屏 `-3000,0`，`MUSIC_PERF=1`）。它跑冷启动、5000 文件扫描、
点击出声、seek 与保存五项并判定预算；帧率一行只作参考：离屏窗口会被 DWM 降频，
`frame_p95_ms` 不能用来判定 60 fps，滚动帧率在副屏按 MC-7 人工确认（`AGENTS.md` 规则 1
禁止测试窗口出现在主屏）。

## 9. 人工验证

见 `docs/manual-checks.md`：坏文件、拔耳机、删文件夹、硬盘未插。每条必须填 Actual 与日期。

## 10. 完成定义（DoD）

- [ ] `tools/verify.ps1` 全绿（fmt/clippy/test/coverage）
- [ ] 白名单文件 100%，全局 lines ≥ 90%
- [ ] 八条 E2E 全绿，且运行期间 `window_rect.right <= 0`
- [ ] kittest 交互用例全绿；三张离屏截图人工确认中文与版式
- [ ] `tools/mem-baseline.ps1` 稳态 ≤ 50 MB、峰值 ≤ 80 MB，写入 `docs/memory-log.md`
- [ ] 性能预算六项达标
- [ ] `docs/manual-checks.md` 四条有记录
- [ ] 删除 `data/` 后重启可正常工作
