# 架构设计（music-rust v1 · v2）

配套：`decisions.md`（决策）、`ui.md`（界面）、`testing.md`（验收）。
本文所有签名即契约：四个 crate 由不同 agent 并行实现，**以下类型不得擅自增删字段**；需要变更时先改本文并同步所有实现。

## 1. 工程结构

### 1.1 Crate 与依赖白名单

```
music-core        纯逻辑，无 OS、无 UI
music-codec       symphonia 解码（MP3/WAV）+ ASF 元数据（WMA）+ id3 / RIFF INFO / WAV 内嵌 ID3 / ASF 标签读写
music-platform    WASAPI、Media Foundation（WMA）、Win32 窗口/单实例/字体/文件对话框/资源管理器定位
music-app         egui 界面 + 装配 + 线程驱动（bin: music-rust）
```

| crate | runtime 依赖（只允许这些） | dev 依赖 |
|---|---|---|
| `music-core` | `serde`(derive)、`serde_json`、`thiserror`、`walkdir`、`crossbeam-channel`、`tracing`、`unicode-normalization` | `tempfile`、`proptest` |
| `music-codec` | `music-core`、`symphonia`、`id3`、`encoding_rs`、`thiserror` | `tempfile`、`sha2` |
| `music-platform` | `music-core`、`windows`、`memmap2`、`tracing`、`serde`、`serde_json` | `tempfile` |
| `music-app` | 上述三个、`eframe`、`egui`、`egui_extras`、`crossbeam-channel`、`serde`、`serde_json`、`tracing`、`tracing-appender`、`tracing-subscriber` | `egui_kittest`、`tempfile` |

**强制手段**：`music-app/tests/dep_guard.rs` 调用 `cargo metadata`，断言 `music-core` 的依赖集合 ⊆ 白名单、workspace 内没有两份 `egui`。违反即测试失败（不依赖 cargo-deny 的额外安装）。

禁止：`music-core` 出现 `egui`/`eframe`/`windows`/`symphonia`/`cpal`/`id3`；`music-codec`/`music-platform` 反向依赖 `music-app`；任何 crate 依赖 `music-app`。

### 1.2 版本锚定

根 `Cargo.toml` 为 virtual workspace，`[workspace.dependencies]` 唯一版本源；各 crate 用 `foo.workspace = true`。

```toml
[workspace]
members = ["crates/music-core", "crates/music-codec", "crates/music-platform", "crates/music-app"]
resolver = "2"

[workspace.dependencies]
music-core = { path = "crates/music-core" }
music-codec = { path = "crates/music-codec" }
music-platform = { path = "crates/music-platform" }
serde = { version = "1", features = ["derive"] }
serde_json = "1"
thiserror = "2"
walkdir = "2.5"
crossbeam-channel = "0.5"
tracing = "0.1"
tracing-appender = "0.2"
unicode-normalization = "0.1"
tempfile = "3"
proptest = "1"
symphonia = { version = "0.6.1", default-features = false, features = ["mp3", "wav", "pcm", "id3v2", "id3v1"] }
id3 = "1.17"
windows = { version = "0.62", features = [
  "Win32_Foundation", "Win32_Security", "Win32_Storage_FileSystem",
  "Win32_System_Com", "Win32_System_Com_StructuredStorage",
  "Win32_System_LibraryLoader", "Win32_System_Threading", "Win32_System_Variant",
  "Win32_Media_Audio", "Win32_Media_MediaFoundation", "Win32_Networking_WinHttp",
  "Win32_UI_Shell", "Win32_UI_WindowsAndMessaging", "Win32_Graphics_Dwm",
] }
memmap2 = "0.9"
eframe = { version = "0.37", default-features = false, features = ["glow", "default_fonts", "accesskit"] }
egui = { version = "0.37", features = ["default_fonts"] }
egui_extras = "0.37"
egui_kittest = { version = "0.37", features = ["eframe"] }
```

`music-core` 额外声明 feature：

```toml
[features]
test-support = []   # 暴露 FakeClock / FakeTransport / MemoryRepo / FakeWalker / FakeMetadataReader
```

其他 crate 的 `[dev-dependencies]` 用 `music-core = { workspace = true, features = ["test-support"] }`；`NullSink` 不需要 feature，生产构建也用（`MUSIC_AUDIO=null`）。

`rust-toolchain.toml`：

```toml
[toolchain]
channel = "1.100.0"
components = ["rustfmt", "clippy", "llvm-tools-preview"]
targets = ["x86_64-pc-windows-msvc"]
```

`rustfmt.toml`：`edition = "2021"`、`max_width = 100`。
`Cargo.lock` 入仓；CI/verify 第一条命令 `cargo metadata --locked`。

### 1.3 egui 0.37 的 API 事实（实测，写代码前先读）

- `eframe::App` **没有 `update`**，唯一必填方法是 `fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame)`；另有可选的 `fn logic(&mut self, ctx: &Context, frame: &mut Frame)` 与 `fn on_exit(&mut self, gl: Option<&glow::Context>)`。
- `SidePanel` / `TopBottomPanel` **已不存在**：用 `egui::Panel::left(id).exact_size(160.0).frame(f).show(ui, |ui| …)`、`Panel::top(..)`、`Panel::bottom(..)`；`CentralPanel` 用 `no_frame()` / `default_margins()`。
- `FontData::from_blob(Arc<dyn AsRef<[u8]> + Send + Sync>, index)` 可零拷贝持有 `memmap2::Mmap`；`from_owned` 会复制 19 MB。`music-platform` 不依赖 egui，返回 `SystemFont { blob: Arc<Mmap>, index: u32 }`，由 `music-app` 调 `FontData::from_blob` 转换。
- `TableBuilder` 在 0.37 仍虚拟化（`body.rows(40.0, 5000, …)` 只布局可见行，实测 0.31 ms/帧）；但 `TableRow::response()` 只是各单元格响应的并集，单元格必须 `Sense::click()` 才能触发整行点击。
- `dropped_files` 已改为 `Vec<Arc<dyn DroppedFile>>`，字段变方法：`f.path() -> &Path`、`f.bytes()`；`hovered_files` 每帧都触发，需要去重。
- egui 0.37 的字体图集是 16384×32 的条带（约 200 个汉字字形 ≈ 2 MB），不是 2048²。

