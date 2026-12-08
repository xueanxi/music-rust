# 决策记录（music-rust v1）

状态：**v2 定稿** ｜ 替代 v1（`1bd7ea1`）｜ 本文与 `architecture.md`、`ui.md`、`testing.md` 共同构成规格。

## 0. v2 变更说明

v1 经 42 条评审（13 BLOCKER / 21 MAJOR / 8 MINOR），本版逐条处置：

| 评审项 | 处置位置 |
|---|---|
| S1 E2E 不可驱动 | `testing.md` §5：kittest + 进程级 `E2eSnapshot` |
| S2 窗口位置优先级 | 本文 P13 + `architecture.md` §10 |
| S3 内存口径 | `testing.md` §6：`K32GetProcessMemoryInfo` 按 PID |
| S4 错误类型/Track.error | `architecture.md` §4、§5 |
| S5 AudioSink 缺能力 | `architecture.md` §3.3 |
| S6 关停协议 | `architecture.md` §7 |
| S7 TrackId | 本文 P16 + `architecture.md` §4.1 |
| S8 原子写顺序 | `architecture.md` §9 |
| S9 扫描代际/差集 | 本文 T10 + `architecture.md` §3.5 |
| S10 文件夹管理入口 | `ui.md` §4.1 |
| S11 消息枚举未定义 | `architecture.md` §5 |
| S12 依赖白名单 | `architecture.md` §1.1 |
| S13 随机袋 | `architecture.md` §4.3 |
| S14 覆盖率门禁 | `testing.md` §2 |
| S15 排序 | 本文 P17 |
| S16 空格与搜索冲突 | 本文 P7 + `ui.md` §5 |
| S17 prev/next/repeat | `ui.md` §5.1 |
| S18 夹具 | `testing.md` §4.1 |
| S19 性能夹具 | `testing.md` §7 |
| S20/S21 数字口径 | 本文 §5 + `testing.md` §6 |
| S22 像素单位 | 本文 P13.1 |
| S23 窗口恢复 | 本文 P13.2 |
| S24 单实例 | 本文 T18 |
| S25 坏文件入库 | 本文 T11 |
| S26 目录遍历端口 | `architecture.md` §3.4 |
| S27 快照基线/字体 | `testing.md` §5.3 |
| S28 不动磁盘 | 本文 P12.1 |
| S29 人工验证 | `testing.md` §9 |
| S30 深色标题栏 | `architecture.md` §10.3 |
| S31 双 repo/写盘线程 | 本文 T9/T7 |
| S32 拖放 | `architecture.md` §2.2 |
| S33 数据目录回退 | 本文 T19 |
| S34 版本锚定 | 本文 T1 + `architecture.md` §1.2 |
| S35–S42 | 对应章节 |

## 1. 约束

| 项 | 值 |
|---|---|
| 平台 | Windows 11 x64；不支持 Win10/ARM64 |
| 工具链 | `rustc 1.100.0 (0ef1bc386 2026-11-09)`，`rust-toolchain.toml` 锁死 |
| 交付 | 单 exe 绿色版；不写注册表、不装服务、无安装包 |
| 内存 | Release 下**专用工作集**：稳态 ≤ 50 MB，峰值 ≤ 80 MB；测法见 `testing.md` §6 |
| 曲库 | 目标 1000–5000 首；**v1 承诺到 20 000 首**，超过建议换 SQLite（`Repository` 已留口） |
| 格式 | v1 支持 MP3、WAV、WMA；解码器经 trait 可插拔 |
| 覆盖率 | workspace 全局 region ≥ 90%；白名单文件 100%（逐文件、表驱动用例） |
| E2E | 五条主路径见 `testing.md` §5 |

## 2. 产品决策

