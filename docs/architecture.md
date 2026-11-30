# 架构设计（music-rust）

配套文档：`decisions.md`（为什么这么定）、`ui.md`（界面规格）、`testing.md`（怎么验）。

## 1. Crate 划分与依赖方向

```
            ┌────────────────┐
            │   music-app    │  egui/eframe、装配、单实例、窗口生命周期
            └───┬────┬───┬───┘
                │    │   │
     ┌──────────┘    │   └───────────┐
     ▼               ▼               ▼
┌─────────┐   ┌────────────┐   ┌────────────┐
│music-   │   │ music-codec│   │ music-audio│
│core     │◄──│ (symphonia)│   │  (WASAPI)  │
└─────────┘   └────────────┘   └────────────┘
     ▲               │               │
     └───────────────┴───────────────┘
        三者只依赖 music-core 的 trait
```

硬规则（用 `cargo-deny`/CI 检查依赖图强制执行）：

- `music-core` 的依赖里**不允许**出现 `egui`、`eframe`、`windows`、`symphonia`、`cpal`。
  它只依赖 `serde`、`thiserror`、`walkdir`、`crossbeam-channel`、`tracing`。
- `music-codec` / `music-audio` 只实现 core 的 trait，不反向依赖 UI。
- `music-app` 是唯一知道窗口、DPI、单实例、路径解析的 crate。

## 2. music-core 模块

| 模块 | 职责 | 100% 覆盖白名单 |
|---|---|---|
| `model.rs` | `TrackId` / `Track` / `Folder` / `Queue` / `RepeatMode` 值类型与不变量 | 是 |
| `library.rs` | 曲库聚合：加/删文件夹、应用扫描结果、缺失标记、清理失效项、收藏增删 | 是 |
| `queue.rs` | 播放队列状态机：替换、追加、移除、拖拽重排、上一首/下一首、随机袋、循环模式 | 是 |
| `scan.rs` | 目录遍历 + 元数据解析编排（并发度、分批回传、错误收集），`MetadataReader` 注入 | 是 |
| `repo.rs` | `Repository` trait、JSON 实现、原子写、版本迁移、`.bak` 回退 | 是 |
| `playback.rs` | 播放控制器：命令/事件、状态机、位置时钟、切歌与跳过策略 | 是 |
| `ports.rs` | `AudioSource` / `SourceFactory` / `AudioSink` / `Clock` 等 trait 定义 | 是 |
| `error.rs` | 分层错误类型 | 否（纯数据） |

## 3. 核心 trait（端口）

```rust
pub struct SourceSpec { pub sample_rate: u32, pub channels: u16, pub duration: Option<Duration> }
pub enum ChunkStatus { Data, Eof }

/// 一个已打开的音频流。格式无关，MP3 只是它的第一个实现。
pub trait AudioSource: Send {
    fn spec(&self) -> SourceSpec;
    fn seek(&mut self, to: Duration) -> Result<(), DecodeError>;
    /// 追加写入 out（f32 交错采样），返回是否还有数据。
    fn next_chunk(&mut self, out: &mut Vec<f32>) -> Result<ChunkStatus, DecodeError>;
}

/// 按扩展名注册的工厂：新增一种格式 = 新增一个实现 + 一行注册。
pub trait SourceFactory: Send + Sync {
    fn extensions(&self) -> &'static [&'static str];
    fn open(&self, path: &Path) -> Result<Box<dyn AudioSource>, DecodeError>;
}

/// 音频输出。生产实现是 WASAPI 共享模式，测试实现是 NullAudioSink。
pub trait AudioSink: Send {
    fn start(&mut self, spec: SourceSpec, rx: AudioReceiver) -> Result<(), AudioError>;
    fn pause(&mut self) -> Result<(), AudioError>;
    fn resume(&mut self) -> Result<(), AudioError>;
    fn set_volume(&mut self, volume: u8);           // 0..=100
    fn stop(&mut self) -> Result<(), AudioError>;
}

/// 持久化。JSON 换 SQLite 时只替换实现，上层零改动。
pub trait Repository: Send + Sync {
    fn load(&self) -> Result<Persisted, RepoError>;
    fn save(&self, data: &Persisted) -> Result<(), RepoError>;
}

/// 元数据解析，注入以便测试伪造坏文件/慢文件。
pub trait MetadataReader: Send + Sync {
    fn read(&self, path: &Path) -> Result<TrackMeta, MetaError>;
}

/// 时间源，让“播放 3 秒后上一首回开头”这类规则可确定性测试。
pub trait Clock: Send + Sync { fn now(&self) -> Duration; }
```