## 2. 模块地图

### 2.1 music-core

| 模块 | 职责 | 100% 白名单 |
|---|---|---|
| `model.rs` | `TrackId`、`Track`、`TrackProblem`、`Folder`、`FolderId`、`RepeatMode`、`PlaybackState` | 是 |
| `timeline.rs` | `TrackKey` 规范化、排序比较器、`Collator` | 是 |
| `library.rs` | 曲库聚合：增删文件夹、合并扫描批、缺失标记、收藏、清理失效项 | 是 |
| `queue.rs` | 队列状态机（随机袋、repeat、prev/next 决策） | 是 |
| `player.rs` | `PlayerCore`：命令→状态迁移，依赖 `Transport` 端口，不碰线程 | 是 |
| `scan.rs` | 扫描编排：遍历→元数据→分批；`ScanSession` 代际 | 是 |
| `repo.rs` | 两个 Repository trait 的 JSON 实现、原子写、迁移、`.bak` 回退 | 是 |
| `ports.rs` | trait 定义（无可执行行，**不在** 100% 名单） | 否 |
| `null_sink.rs` | `NullSink`：不打开设备的 `AudioSink` 实现，用 `Clock` 推进位置；生产（`MUSIC_AUDIO=null`）与测试共用 | 是 |
| `test_support.rs` | `FakeClock`、`FakeTransport`、`FakeAudioSource`、`MemoryRepo`、`FakeWalker`、`FakeMetadataReader`；由 feature `test-support` 暴露给其他 crate 的测试 | 否（排除） |
| `error.rs` | 错误枚举 | 否（只读数据） |
| `volume.rs` | 音量曲线 `volume_to_gain` | 是 |

### 2.2 music-app

| 模块 | 职责 | 覆盖率 |
|---|---|---|
| `main.rs` | `AppConfig`、文件日志、`host::run` | 排除 |
| `app.rs` | `App`：状态、输入、事件消费、`e2e_snapshot` | 覆盖（kittest + E2E） |
| `ui/*.rs` | 侧栏、表格、播放条、popover、提示条 | 覆盖（kittest） |
| `backend.rs` | `LiveBackend`：库/队列镜像、扫描消息、`HostRequest` | 覆盖（E2E 进程） |
| `host.rs` | eframe 宿主：命令分发、拖放导入、关闭协议、`MUSIC_E2E_DUMP` | 覆盖（E2E 进程） |
| `perf.rs` | `MUSIC_PERF=1`：帧耗时分位数、点击出声/seek 延迟状态机 | 覆盖（单测） |
| `wiring.rs` | 按 §10.1 顺序装配播放线程、扫描器、持久化与 UI | 排除（装配） |
| `playback_thread.rs` | 驱动 `PlayerCore` 的循环（薄） | 排除（线程壳） |
| `persist_thread.rs` | 防抖写盘（薄） | 排除（线程壳） |

排除名单必须与 `testing.md` §2 的 `coverage-exclude.txt` 完全一致。

### 2.3 App 与 UI 的接缝（决定 kittest 能不能用）

```rust
/// 纯 UI：不出现 eframe / Frame / HWND / 线程 / 文件 IO。
pub struct App { /* UiState + Box<dyn AppBackend> */ }

impl App {
    pub fn new(backend: Box<dyn AppBackend>, initial: UiState) -> Self;
    pub fn ui(&mut self, ui: &mut egui::Ui);
    pub fn take_commands(&mut self) -> Vec<Command>;
}

/// 生产环境的 eframe 适配层，只有这一个类型实现 eframe::App。
pub struct EframeApp { inner: App }
impl eframe::App for EframeApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) { self.inner.ui(ui) }
}

/// UI 读取与写入的唯一通道；T08 用通道实现，T07 的测试用假实现。
pub trait AppBackend: Send {
    fn library(&self) -> &Library;
    fn queue(&self) -> &Queue;
    /// 最近播放的 id，最近在前（P22）。
    fn history(&self) -> &[TrackId];
    fn player(&self) -> &PlayerState;
    fn position(&self) -> Duration;
    fn scan_progress(&self) -> ScanProgress;
    fn message(&self) -> Option<String>;
    /// 播放线程/扫描线程推来的事件，UI 每帧排空。
    fn drain_events(&mut self) -> Vec<PlaybackEvent>;
    fn drain_scan(&mut self) -> Vec<ScanMsg>;
}
```

约束：
- `App::ui` 的签名里不得出现 `eframe::Frame`、`&mut dyn Any` 或任何 OS 类型；kittest 直接构造 `App` 并逐帧调用 `ui`。
- **命令只有一个出口**：UI 把 `Command` push 进 `App` 内部的 `Vec`，T08 每帧 `take_commands()` 后转发；`AppBackend` 不提供 `dispatch`。
- `EframeApp` 只做转发与 `request_repaint` 节流（播放中 60 Hz，空闲 2 Hz）。

## 3. 端口（ports.rs）

### 3.1 解码

```rust
pub struct SourceSpec {
    pub sample_rate: u32,
    pub channels: u16,
    pub duration: Option<Duration>,
}

pub enum ChunkStatus { Data, Eof }

/// 一个已打开的音频流。格式无关；MP3 只是第一个实现。
pub trait AudioSource: Send {
    fn spec(&self) -> SourceSpec;
    fn seek(&mut self, to: Duration) -> Result<(), DecodeError>;
    /// 向下取整到帧边界；返回本次写入的帧数（0 且 Eof 表示结束）。
    fn next_chunk(&mut self, max_frames: usize) -> Result<(Vec<f32>, ChunkStatus), DecodeError>;
}

pub trait SourceFactory: Send + Sync {
    fn extensions(&self) -> &'static [&'static str];
    fn open(&self, path: &Path) -> Result<Box<dyn AudioSource>, DecodeError>;
}
```