| 编号 | 决策 |
|---|---|
| **P1** | 简体中文界面，深色主题，极简无装饰；不跟随系统明暗 |
| **P2** | 标准 Win11 标题栏，用 `DwmSetWindowAttribute(DWMWA_USE_IMMERSIVE_DARK_MODE)` 强制深色；不自绘边框 |
| **P3** | 不显示封面图，不解析内嵌图片（ID3 APIC 直接忽略） |
| **P4** | 左侧四视图：全部歌曲 / 收藏 / 最近播放 / 播放队列；不提供文件夹树 |
| **P5** | 双击 = 当前视图整体成为队列，从该行开始播放 |
| **P6** | 队列支持拖拽排序与单曲移除；拖拽后当前项跟着 TrackId 走 |
| **P7** | 空格 = 播放/暂停，↑/↓ = 音量 ±5，←/→ = 上一首/下一首，**均仅当焦点不在文本输入框**（文本输入框内保留光标移动）；Tab 焦点遍历保留 |
| **P8** | 不做：拼音搜索、m3u、托盘、全局热键、歌词、EQ、音量归一化、多语言、自动更新、封面；仅保留歌曲行右键菜单「改名 / 识别歌曲 / 定位音乐文件」（P23/P26/P28），不扩展其他在线功能 |
| **P9** | 外部文件不接管：不注册打开方式、不解析命令行文件参数 |
| **P10** | 拖文件夹进窗口 = 导入（与按钮等价）；拖单个文件无反应；多个文件夹按顺序排队 |
| **P11** | 记住文件夹，启动后台重扫；扫描不到的曲目标记 `problem = Missing` 并灰显，**不自动删除**；提供“清理失效项”。重扫会刷新已有曲目的标题/艺术家/专辑/时长/文件大小（保留 `TrackId`、`added_seq`、收藏；本批标签不可读时不覆盖旧文本） |
| **P12** | 用户主动“移除文件夹”时，删除该文件夹下的曲目记录与对应收藏；**仅删记录，绝不触碰磁盘** |
| **P12.1** | 「移除文件夹」「清理失效项」**只能修改 `data/library.json`**；`music-core` 不依赖任何文件删除/写入 API（`walkdir` 与 `File::open` 只读）。由 `remove_folder_leaves_disk_untouched` 测试（前后 sha256 清单比对）保证 |
| **P13** | 退出恢复：队列、当前曲目（进度归零）、音量、静音、排序、窗口位置/尺寸/最大化；**不自动播放** |
| **P13.1** | `state.json` 与 Win32 一律**物理像素**；`ui.md` 的尺寸是逻辑 pt；换算只发生在 `music-platform/src/window.rs`（`dpi_to_scale` / `rect_to_points` / `min_window_size`） |
| **P13.2** | 窗口恢复判定表：① 上次最大化 → 以最大化恢复，忽略矩形；② 否则矩形与所有显示器工作区求交，交面积 <30% 或标题栏不可见 → 先按工作区收缩尺寸，再平移到最近显示器居中（保证居中后标题栏仍可见）；③ 可见窗口的 w/h 先按目标显示器 DPI 把 720×480 **逻辑 pt** 作为最小值（120 DPI → 900×600，192 DPI → 1440×960），再以 16384 **物理像素**为安全上限；**不按工作区截断**，否则副屏 192 DPI 上保存的 2773×1532 会在重启时被缩成 2560×1504；④ 恢复后 `GetWindowRect` 自检，失败回退 720×480 居中。`MUSIC_WINDOW_POS` 若存在，**在读取 state 之后覆盖位置**（物理像素），并跳过自检回退 |
| **P13.3** | 混合 DPI 拖拽：winit 0.30 的 `WM_DPICHANGED` 处理按自己算的矩形 + `MonitorFromWindow` nudge 重摆窗口，跨 125%/200% 边界时会让窗口骑跨边界并反复触发缩放（winit #4600 / #4573 / #4041，0.30.13 未修）。`music-platform::install_dpi_drag_fix` 对主窗口做 wndproc 子类化，**仅在拖动期间**（`WM_ENTERSIZEMOVE`..`WM_EXITSIZEMOVE`）把窗口摆回 `lParam` 的建议矩形（Microsoft 的 `WM_DPICHANGED` 契约）；非拖动路径（`place_window`、恢复、`MUSIC_WINDOW_POS`）不改行为 |
| **P13.4** | 关闭时的最终 `UiState`/`Shutdown` **不能只投递到 backend channel**：backend 的 `host_rx` 只在 UI 帧的 `drain_events` 里轮询，close 帧 `return` 后不会再有帧。`Host::shutdown` 必须在发送后同步调用 `App::pump_backend_for_shutdown()`，让 `Shutdown` 的同步 flush 真正执行；否则“调整尺寸后立即关闭”会保存上一次 2 s 去抖的旧尺寸（2026-12-08 E2E 实测） |
| **P13.5** | 启动恢复必须**二次落位**：`state.json` 是物理像素，而 winit 对 `WM_DPICHANGED` 采用 Windows 的“保持逻辑尺寸”建议矩形；在 192 DPI 副屏上启动时会把已保存的 `1600×1000` 再乘 192/120，变成 `2557×1596`（主屏无 DPI 变化所以正常）。`install_window` 在 `place_window(saved)` 后读回实际矩形，若与保存值不同，立刻再用保存的物理矩形 `place_window` 一次 |
| **P14** | 关闭窗口即退出，无托盘、无驻留 |
| **P15** | 单实例，键为 `Local\music-rust-{sha1(data_dir)}`；细节见 T18 |
| **P16** | `TrackId` = 规范化路径键，规则见 §4.1；它是 index / favorites / queue 的唯一主键 |
| **P17** | 排序：默认标题升序；规则见 §4.2；排序状态持久化 |
| **P18** | 文件夹管理入口见 `ui.md` §4.1：顶栏「添加文件夹」主按钮 + 「文件夹 (N)」popover（含移除、全部重扫）+ 条件出现的「清理失效项」 |
| **P19** | 「清理失效项」= 删除所有 `problem == Missing` 的曲目及其收藏；二次确认，文案见 `ui.md` §4.1 |
| **P20** | 恢复队列时若 `state.json` 中的 TrackId 不在库里 → 丢弃该项并记日志（不重建、不 panic） |
| **P21** | 播放中切歌（双击、上一首/下一首、自动下一首）时，列表把当前播放行滚到视口中央一次并高亮该行（选中它）；**不**切换视图、**不**清空搜索。当前行不在当前视图或过滤结果中时不滚动、不提示、不改选中；手动「◎ 定位」仍按 `ui.md` §5 切到「播放队列」并清空搜索 |
| **P22** | 「最近播放」= 历史播放列表：播放线程确认打开曲目（`TrackChanged`）即记一条，**每首只留一条**，重复播放移到最前；上限 **200 首不同歌曲**，满了静默丢最旧，不提示；顺序固定“最近在前”，**不参与列头排序**（列头不可点）；双击按 P5 把当前视图（过滤后）整体成队列并从该行往下播；**没有**清空入口，只能靠 200 条自然淘汰或删歌；记录持久化在 `state.json` 的 `history`；加载时丢弃不在曲库里的 id（同 P20 思路），删歌/移除文件夹/清理失效项后立刻瘦身；行内操作与其他视图一致（♡ 与 🗑 都在） |
| **P23** | 右键歌曲行弹出上下文菜单：`改名` 打开「编辑歌曲信息」弹窗，`识别歌曲` 走 P26。编辑只改标题/艺术家，默认填入当前值；`放弃`/`Esc` 不写盘，`保存`/`Enter` 写回原文件。写标签走播放线程握手：当前曲目先 flush + `close` 解码器，避免 `id3`/ASF 重写移动数据时读到半截文件；保存期间该曲目进入 Idle，**不自动续播**。格式：MP3 ID3v2.4（保留其他帧、移除 ID3v1）、WAV `LIST/INFO` 的 `INAM`/`IART`（保留其他 INFO 子块与音频块；UTF-8 + NUL），若 WAV 同时带内嵌 `id3 ` 块则同步更新其 `TIT2`/`TPE1` 并保留其他帧、WMA ASF Content Description（保留其余 3 个字段、更新头大小/对象数/File Properties 文件大小）。成功：更新内存行与 `library.json`，清除该行的 `MetaUnreadable`，提示 `已保存：<文件名>`；失败：原行与文件都不变，提示 `保存失败：<文件名>（<错误>）`。标题 trim 后不能为空；艺术家可为空（清除该字段）。缺失行只提示、不打开编辑/识别。写失败时临时文件删除，原文件保持字节不变 |
| **P24** | 歌曲列表在「艺术家」与「时长」之间显示「文件大小」列：扫描时读取文件字节数并随 `library.json` 持久化，重扫与标签写回后刷新；B/KB/MB/GB 按 1024 进制、保留一位小数（B 不带小数）；缺失行显示「缺失」，未知显示「--」；列头可排序（`sort_key = "size"`），`None` 永远排最后 |
| **P25** | 默认窗口 **720×480**（与最小尺寸相同）。新建 profile 直接按此开窗；已有 `state.json` 在首次运行本版本时，按保存的 DPI 把窗口缩到 720×480 逻辑点，并在数据目录写一次 `.window-720x480` 标记；之后用户再调整尺寸不再覆盖。目的：200% DPI 下省掉约 0.5 MP 的 GL/egui 缓冲（125% 实测 900×600→720×480 约 −1.6 MB；192 DPI 按实测 5.3 MB/MP 估，1763×1069→1440×960 约 −2.7 MB）。 |
| **P26** | 歌曲识别仅使用 AHA Music 的免登录 quick 接口：上传原始音频字节到 `POST https://aha-music.com/identify`，multipart 字段 `sample` + 恰好 8 个空格的 `marker`；返回 `data.title` 与全部 `data.artists[*].name`（逗号连接）。成功后通过 P23 的同一 `UpdateTrackTags` 握手写回标题/艺术家，**不改文件名**。同一时刻最多一个识别任务；缺失文件、空文件、超过 99 MiB、无匹配、限流或服务错误只提示，不破坏原标签。识别在短期工作线程执行，UI 不阻塞；不实现需要登录 + Turnstile 的 full-scan，也不静默重试。上传前提示 `正在识别：<文件名>`，让用户知道音频会发送到 AHA Music |
| **P27** | 应用显示名「迷你音乐」：窗口标题（标题栏 / 任务栏 / Alt-Tab）用中文名，代码里由 `music_app::APP_NAME` 单点定义。`music-rust` 只是项目名，继续用于仓库、crate、`music-rust.exe`、数据目录 `%LOCALAPPDATA%\music-rust\data`、日志 `music-rust.log`、单实例互斥体与 `AppUserModelID`——这些是磁盘/系统身份，改名会丢旧 `library.json`/`state.json` 并拆散任务栏分组 |
| **P28** | 右键「定位音乐文件」：`ILCreateFromPathW` → `SHOpenFolderAndSelectItems` → `ILFree`，打开父文件夹并选中该文件；不 spawn `explorer.exe`、不拼命令行，路径含空格或 shell 字符也不需要转义。缺失行只提示 `该文件已缺失：<文件名>`，不打开文件夹；shell 拒绝时提示 `无法打开文件夹：<文件名>` 并记日志。**不在 UI 线程同步执行**：由 `music-app::reveal::Revealer` 投递到专用短生命周期工作线程（线程内 `CoInitializeEx(STA)`），UI 只轮询结果；`SHOpenFolderAndSelectItems` 在冷启动的资源管理器或慢盘上可阻塞数秒，同步调用会冻结整帧（右键菜单不消失、`WM_CLOSE` 不处理，见 MC-13）。同一时刻最多一个请求在途，重复点击丢弃。不注册文件关联（P9） |