## 4. 数据模型

```rust
pub struct TrackId(String);                 // 规范化绝对路径，见 decisions P16

pub struct Track {
    pub id: TrackId,
    pub path: PathBuf,                      // 原始路径，仅用于显示与打开
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration: Option<Duration>,
    pub missing: bool,                      // P11：扫描不到时置位，不删除
}

pub struct Library {
    folders: Vec<Folder>,                   // 用户添加的文件夹（含扫描状态）
    tracks: Vec<Track>,
    index: HashMap<TrackId, usize>,
    favorites: BTreeSet<TrackId>,           // 收藏是独立集合，指向上面的曲目
}

pub struct Queue {
    items: Vec<TrackId>,
    current: Option<usize>,
    repeat: RepeatMode,                     // Off / All / One
    shuffle: bool,
    shuffle_bag: Vec<usize>,                // 随机袋，播完一轮才重洗
}
```

不变量（用 proptest 守）：

1. `queue.current` 为 `Some(i)` 时必有 `i < items.len()`。
2. `items` 里不允许出现重复 `TrackId`；重复添加只移动位置，不新增条目。
3. `favorites ⊆ tracks`（曲目被移除文件夹时同步移除收藏，见 P12）。
4. 随机袋长度恒等于 `items.len()`，且在本轮内不重复。

## 5. 播放状态机

```
Idle ──Load──► Loading ──ok──► Playing ⇄ Paused
                 │                │
                 └─err─► Error    ├─Eof─► (repeat? 下一首 : Ended→Idle)
                                  └─Stop─► Idle
```

- `Playing → Paused` 只暂停输出线程，解码线程阻塞在环形缓冲上，不做重解码。
- 切歌 = `Stop` 当前源 → 打开新源 → 清空环形缓冲 → `seek(0)` → `Play`。
- 播放失败（坏文件/无法解码）：标记该曲 `missing=false, error`，**自动跳下一首**，状态栏提示一次；连续 3 首失败则停止并提示，避免死循环。
- 位置来源：已写入输出设备的帧数（`frames_written / sample_rate`），不是墙上时钟，避免暂停/seek 后漂移。

## 6. 线程与通道

```
┌────────────┐  Command   ┌──────────────────┐  AudioChunk  ┌────────────┐
│  UI 线程    │───────────►│ 播放控制线程      │─────────────►│ 输出线程   │
│ (eframe)    │◄───────────│ 解码 + 状态机     │  环形缓冲     │ (WASAPI)   │
└─────┬──────┘   Event    └──────────────────┘              └────────────┘
      │
      │ ScanBatch / ScanDone
      ▼
┌────────────────┐
│ 扫描线程池 (4)  │  walkdir + MetadataReader
└────────────────┘
```

| 通道 | 类型 | 背压策略 |
|---|---|---|
| UI → 播放控制 | `crossbeam_channel::Sender<Command>` | 无界（命令短小），合并连续 Seek |
| 播放控制 → UI | `Sender<PlaybackEvent>` | 有界 256；`Position` 事件 200 ms 节流，拥塞时丢弃旧位置事件 |
| 播放控制 → 输出 | 环形缓冲（500 ms）+ 事件句柄 | 满则解码线程阻塞等待；空则输出静音并上报 underrun |
| 扫描 → UI | `Sender<ScanMsg>` | 每 200 条一批，UI 每帧最多消费一批，避免一次插入 5000 行卡帧 |