### 3.2 播放传输（供 `PlayerCore` 使用）

```rust
/// PlayerCore 只认这个端口；生产实现 = 解码器 + AudioSink，测试实现 = FakeTransport。
pub trait Transport: Send {
    fn open(&mut self, path: &Path, spec_hint: Option<Duration>) -> Result<SourceSpec, DecodeError>;
    fn seek(&mut self, to: Duration) -> Result<(), DecodeError>;
    fn next_chunk(&mut self, max_frames: usize) -> Result<Option<AudioChunk>, DecodeError>;
    /// 队列满时把块原样退回。
    fn submit(&mut self, chunk: AudioChunk) -> Result<Option<AudioChunk>, AudioError>;
    fn flush(&mut self) -> Result<(), AudioError>;
    fn set_gain(&mut self, gain: f32);
    fn position(&self) -> Duration;
    fn poll_event(&mut self) -> Option<AudioEvent>;
}
```

### 3.3 音频输出

```rust
pub type AudioChunk = Box<[f32]>; // 交错采样

pub enum AudioEvent {
    Underrun,
    DeviceInvalidated,
    DeviceChanged { sample_rate: u32 },
    Closed,
}

pub trait AudioSink: Send {
    fn start(&mut self, spec: SourceSpec) -> Result<(), AudioError>;
    /// 非阻塞；内部队列满（约 460 ms）时返回 Ok(Some(chunk)) 把数据退回。
    fn submit(&mut self, chunk: AudioChunk) -> Result<Option<AudioChunk>, AudioError>;
    /// 丢弃内部队列并 IAudioClient::Reset；不重建端点。用于 seek / 切歌。
    fn flush(&mut self) -> Result<(), AudioError>;
    fn set_gain(&mut self, gain: f32);
    /// 已播时长；IAudioClock 基准，暂停时冻结，跨 seek 重新锚定。
    fn position(&self) -> Duration;
    fn poll_event(&mut self) -> Option<AudioEvent>;
    fn pause(&mut self);   // 可逆的端点 Stop，位置冻结，端点不重建
    fn resume(&mut self);
    fn stop(&mut self);    // 换曲：清队列 + 位置重锚
}
```

约束：
- `position()` 用 `IAudioClock::GetPosition()/GetFrequency()`；实测频率为 8×采样率（44.1k → 352 800），必须用 `GetFrequency` 归一化，禁止写死。
- 设备时钟只数“自打开以来播了多少帧”，不知道解码器的新时间戳：`Transport::seek(to)` 必须记录 `seek_base = to` 与 `anchor = sink.position()`，`position() = seek_base + (sink.position() - anchor)`；否则 seek 后进度条仍停在旧位置（T09 实测）。
- `submit` 绝不阻塞，保证播放线程能在 5 ms 内响应 Stop/Seek。
- `flush` 只 Reset，不重建 `IAudioClient`（实测重初始化 >100 ms）。
- 增益曲线在 `music-core::volume` 计算，sink 只做乘法。

### 3.4 文件系统与元数据

```rust
pub enum WalkError {
    PermissionDenied(PathBuf),
    TooLong(PathBuf),
    LinkLoop(PathBuf),
    Io(PathBuf, std::io::Error),
}

pub trait DirWalker: Send + Sync {
    /// 目录错误以 Err 项出现在流里，不中断遍历。不跟随 symlink/junction。
    fn walk(&self, root: &Path) -> Box<dyn Iterator<Item = Result<PathBuf, WalkError>> + Send + '_>;
}

pub trait MetadataReader: Send + Sync {
    fn read(&self, path: &Path) -> Result<TrackMeta, MetaError>;
    /// 文件字节数，供歌曲列表的“文件大小”列使用；无文件系统视图的
    /// 测试替身返回 `None`。
    fn size(&self, path: &Path) -> Option<u64>;
}

/// 编辑器只允许改这两项；`artist` 为空表示清除艺术家标签。
pub struct TrackTags {
    pub title: String,
    pub artist: String,
}

/// 把编辑后的标题/艺术家写回原文件。实现负责容器细节，失败时必须保持原文件
/// 字节不变（WAV/WMA 走同目录临时文件 + rename，MP3 由 id3 原地平移）。
pub trait TagWriter: Send + Sync {
    fn write(&self, path: &Path, tags: &TrackTags) -> Result<(), TagWriteError>;
}

pub struct TrackMeta {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub duration: Option<Duration>,
}

pub trait Clock: Send + Sync {
    fn now(&self) -> Instant;
}
```

### 3.5 扫描会话

```rust
pub struct ScanId(pub u64);
pub struct FolderId(pub String); // 规范化路径键

pub enum ScanMsg {
    Started  { id: ScanId, folder: FolderId },
    Batch    { id: ScanId, folder: FolderId, tracks: Vec<Track> },
    FolderFailed { id: ScanId, folder: FolderId, error: MetaError },
    Finished { id: ScanId, folder: FolderId, ok: bool },
}

pub trait Scanner: Send + Sync {
    fn start(&self, id: ScanId, folder: &Folder, tx: Sender<ScanMsg>) -> ScanHandle;
}
pub struct ScanHandle { /* cancel() */ }
```

规则（实现与测试都必须遵守）：
1. 全局同一时刻只有一个 `ScanId`；新扫描先 `cancel()` 旧句柄。
2. UI 丢弃 `id != current_scan` 的一切消息。
3. **差集按文件夹**：只对 `Finished{ok:true}` 的文件夹计算；`ok:false` 时该文件夹内曲目的 `problem` 保持原值。
4. 移除文件夹时立即 `cancel()` 并丢弃该 `FolderId` 的在途消息。
5. 支持的扩展名由 `music-app` 从已注册的 `SourceFactory::extensions` 汇总，分别注入
   `FsWalker` 与 `ThreadedScanner`；`music-core` 不认识任何具体格式，默认 MP3 仅为
   保持 core 单测独立。