## 3. 技术决策

| 编号 | 决策 |
|---|---|
| **T1** | 4 个 crate：`music-core` / `music-codec` / `music-platform` / `music-app`；根为 virtual workspace，版本集中在 `[workspace.dependencies]` |
| **T2** | UI：`eframe 0.37` + `glow`；表格虚拟化用 `egui_extras::TableBuilder`（若探查否决则 `ScrollArea::show_rows`）；`accesskit` 开启 |
| **T3** | 解码：`symphonia 0.6.1`，`default-features = false, features = ["mp3","wav","pcm","id3v2","id3v1"]`；仅用于播放，不用于建库 |
| **T4** | 元数据：MP3 用 `id3 1.17`（失败隔离好，`NoTag` 与损坏可区分）；WAV 用自带的 RIFF 读取器（`fmt `/`data` 算时长，`LIST/INFO` 的 INAM/IART/IPRD 作标签；若同一文件还带内嵌 `id3 ` 块，则按字段优先采用其 TIT2/TPE1/TALB，ID3 字段只有 `?` 占位时保留 INFO 的真实值）；WMA 用 ASF 头（play duration − preroll、Content Description / WM/AlbumTitle）；标签缺失回退文件名 |
| **T5** | 输出：WASAPI 共享模式，`AUTOCONVERTPCM \| SRC_DEFAULT_QUALITY \| EVENTCALLBACK`；源格式固定 44.1k/2ch/f32；`IAudioClient::Initialize(SHARED, …, 0 periodicity)` |
| **T6** | 缓冲：`crossbeam_channel::bounded(10)`，每块 2048 帧（约 46 ms，合计约 460 ms）；解码端 `send_timeout(50ms)` 轮询取消 |
| **T7** | 线程：UI / 扫描 / 播放（含解码）/ 输出（sink 内部）/ 持久化，共 5 条常驻线程；识别时按需启动 1 条短期工作线程（T27）。关停协议见 `architecture.md` §7 |
| **T8** | 字体：运行时用 `memmap2` 映射 `C:\Windows\Fonts\msyh.ttc`，经 `FontData::from_blob(Arc<Mmap>, 0)` 零拷贝注册（实测私有内存增量 0.0 MB，图集 16384×32 ≈ 2 MB）；缺失时回退 egui 默认字体并告警（中文会方框）。**不打包第三方字体**（授权与体积都不划算） |
| **T9** | 持久化拆两个 repo：`LibraryRepo`（变更驱动，防抖 500 ms）与 `StateRepo`（退出/切歌/暂停，节流 2 s）；由独立 persist 线程写 |
| **T10** | 扫描：`ScanSession` + `ScanId` + 按文件夹差集；同一时刻仅一个会话，新请求取消旧的；`Finished{ok:false}` 不参与差集 |
| **T11** | 坏文件一律入库一行：ID3 坏 → `MetaUnreadable`；解码头/帧报错 → `DecodeFailed`；duration 未知 → `None` 显示 `--:--`；双击非 `None` 的 problem 行不播放并提示。**截断文件不算失败**：symphonia 对截断的末帧返回干净 EOS（实测），按“能播多少播多少”处理；不要用“解码包数少于参考值”去猜截断 |
| **T12** | 测试注入：`NullAudioSink`、`FakeClock`、`FakeWalker`、`FakeMetadataReader`、`MemoryRepo` |
| **T13** | 二进制 `#![windows_subsystem = "windows"]`，从第一次提交起 |
| **T14** | 日志：`tracing` + `tracing-appender`，`music-rust.log` / `.log.1` 各 2 MB；默认 `warn`，`MUSIC_LOG=debug` 打开 |
| **T15** | 时间源：`trait Clock { fn now(&self) -> Instant }`；`FakeClock` 用 `Mutex<Duration>` 偏移，`Clone` 共享 |
| **T16** | 播放位置：`IAudioClock::GetPosition/GetFrequency`（频率是 8×采样率，实测 352 800）；`AudioSink::position()` 返回已播时长，暂停时冻结；**不用 frames_written**（领先一个缓冲 23.5 ms） |
| **T17** | ID3 损坏导致 symphonia 整体 probe 失败 → 用 `SkipId3Source`（解析 10 字节头 + syncsafe 长度，跳过标签）重试一次；仍失败 → `DecodeFailed` |
| **T18** | 单实例：`Local\` 互斥体（per data dir）；第一实例把 `{pid, hwnd, started_at}` 原子写入 `data/instance.json`；第二实例 `SendMessageTimeoutW(hwnd, WM_APP_ACTIVATE, …, 500ms)`，失败重试 10×100 ms；仍失败则正常启动；收到消息后 `SetForegroundWindow`，失败则 `FlashWindowEx`（不承诺置顶） |
| **T19** | 数据目录：`MUSIC_DATA_DIR`（相对 → 相对 exe 目录）→ `<exe>\data` → `%LOCALAPPDATA%\music-rust\data`，第一个可写者胜出；全失败 → 只读模式（可播放、不保存，状态栏常驻提示） |
| **T20** | 覆盖率：workspace 全量 `cargo llvm-cov --workspace --all-targets`；测试代码放 `src/**/tests.rs` 并由文件名正则排除，避免自我覆盖；排除表见 `testing.md` §2 |
| **T21** | UI 测试用 `egui_kittest` 的交互与无障碍查询，**不用图像快照**（快照渲染器需要 `wgpu` feature，实测会 panic，且带来 260 MB 级内存与跨机器不确定）；视觉检查靠真实进程离屏 `PrintWindow` 截图人工审阅 |
| **T22** | WAV：解码复用 `SymphoniaSource`（`wav`+`pcm` feature），只换 probe hint；时长读 `data` 大小与 `byte_rate`，不解码；扫描扩展名由 `SourceFactory::extensions` 汇总后注入 `FsWalker`/`ThreadedScanner`，`music-core` 不出现任何格式名 |
| **T23** | WMA：解码走 Windows Media Foundation `IMFSourceReader`（`wav`/`pcm` 不引入第三方库），输出 16-bit PCM 后转 f32；ASF 头由 `music-codec/src/asf.rs` 解析，扫描不碰 COM；`MFStartup` 进程一次、SourceReader 只在播放线程（MTA）创建；seek 后按首包时间戳丢弃到目标位置；`music-platform/src/wma.rs` 属桌面 glue，排除覆盖率统计，由 5 个解码测试 + WMA E2E 覆盖 |
| **T24** | 删除歌曲：行尾垃圾桶 → 二次确认（危险红）→ `Command::DeleteTrack`；播放线程先 `Transport::close()` 释放文件句柄，再从队列移除并回 `TrackDeleted`；backend 收到 ack 后 `remove_file`、删曲库/收藏并保存。当前曲目删除后停在 Idle，不自动跳下一首；删除失败（权限/占用）保留曲库行并提示，避免“列表没了文件还在” |
| **T25** | 字体图集上限：每帧读 `font_image_size()`，RGBA 超过 **4 MiB** 且距上次重建 ≥5 s，就用 1 ulp 的 `FontTweak.scale` 重新 `set_fonts`（egui 只在字体定义变化时重建，`FontData::eq` 先比 tweak，不会 memcmp 20 MB 字体），清空图集后只重栅格化可见字形。实测 200% DPI、2654 个汉字 × 3 个字号可涨到 16384×512 = **32 MB**；一屏 10–20 行约 2 MB，50 行 4 MB，故 4 MiB 约留两屏余量。代价：重建帧 1–3 ms，快速滚动时最多每 5 s 一次。测试：`crates/music-app/tests/atlas.rs` + `theme::tests`。 |
| **T26** | 在线识别传输：`music-platform/src/http.rs` 直接用 Windows WinHTTP（HTTPS + 系统代理），不引入 reqwest/rustls；multipart 以 64 KiB 块流式写文件，响应上限 8 MiB，解析/连接/发送/接收超时分别为 30/30/120/120 s。`music-app/src/song_id.rs` 只负责 AHA 协议、限额与 JSON 解析 |
| **T27** | 识别任务：UI 只设置 `UiState::identifying` 并发 `UiRequest::IdentifySong`；Host 起短期线程，通过 `crossbeam_channel::bounded(1)` 回传 `Result<(title, artist), String>`。Host 每 100 ms 轮询，成功时调用 `App::finish_identification` 将普通 `Command::UpdateTrackTags` 放入既有命令队列，后续统一经 `dispatch`/`route` 走 P23 的播放线程握手与失败语义 |


## 4. 关键规则

### 4.1 TrackId（P16）

```
1. 输入先 std::path::absolute()（相对路径禁止入库；相对 path 相对 exe 目录解析）。
2. 内部保存两种形态：
   path     = 绝对路径原文（用于打开与显示，保留大小写与 \\?\ 前缀）
   id       = 规范化键，仅用于索引/收藏/队列：
              a. 去除 \\?\ 与 \\?\UNC\ 前缀；
              b. 分隔符统一为 '\'，去掉末尾分隔符；
              c. Unicode NFC（unicode-normalization）；
              d. 全量小写（char::to_lowercase，非 ASCII-only）；
              e. 结果必须是合法 UTF-8（否则用 lossy 并在日志告警）。