UI 线程每帧做的事固定为：`drain(events)` → 更新视图模型 → `egui::Context::run`。不做 IO、不做解码、不 join 线程。

## 7. 内存预算拆账

| 项 | 估算 | 依据 |
|---|---|---|
| egui/glow 空窗口 | 30.5 MB | 实测 |
| 字体图集 + CJK 字形 + 5000 行文本布局 | +3.4 MB | 实测 33.9 MB |
| 曲库模型（5000 条 Track 字符串） | +1.5 MB | 每条约 300 B |
| 解码器状态（symphonia）+ 环形缓冲 | +1.2 MB | 0.18 MB 缓冲 + 解析器 |
| 保存时 serde 序列化峰值 | +2.5 MB | 1–2 MB JSON |
| 杂项（通道、日志、状态） | +1.5 MB | —— |
| **稳态合计** | **≈ 40 MB** | 门禁 50 MB |
| **峰值（扫描 + 保存 + 滚动）** | **≈ 48 MB** | 门禁 80 MB |

任何新增依赖必须在这里加一行，并说明它占多少；没有数字的依赖不进主干。

## 8. 磁盘布局与持久化

```
music-rust.exe
data/
  library.json        曲库 + 收藏
  library.json.bak    上一次成功写入的副本
  state.json          队列 / 音量 / 窗口
  music-rust.log      滚动日志，≤ 2 MB
```

`library.json`（版本 1）：

```json
{
  "version": 1,
  "folders": ["D:\\Music"],
  "tracks": [
    { "id": "d:\\music\\a.mp3", "path": "D:\\Music\\a.mp3",
      "title": "晴天", "artist": "周杰伦", "album": "叶惠美",
      "duration_ms": 269000, "missing": false }
  ],
  "favorites": ["d:\\music\\a.mp3"]
}
```

`state.json`（版本 1）：

```json
{ "version": 1, "queue": ["d:\\music\\a.mp3"], "current": 0,
  "repeat": "all", "shuffle": false, "volume": 72,
  "window": { "x": 200, "y": 160, "w": 900, "h": 600 } }
```

写入规则：先写 `*.tmp` → `fsync` → `rename` 覆盖 → 旧的转 `.bak`；启动解析失败时尝试 `.bak`，再失败则重命名坏文件为 `library.corrupt-<ts>.json` 并以空库启动，状态栏提示。退出、关闭窗口、切歌失败、收藏变更后 500 ms 内触发一次落盘。

## 9. 单实例与窗口

- 启动先 `CreateMutexW("Global\\music-rust-single")`；已存在则向窗口发 `WM_COPYDATA`/注册消息把已有实例提到前台，然后退出。
- 窗口位置从 `state.json` 读；若坐标落在任何显示器之外（拔了副屏），居中到主屏。
- 测试/CI 可被环境变量覆盖：`MUSIC_DATA_DIR`、`MUSIC_AUDIO=null`、`MUSIC_WINDOW_POS=-3000,0`、`MUSIC_NO_SINGLE_INSTANCE=1`。这些开关只影响装配，不影响业务逻辑。

## 10. 新增一种格式的步骤（验收“接口预留”是否成立）

1. 在 `music-codec` 里实现 `AudioSource`（例如 `FlacSource`）。
2. 在 `SourceFactory::extensions` 里加上 `"flac"`。
3. `music-app` 装配处把新工厂注册进 `Vec<Box<dyn SourceFactory>>`。
4. 加一组解码一致性测试（同一段音频 PCM 哈希）。

除此之外 `music-core`、`music-app` 的 UI 层、队列、收藏、持久化**一行不改**。这条路径会有一个专门的集成测试来证明：测试里注册一个假的 `FakeSource`（正弦波），验证“未知扩展名 → 不支持”和“注册后 → 可播”。