### 3.6 持久化

```rust
pub trait LibraryRepo: Send + Sync {
    fn load(&self) -> Result<LibraryFile, RepoError>;
    fn save(&self, data: &LibraryFile) -> Result<(), RepoError>;
}
pub trait StateRepo: Send + Sync {
    fn load(&self) -> Result<StateFile, RepoError>;
    fn save(&self, data: &StateFile) -> Result<(), RepoError>;
}
```

两个 trait 分开：库是“变更驱动”，状态是“退出/节流驱动”，不能共用一次写。

## 4. 数据模型

### 4.1 标识

```rust
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TrackId(pub String);   // 规范化键，见 decisions §4.1

#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct FolderId(pub String);
```

`Track.path` 保存**原始绝对路径**（用于打开），`TrackId` 只用于索引。二者不可混用。

### 4.2 曲目与曲库

```rust
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackProblem { Missing, DecodeFailed, MetaUnreadable, PermissionDenied }

pub struct Track {
    pub id: TrackId,
    pub path: String,          // 原始绝对路径
    pub title: String,
    pub artist: String,        // 空 → 显示“未知艺术家”
    pub album: String,
    pub duration_ms: Option<u64>,
    pub size_bytes: Option<u64>, // 扫描时读取；旧 library.json 缺该键为 None
    pub problem: Option<TrackProblem>,
    pub added_seq: u64,        // 入库序号，仅用于“最近添加”与稳定排序
}

pub struct Folder {
    pub id: FolderId,
    pub path: String,
    pub unavailable: bool,     // 根不存在/无权限；不清空其曲目的 problem
}

pub struct Library {
    pub folders: Vec<Folder>,
    pub tracks: BTreeMap<TrackId, Track>, // 按 id 有序，天然满足“唯一 + 升序”
    pub favorites: Vec<TrackId>,          // 最近收藏在前
    pub next_seq: u64,                    // added_seq 的分配器
}
// 落盘用 `LibraryFile { tracks: Vec<Track> }`（按 id 升序）作为序列化契约，
// 运行时用 BTreeMap；两者用 From 互转。
```

不变量：
1. `tracks` 的 key 唯一且有序（BTreeMap 保证），落盘时导出为升序 `Vec`。
2. `favorites ⊆ tracks`，顺序 = 收藏时间倒序。
3. `problem == Missing` 只由“扫描成功后的差集”设置；`DecodeFailed` 只在播放失败时设置；两者互不覆盖。
4. 移除文件夹后，仅当曲目不在任何剩余文件夹的路径前缀下时才删除。

### 4.3 队列

```rust
pub struct Queue {
    items: Vec<TrackId>,
    current: Option<usize>,
    repeat: RepeatMode,          // Off | All | One
    shuffle: bool,
    bag: VecDeque<TrackId>,      // 本轮尚未播放的随机顺序（存 id，不存索引）
    played: HashSet<TrackId>,    // 本轮已播放
}
```

不变量（proptest 守）：
1. `current = Some(i) => i < items.len()`。
2. `items` 无重复；重复 `push` 只移动位置。
3. `bag ∪ played ⊆ items`，`bag ∩ played = ∅`，`bag` 内无重复。
4. 任何 `items` 变更（替换/删除/重排）只从 `bag`/`played` 移除已不存在的 id，**不重洗**。
5. `bag` 空且 `repeat != Off` 时，用 `items - played` 重填；若 `played` 已覆盖全部，清空 `played` 后重填。

### 4.4 播放状态

```rust
pub enum PlaybackState { Idle, Loading, Playing, Paused, Error }

pub struct PlayerState {
    pub queue: Vec<TrackId>,
    pub current: Option<usize>,
    pub repeat: RepeatMode,
    pub shuffle: bool,
    pub volume: u8,       // 0..=100
    pub muted: bool,
    pub position_ms: u64, // 恢复时强制 0
}
```

## 5. 消息枚举（冻结）

```rust
pub enum Command {
    SetQueue { items: Vec<TrackId>, start: usize },
    Play, Pause, Toggle, Stop,
    Next, Prev,
    Seek(Duration),
    SetVolume(u8), ToggleMute,
    SetRepeat(RepeatMode), SetShuffle(bool),
    DeleteTrack { id: TrackId },
    UpdateTrackTags { id: TrackId, title: String, artist: String },
    QueueMove { from: usize, to: usize },
    QueueRemove { index: usize },
    ImportFolders(Vec<PathBuf>),
    RemoveFolder(FolderId),
    RescanAll,
    CleanMissing,
    Shutdown,
}

pub enum PlaybackEvent {
    State(PlaybackState),
    VolumeChanged { volume: u8, muted: bool },
    ModeChanged { repeat: RepeatMode, shuffle: bool },
    TrackChanged { id: TrackId, index: usize },
    Position { position_ms: u64, duration_ms: Option<u64> },
    TrackFailed { id: TrackId, problem: TrackProblem },
    Audio(AudioEvent),
    TrackDeleted { id: TrackId },
    TrackTagsReady { id: TrackId, title: String, artist: String },
    QueueChanged { len: usize, current: Option<usize> },
}

pub enum SaveRequest { Library, State, Both }
```

`Position` 不走通道：播放线程写 `Arc<AtomicU64>`，UI 每帧读；其余事件走 `bounded(256)`，`send` 阻塞由 UI 保证每帧排空。

`DeleteTrack` 与 `UpdateTrackTags` 都遵循“先关解码器、再 ack”的握手机制：当前曲目持有文件句柄，而 ID3 标签长度变化会让 `id3` 原地平移音频数据、ASF 重写会替换文件；不先 `Transport::close()` 就写会产生半截文件。`UpdateTrackTags` 不改变队列/当前项，只把状态置回 `Idle`，因此保存后按 `Play` 会重新打开同一首。

