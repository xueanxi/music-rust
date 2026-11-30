# T06a — audio：WASAPI 共享模式 sink

blocked_by: T02
blocks: T08

## 目标

实现 `AudioSink` 的生产版本，把音频探查（`research/audio.md`）里的配方落成代码，并提供测试用 `NullSink`。

## 范围（`crates/music-platform/src/audio/`）

- `wasapi.rs`：`WasapiSink`。
  - 渲染线程内 `CoInitializeEx(COINIT_MULTITHREADED)`；每个线程只初始化一次。
  - `Initialize(AUDCLNT_SHAREMODE_SHARED, EVENTCALLBACK|AUTOCONVERTPCM|SRC_DEFAULT_QUALITY, 200_000 hns, 0, &WAVEFORMATEX{44100,2,32f}, None)`。
  - 事件循环：`WaitForSingleObject(ev, 500)` → `GetCurrentPadding` → `GetBuffer(avail)` → 写 f32×gain → `ReleaseBuffer(avail, 0)`。
  - 内部队列 `VecDeque<AudioChunk>`，上限 10 块（≈460 ms）；`submit` 满则原样退回（非阻塞）。
  - `flush`：清队列 + `IAudioClient::Reset`（不重建端点）。
  - `position`：`IAudioClock::GetPosition()/GetFrequency()`，在 `start/seek/flush` 处重锚；`GetFrequency()` 实测为 8×采样率，禁止写死 44 100。
  - `pause/resume`：`Stop`/`Start`；`set_gain` 用 `AtomicU32`（f32 bits）。
  - `poll_event`：underrun 计数、`AUDCLNT_E_DEVICE_INVALIDATED`、`DEVICE_CHANGED`。
- `mod.rs`：`create_sink(kind) -> Box<dyn AudioSink>`；`kind == Null` 直接返回 `music_core::NullSink`（实现在 core 的 `null_sink.rs`，生产与测试共用，避免两份实现）。
- `NullSink` 的契约单测放 `crates/music-core/src/null_sink.rs` 的 `tests`（T03 负责）；本票只测 `create_sink(Null)` 返回的类型行为。

## 验收

- `cargo test -p music-platform` 中 `NullSink` 的单测：submit/flush/position/pause 语义与 `AudioSink` 契约一致。
- 真实设备用 `#[ignore]` 的集成测试：`cargo test -p music-platform -- --ignored wasapi_smoke`，播 1 s 静音（gain 0），断言位置前进 1.0±0.1 s、无错误事件；需要人工在 `docs/manual-checks.md` 记录。
- `cargo clippy -p music-platform -- -D warnings` 绿。

## 禁止

- 不在 sink 里做增益曲线、不解析音频格式、不碰 UI。
- 任何窗口都不得出现；本票不创建窗口。