3. 打开文件时使用 path；若长度 > 240 字符，补回 \\?\ 前缀。
4. 链接：walkdir follow_links=false，junction/symlink 不跟随，计数并 debug 日志。
5. 硬链接：不同路径即不同曲目（v1 明确不支持按 inode 合并）。
6. 嵌套文件夹：允许；移除文件夹时只删除“不再属于其他已登记文件夹”的曲目。
7. 同一 id 二次入库：合并 folder 归属，保留首次的 Track 记录。
```

12 条表驱动用例（大小写、长路径、NFC/NFD、junction、嵌套、UNC、末尾斜杠、`.`、硬链接、相对路径、非 UTF-8 文件名、重复添加）为 `music-core` 100% 白名单的必备用例。

### 4.2 排序（P17）

```
默认：标题升序。
比较：NFC → 全角转半角 → 小写 → Unicode 码点序（不做拼音）。
次序：missing 行永远排最后 → 主键比较 → TrackId 升序打破平局（全序，保证稳定）。
空值：artist/album 空显示“未知艺术家/未知专辑”，排序时排在非空之后；duration/size None 排最后。
扫描：Batch 内先按 TrackId 升序合并，插入后立即按当前排序重排 → 任意时刻顺序确定。
持久化：state.json 的 sort_key / sort_dir。
```

### 4.3 排序与队列的关系

双击时队列 = **当前视图在“搜索过滤后”的列表顺序**快照；队列一旦生成不再随排序变化重排（避免播放中被重排）。

## 5. 数字口径

- 内存：只认 `PROCESS_MEMORY_COUNTERS_EX2.PrivateWorkingSetSize`（任务管理器“内存(专用工作集)”同源）。首个整机基线（release、900×600、5000 行、13 个真实夹具、WASAPI 共享模式）为 **median 46.77 MB / peak 46.92 MB**（`docs/memory-log.md`；T09 用 40 样本复测为 median 48.05 / peak 52.95，峰值含启动，仍低于 80 MB 峰值预算）；同一进程的提交量比私有工作集高约 17 MB，总工作集更高——三者不可混用。探查程序（egui 0.37、1143×797、5000 行文本）曾是 43.7 MB，可作纯 UI 上限参考。
- 预算余量只有约 3 MB：任何新增依赖、字体图集膨胀、图片缓存都会吃掉它。缓解顺序：缩窗口 → 减少常驻字形 → 关 accesskit → 才考虑放宽预算。
- 性能：55 fps / 150 ms / 100 ms 三项的测法见 `testing.md` §8；不达标即回归。
- 估算不进入合计：`architecture.md` §8 的表分“实测”与“估算”两列。

## 6. 被否方案

| 方案 | 实测 | 否决原因 |
|---|---|---|
| egui + wgpu | 空窗口 263.7 MB | 驱动侧分配，超预算 5 倍 |
| Slint 软件渲染 | 空窗 5.4 MB；5000 行 37.3/45.1 MB；21 步/秒；离屏 `PrintWindow` 全白 | 内存贴顶、滚动 1/3、无法截图回归 |
| Slint femtovg | 29.2 MB | 无内存优势，多一层构建与授权问题 |
| 原生 Win32 自绘 | 1.2 MB | 工期 +3~4 周，UIA 不可见，E2E 只能坐标点击 |
| Tauri/WebView2 | 未测 | 多进程，50 MB 口径必然超标 |
| 自带重采样 | —— | `AUTOCONVERTPCM` 已覆盖 |

## 7. 已知风险与缓解

| 风险 | 缓解 |
|---|---|
| egui 增长吃掉余量 | 门禁脚本进 `tools/verify.ps1`；每次记录稳态/峰值 |
| 字体图集只增不减 | 4 MB 上限 + 清空重建 + 内存脚本覆盖“滚动 5000 行” |
| 驱动侧 GL 私有分配 | 基线机固定，记录 GPU/驱动版本；换机需重测 |
| WASAPI 设备切换 | `AudioEvent::DeviceInvalidated` → Paused + 提示；不自动恢复 |
| 扫描期 UI 卡顿 | 每批 200 条 + 每帧最多消费一批 |
| JSON 写坏 | ReplaceFileW 备份 + `.bak` 回退 + 坏文件归档（保留 3 个） |
| 双进程写库 | `Local\` 互斥体 + `instance.json` 激活 |
| WMA 依赖系统 Media Foundation（Windows N 版需媒体功能包） | 缺失时 `WmaSource` 返回不支持格式，MP3/WAV 不受影响；不打包第三方解码器 |
| 旧标签编码不统一（GBK） | 统一策略在 `music-codec/src/text.rs`：UTF-8 优先；无效则严格 GB18030，要求存在连续多字节序列（避免把西文重音字母误判为 GBK），GB2312 里的假名/西里尔/拼音字母同样接受；否则 lossy 兜底。MP3 ID3 声明 Latin-1 实为 GBK 的值按字节还原后走同一判定（西文重音标题不动）；WAV `LIST/INFO` 直接按原始字节解码，不再先 lossy；同一 WAV 的内嵌 `id3 ` 块按帧声明编码解码，按字段优先于 INFO，但 ID3 只有 `?` 占位时保留 INFO 的真实值。全是 `U+FFFD` 的值按缺失处理，回退文件名。旧库启动重扫会刷新文本 |
| 删除时文件被占用/只读 | 当前曲目先关闭解码器；仍失败则保留曲库行并提示系统错误，队列可能已移除，用户可重试或手动处理 |
| 覆盖率被 `#[cfg(test)]` 刷分 | 测试代码移出 `src`；`--ignore-filename-regex` 只排 `tests/` 与生成代码 |