## 6. 播放语义

### 6.1 状态迁移

```
Idle --SetQueue/Play--> Loading --open ok--> Playing
Loading --open err--> Error(跳下一首) 
Playing <-> Paused
Playing --Eof(repeat=One)--> seek(0) 继续 Playing
Playing --Eof(repeat=All)--> 下一首
Playing --Eof(repeat=Off, 末项)--> Idle(position=0)
任意 --Shutdown--> Idle -> 线程退出
```

### 6.2 prev / next 矩阵

| 操作 | 条件 | 行为 |
|---|---|---|
| `Prev` | `position > 3s` | seek(0)，保持 Playing |
| `Prev` | 否则，有前一项 | 前一项，从头播放 |
| `Prev` | 否则（首项） | seek(0)，保持当前状态 |
| `Next` | 非末项 | 下一项 |
| `Next` | 末项 + `Off` | 停止（Idle，进度 0） |
| `Next` | 末项 + `All` | 回到第 0 项 |
| `Next` | 末项 + `One` | 前进到下一项（手动优先，不回绕） |
| `Eof` | `One` | `seek(0)` 重播，不重开文件 |
| `Eof` | `All` | 下一项；末项回绕 0 |
| `Eof` | `Off` | Idle |
| 随机 | `shuffle=true` | `Next`/`Eof` 从 `bag` 取；`Prev` 仍按 `items` 顺序 |

`volume_to_gain(v) = (v / 100.0).powf(2.5)`；`muted` 时 gain = 0，`volume` 保留。

### 6.3 失败处理

- `open` 失败 → `TrackFailed{problem: DecodeFailed}` → 自动跳下一首；连续 3 次失败 → `State(Error)` 并停止。
- 播放中解码失败 → 同上。
- `AudioEvent::DeviceInvalidated` → `State(Paused)`，位置保留，提示“音频设备已断开”；不自动恢复。
- `AudioEvent::Underrun` → 记 debug 日志，不改变状态（不跳歌）。

## 7. 线程与关停

```
UI(主线程) ──Command──► 播放线程(PlayerCore + Transport)
   ▲                        │  submit/position
   │  PlaybackEvent         ▼
   └──────────────────── 输出线程(IAudioSink 内部, WASAPI 事件循环)

UI ──ScanMsg──► 扫描线程池(4 workers, DirWalker + MetadataReader)
UI ──SaveRequest──► 持久化线程(防抖, Library/State 两个文件)
```

| 通道 | 容量 | 策略 |
|---|---|---|
| `Command` | unbounded | 播放线程每轮 `try_recv` 排空；连续 `Seek` 只保留最后一个，但遇到非 Seek 命令必须保持顺序 |
| `PlaybackEvent` | `bounded(256)` | UI 每帧排空；`TrackFailed`、`TrackDeleted` 等关键事件不允许丢 |
| `Position` | `Arc<AtomicU64>` | 覆盖写，无通道 |
| `ScanMsg` | `bounded(512)` | 扫描线程 `send` 阻塞；UI 每帧最多消费 1 批（200 条） |
| `SaveRequest` | `bounded(64)` | UI `try_send`；满则合并为 `Both` |

**关停协议（必须逐字实现）**：

1. 窗口 `CloseRequested` → 停止接收输入 → 发 `Command::Shutdown`（非阻塞）。
2. UI 线程**同步**执行最后一次 `SaveRequest::Both` 落盘（此时允许阻塞，稳态规则不再适用）。
3. 播放线程收到 `Shutdown`：置 `cancelled` → 调 `transport.flush()` 丢弃缓冲 → `sink.stop()` → 退出循环。
4. UI 用 `join` 等待播放线程 ≤ 1 s；超时则记 `shutdown timeout` 并 `std::process::exit(0)`。
5. 扫描线程：`cancel()` 所有句柄，join ≤ 500 ms，超时同样放弃。
6. 持久化线程：flush 队列后 join ≤ 1 s。

单测：`shutdown_while_buffer_full_terminates_within_1s`（用 `FakeTransport` 构造满缓冲）。

## 8. 内存预算

口径：`PROCESS_MEMORY_COUNTERS_EX2.PrivateWorkingSetSize`（与任务管理器“内存(专用工作集)”同源）。

| 项 | 值 | 来源 |
|---|---|---|
| egui 0.37 完整探查程序（1143×797、5000 行、约 200 个汉字字形、含 2 MB 字体图集） | **43.7 MB** | 实测 2026-11-30 |
| 同一进程的提交量 / 总工作集 | 60.4 / 88.7 MB | 实测，**不是**门禁口径 |
| 4050 首曲库 + 4050 队列（活堆） | **+3.32 MB** | 实测 2026-12 |
| 4049 首、900×600 逻辑 @125%、无扫描 | **51.80 MB** | 实测 2026-12 |
| 4049 首、720×480 逻辑 @125%、无扫描 | **50.18 MB** | 实测 2026-12 |
| 4050 首、1763×1069、96 DPI（早前探针） | **63.18 MB** | 实测 2026-12 |
| 真实运行实例（4050 首、1763×1069、200% DPI） | **78.5 MB** | 实测 2026-12 |
| 字体图集（全库 2654 个汉字 × 3 字号） | 8 / 16 / **32 MB** @ 100%/125%/200% | 实测；T25 上限 4 MiB |
| 音频块 + 队列（约 460 ms） | +0.2 MB | 计算 |
| 保存瞬态（tmp + 旧 + bak） | +4.5 MB | 估算 |
| **稳态合计（720×480 目标）** | **重测中** | 门禁 50 MB |
| **峰值** | 待测（真实会话曾见 457.9 MB，未复现） | 门禁 80 MB |

结论：50 MB 在 200% DPI 下仍然偏紧。S1（T25，图集上限 4 MiB）与 S2（P25，默认 720×480）预计把 78.5 MB 降到 **约 65 MB**；要压到 50 MB，需要更小的窗口或换渲染栈。另一个必须知道的事实：`memory-log.md` 2026-11-30 的 46.77–48.52 MB 行由 `tools/mem-baseline.ps1` 产生，而该脚本只建**空**数据目录、并未种入 5000 首，这些行没有种入曲库的证据，不能当作 4050 首的结论。估算不进入合计。

## 9. 持久化

### 9.1 文件

```
<data_dir>/library.json      LibraryFile
<data_dir>/library.json.bak  上一次成功的副本
<data_dir>/state.json        StateFile
<data_dir>/state.json.bak
<data_dir>/instance.json     单实例激活信息（非持久语义）
<data_dir>/music-rust.log(.1)
```

```jsonc
// library.json —— version 1
{
  "version": 1,
  "folders": [{ "id": "d:\\music", "path": "D:\\Music", "unavailable": false }],
  "tracks": [{
    "id": "d:\\music\\a.mp3", "path": "D:\\Music\\a.mp3",
    "title": "晴天", "artist": "周杰伦", "album": "叶惠美",
    "duration_ms": 269000, "size_bytes": 4218472, "problem": null, "added_seq": 17
  }],
  "favorites": ["d:\\music\\a.mp3"]
}

// state.json —— version 1
{
  "version": 1, "queue": ["d:\\music\\a.mp3"], "current": 0,
  "repeat": "all", "shuffle": false,
  "history": ["d:\\music\\a.mp3", "d:\\music\\b.mp3"],
  "volume": 72, "muted": false,
  "position_ms": 0, "sort_key": "title", "sort_dir": "asc",
  "window": { "x": 200, "y": 160, "w": 900, "h": 600, "dpi": 96 },
  "maximized": false
}
```

`history`（P22）最近播放的 `TrackId`，最近在前、去重、最多 200 条；字段带 `#[serde(default)]`，旧文件缺这个键照样能读。加载时与队列同一套 sanitize：不在 `library.json` 里的 id 被丢弃（P20 思路），所以删歌/移除文件夹后不会留下死行。

`size_bytes`（P24）同样带 `#[serde(default)]`：旧 `library.json` 缺这个键时读成 `None`，下一次成功扫描补上；扫描成功后写入真实字节数。

序列化约定：`TrackId`/`FolderId` 用 `#[serde(transparent)]`；`Option` 为 `null` 而非缺字段；`RepeatMode` `#[serde(rename_all = "lowercase")]`；`sort_dir` 为 `"asc"|"desc"`。

### 9.2 原子写（逐字实现）

```
save(path, bytes):
  1. 写 path.tmp：BufWriter → flush → File::sync_all() → drop
  2. 若 path 存在：
       ReplaceFileW(lpReplacedFileName = path,
                    lpReplacementFileName = path.tmp,
                    lpBackupFileName = path.bak,
                    REPLACEFILE_IGNORE_MERGE_ERRORS, null, null)
       （语义：tmp 成为新的 path，旧的 path 被移到 .bak；注意参数顺序，写成
         ReplaceFileW(path, bak) 是错的——那会把 bak 当成新文件）
  3. 若 path 不存在：
       MoveFileExW(path.tmp, path, MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)
  4. 错误 5/32（拒绝访问/共享冲突）→ 20/40/80 ms 退避重试 3 次；
     仍失败 → 删除 tmp 并返回 RepoError::Write
  5. 成功返回
```

（`ReplaceFileW`/`MoveFileExW` 在 `music-platform` 的 `fs_atomic` 中，core 通过 `AtomicWriter` trait 注入，便于 100% 覆盖失败分支。）

损坏恢复：`load` 解析失败 → 尝试 `.bak`；两者都失败 → 把坏文件重命名为 `library.corrupt-YYYYMMDD-HHMMSS.json`（只保留最近 3 个），以空库启动并提示。

版本：`version > 1` → `RepoError::VersionUnsupported`，进入只读模式，不覆盖文件。

## 10. Windows 集成

### 10.1 启动顺序

```
1. 解析 data_dir（T19），失败 → 只读模式
2. 初始化日志、安装 panic hook（写日志，GUI 进程没有 stderr）
3. 读 state.json → 读 MUSIC_WINDOW_POS（覆盖位置，物理像素）→ 归一化（P13.2）
4. 单实例检查（T18）；已有实例 → 激活并退出
5. 同步读 library.json / state.json，建 PlayerCore、持久化线程，
   起播放线程与扫描线程（实测 5000 首 < 300 ms，不牺牲首帧）
6. 创建 viewport（with_position / with_inner_size，逻辑 pt = 物理 / scale）
7. 首帧后开始扫描（记住的文件夹）并每 2 s 落一次 UI 状态
```

**COM 亲和性**：播放线程的 `Transport`（WASAPI sink）必须在线程内构造。
WASAPI 初始化把线程设为 MTA，而 winit 的拖放要 `OleInitialize`（STA）；
若在 UI 线程建 sink，窗口创建时直接 panic：`OleInitialize failed:
RPC_E_CHANGED_MODE`（T09 实测）。因此 `playback_thread::spawn` 接收的是
`FnOnce() -> Box<dyn Transport>` 工厂，而不是已构造好的 transport。

### 10.2 窗口

- 深色标题栏：`DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE=20, &1, 4)`；`WM_SETTINGCHANGE` 时重设。
- 图标：`crates/music-app/assets/icon.ico` 是 16–256 px 的多尺寸 ICO；`app.rc` 在构建期由 `embed-resource` 通过 `llvm-rc` 把它写入 PE 的 `RT_GROUP_ICON`/`RT_ICON`。不要省略 exe 资源：任务栏固定项、快捷方式，以及任务栏在拿不到窗口大图标时都会回退到 exe 图标，缺资源就会显示 Windows 默认空白图标。运行时窗口创建前用 `ViewportBuilder::with_icon` 提供 RGBA，首帧拿到 HWND 后再用 `WM_SETICON` 显式补设大/小图标与类图标；不能只依赖 eframe 的运行时补设，它使用 `GetActiveWindow()`，窗口因焦点窃取防护或自动化而未激活时不会补上任务栏大图标。eframe 首帧的根窗口仍是隐藏的，`install_window` 必须枚举隐藏窗口并在显示前设置图标；否则 `WM_SETICON` 会晚于任务栏按钮创建，按钮可能一直保留默认大图标。
- `AppUserModelID`：`SetCurrentProcessExplicitAppUserModelID("music-rust")`，保证任务栏分组独立。
- 窗口标题：`迷你音乐`（`music_app::APP_NAME`）；标题栏/任务栏/Alt-Tab 都读它。`music-rust` 只保留为项目与系统身份（exe、数据目录、互斥体、AppUserModelID，见 P27）。
- 定位文件：`reveal_in_explorer` 走 `ILCreateFromPathW` → `SHOpenFolderAndSelectItems` → `ILFree`；COM 用 `com::ComApartment` 初始化（与文件夹选择器共用同一守卫），不拼命令行、不 spawn `explorer.exe`。
- DPI 感知必须早于枚举：`main` 第一件事是 `SetProcessDpiAwarenessContext(PER_MONITOR_AWARE_V2)`。winit 只在 `EventLoop::new`（即 `eframe::run_native` 内部）才设置感知，晚于 `restore_rect`；不感知时 `EnumDisplayMonitors`/`GetDpiForMonitor` 把每台显示器都报成 96 DPI 并返回虚拟化坐标（本机 1000×700@120 曾被还原成 800×560，2026-12-01 实测）。
- 单位换算式：物理矩形 + 目标显示器 DPI → 逻辑 pt 用 `rect_to_points`（`restore_rect` 已按目标 DPI 缩放矩形）；`with_min_inner_size` 用 720×480 **逻辑 pt**，物理最小值由 `min_window_size(dpi)` 给出。
- 几何采样：**每帧** `GetWindowPlacement` + `GetDpiForWindow`（最大化/最小化时取 `rcNormalPosition`，空矩形丢弃），把 x/y/w/h/dpi/maximized 变化去抖 2 s 推给 backend，退出前强制采样并同步泵一次 backend。只在启动时读一次会让跨屏拖拽的位置、尺寸、DPI 全部丢失，下次启动回到旧屏幕旧尺寸。
- 关闭收尾：关闭帧先 `sync_window` + 强制 `UiState`，再发 `Shutdown`，随后同步调用 `App::pump_backend_for_shutdown()`。backend 的 `host_rx` 只在 UI 帧的 `drain_events` 里轮询；close 帧 `return` 后没有 UI 帧，若不显式泵，`UiState`/`Shutdown` 永远不被处理，`state.json` 会停在上一次 2 s 去抖的旧值（2026-12-08 实测“调整尺寸后立即关闭”保存旧尺寸）。
- 恢复尺寸：可见窗口不按工作区截断，只保留 16384 物理像素的安全上限；只有可见面积 <30% 或标题栏不可见、需要强制居中时，才把尺寸收进工作区。2026-12-08 在 192 DPI 副屏上实测：用户保存的 `2773×1532` 曾被工作区上限 `2560×1504` 缩小，表现就是“副屏调整大小后下次启动不对”。
- 启动二次落位：`place_window(saved)` 后必须读回实际矩形；winit 对 `WM_DPICHANGED` 采用保持**逻辑尺寸**的建议矩形，会把物理像素的 `1600×1000` 在 192 DPI 副屏上放大成 `2557×1596`。实际值不等于保存值就立刻再用保存的物理矩形落一次（P13.5）。主屏没有 DPI 变化，所以这个 bug 只在副屏出现。
- 混合 DPI 拖动：winit 0.30 在 `WM_DPICHANGED` 里不用 `lParam` 的建议矩形，而是自己算尺寸再用 `MonitorFromWindow` + 1px nudge 把窗口推向它认定的显示器；跨 125%/200% 边界时这会留下骑跨边界的窗口并反复触发缩放（winit #4600/#4573/#4041）。`install_dpi_drag_fix` 子类化 wndproc：拖动期间（`WM_ENTERSIZEMOVE`..`WM_EXITSIZEMOVE`）把窗口摆回建议矩形，非拖动路径一律转发（decisions P13.3）。
- 位置自检：创建后 `GetWindowRect`，若矩形与任何显示器工作区无交集 → 回退 720×480 居中（`MUSIC_WINDOW_POS` 存在时改为按 env 覆盖后重新自检一次）。

### 10.3 拖放

`music-app/src/drop.rs`：

```rust
pub trait DropPort { fn drain(&mut self) -> Vec<PathBuf>; }
pub struct EguiDrop<'a>(pub &'a egui::Context);
impl DropPort for EguiDrop<'_> {
    fn drain(&mut self) -> Vec<PathBuf> {
        // egui 0.37: Vec<Arc<dyn DroppedFile>>，路径是方法而非字段
        self.0.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        })
    }
}
```

规则：只保留 `is_dir()`；多个目录按序入队；已在库中的目录忽略并提示；非目录静默丢弃。

### 10.4 单实例

```
互斥体：CreateMutexW("Local\\music-rust-" + sha1(data_dir)[..16])
        已存在 → 读 data/instance.json → SetEvent(Local\music-rust-<hash>-activate)
                并 PostMessageW(hwnd, WM_APP_ACTIVATE)（仅兼容回退）
        读不到/超时 → 100 ms × 10 重试 → 仍失败则正常启动（不静默退出）
第一实例：窗口创建后原子写 instance.json {pid, hwnd, started_at}；退出时删除
启动等待命名事件的线程（E2E 模式不安装，避免自动化抢焦点）
收到事件：SetForegroundWindow；失败则 FlashWindowEx(FLASHW_ALL, 3)
CreateMutex 失败（非 ERROR_ALREADY_EXISTS）→ 记日志，按未启用单实例继续
```

### 10.5 测试与调试钩子（唯一允许的测试专用行为）

| 环境变量 | 作用 |
|---|---|
| `MUSIC_DATA_DIR` | 覆盖数据目录（相对 → 相对 exe） |
| `MUSIC_AUDIO=null` | 使用 `NullAudioSink`（不打开设备） |
| `MUSIC_WINDOW_POS=x,y` | 物理像素覆盖窗口位置 |
| `MUSIC_NO_SINGLE_INSTANCE=1` | 仅当 `MUSIC_DATA_DIR` 指向 tempdir 时生效 |
| `MUSIC_E2E_DUMP=<path>` | 每 100 ms 原子写 `E2eSnapshot` |
| `MUSIC_LOG=debug` | 日志级别 |

`E2eSnapshot`：

```rust
#[derive(Serialize)]
pub struct E2eSnapshot {
    pub pid: u32,
    pub state: PlaybackState,
    pub position_ms: u64,
    pub duration_ms: Option<u64>,
    pub volume: u8,
    pub muted: bool,
    pub view: ViewKind,             // All | Favorites | History | Queue
    pub row_count: usize,
    pub rows: Vec<RowView>,         // 前 200 行
    pub scan: ScanProgress,         // scanning, done, total, failed_folders
    pub last_scan_ms: Option<u64>,  // 最近一次扫描的墙钟耗时
    pub window_rect: [i32; 4],      // 物理像素 [left, top, right, bottom]
    pub data_dir: String,
    pub queue: Vec<TrackId>,
    pub current: Option<usize>,
    pub message: Option<String>,    // 状态栏当前文案，便于断言提示
}
```

`RowView { title, artist, duration_text, missing, problem, favorite, selected }`。快照写入用与数据文件相同的原子写。`window_rect` 由 `GetWindowRect` 读回，E2E 断言 `right <= 0`（`AGENTS.md` 规则 1）。

## 11. 新增一种格式

v1 内置 MP3（`mp3.rs`）、WAV（`wav.rs`）与 WMA（`music-platform/wma.rs`）。
MP3/WAV 共用 `music-codec/src/symphonia_source.rs`：probe → 解码包 → 交错 f32 → 精确
seek 只写一遍，格式模块只负责扩展名门禁、probe hint 和容器特有的元数据。WMA 因为
symphonia 没有解码器，改由 Media Foundation 输出 16-bit PCM，再在 `WmaSource` 里转 f32；
元数据仍在 codec 的 `asf.rs`，扫描线程不需要 COM。

1. `music-codec` 新增 `SourceFactory`；symphonia 支持的容器直接
   `SymphoniaSource::open(path, "<ext>", false)`，不支持的自己实现 `AudioSource`。
2. 元数据：实现 `MetadataReader`，并在 `AudioTags` 里加一个分派分支；无标签返回
   `NoTag`，有时长就返回 `TrackMeta.duration`。文本值一律经 `text` 模块（原始字节走
   `decode`，ID3 已按 Latin-1 解出的值走 `repair_latin1`），不要自己调
   `from_utf8_lossy`。平台解码器（如 WMA 的 Media Foundation）放在 `music-platform`，
   元数据仍放 `music-codec`，避免扫描线程被 COM 绑架。
3. 标签写入：在 `music-codec` 实现 `TagWriter`（或给现有容器补分支），
   `music-app/src/wiring.rs` 把 `Arc<dyn TagWriter>` 注入 `LiveBackend`；WAV/WMA 的
   重写必须写同目录临时文件再 `rename`，失败时删除临时文件。
4. `music-app/src/wiring.rs` 的 `factories` 列表注册；`extensions` 自动从各工厂汇总，
   同时下发给 `FsWalker` 与 `ThreadedScanner`，所以扫描不必再改。
5. 测试：容器解析/时长/seek/截断 + 标签往返（含保留其他字段、坏文件不落盘）+
   扫描注册 + 一条进程级 E2E（扫描→播放→时长落盘）。

`music-core`、`ui/`、队列、收藏、持久化零改动。集成测试用 `FakeSource`（正弦波）证明：
未注册扩展名 → `UnsupportedFormat`；注册后 → 可播放、可 seek。

## 12. 在线歌曲识别（P26）

```
ui/table.rs
  └─ TableAction::Identify(index)
      └─ App::apply_table_action
          ├─ UiState::identifying = Some(TrackId)
          ├─ UiRequest::IdentifySong { id, path }
          └─ Host::start_identification
              └─ 短期线程：AhaClient::identify(path)
                  ├─ music-platform::HttpClient（WinHTTP，流式 multipart）
                  └─ POST https://aha-music.com/identify
                      fields: sample=<audio bytes>, marker="<8 spaces>"
              └─ bounded(1) → Host::poll_identification（100 ms）
                  └─ App::finish_identification
                      └─ 入队 Command::UpdateTrackTags
                          └─ 同帧 dispatch/route（复用 P23 握手）
```

- `music-app/src/song_id.rs` 定义 `IdentifiedSong { title, artist }`、`SongIdError` 与 `AhaClient`；只依赖 `serde_json` 和 `music-platform` 的 HTTP 封装。
- `music-platform/src/http.rs` 是唯一的 WinHTTP FFI 边界；`music-app` 保持 `#![deny(unsafe_code)]`。
- quick 路径无需 cookie、CSRF、Authorization 或轮询；不实现 full-scan。
- 上传限额 99 MiB，响应上限 8 MiB；文件以 64 KiB 块流式发送，不把整首歌曲读入内存。
- 任一失败都保留原标签；成功写回仍由 `UpdateTrackTags` → `TrackTagsReady` → `TagWriter` 的现有链路完成。
