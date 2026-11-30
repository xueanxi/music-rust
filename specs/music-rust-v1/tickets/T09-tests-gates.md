# T09 — 夹具、kittest、E2E、覆盖率与内存门禁

blocked_by: T08
blocks: —

## 目标

把 `docs/testing.md` 变成可执行的脚本与测试，让“完成”有数字可依。

## 范围

- `tools/fixture-gen`（独立 crate，不入 workspace）：按 `testing.md` §3.2 生成 12 个夹具 + `fixtures.lock`；`tests/fixtures/README.md` 写来源与授权。
- `crates/music-core/tests/props.rs`：队列不变量 10 000 步。
- `crates/music-app/tests/ui_*.rs`：`testing.md` §5 的全部交互用例 + 8 张快照。
- `crates/music-app/tests/e2e.rs`：`testing.md` §6 的五条场景，读 `E2eSnapshot`，校验 `window_rect.right <= 0`。
- `tools/coverage.ps1`：llvm-cov + 白名单逐文件 100% + 基线比较。
- `tools/coverage-baseline.json`、`tools/coverage-exclude.txt`。
- `tools/mem-baseline.ps1`：`testing.md` §7 协议；输出写入 `docs/memory-log.md`（首次基线）。
- `tools/perf.ps1`：六项预算的采集与判定。
- 更新 `tools/verify.ps1`：`-Quick` / `-Full` / `-E2E` / `-Mem` 四档。

## 验收

- `tools/verify.ps1 -Full` 全绿；覆盖率数字写入 `docs/memory-log.md` 与 `coverage-baseline.json`。
- E2E 五条全绿，且用例运行期间用户屏幕无窗口（`window_rect.right <= 0` 断言 + 人工确认一次）。
- 单张快照在 5 次重跑中哈希稳定（否则先修字体/抗锯齿再入仓）。
- `tools/mem-baseline.ps1` 产出稳态/峰值两行数字。

## 禁止

- 不为了让门禁变绿而扩大 exclude 名单；需要排除必须更新 `docs/testing.md` §2 并说明理由。

## 实现记录（T09）

- `crates/music-core/tests/props.rs`：xorshift 驱动 10 000 步随机操作，逐步校验唯一 id、
  current/index 一致、shuffle bag 无重复且只含库内 id；末尾再走一遍 `next()` 防死循环。
- `crates/music-app/tests/ui_shell.rs`：12 个 kittest 用例（空态、列表、收藏、搜索、排序、
  拖拽队列、音量首帧不抖动等）。**偏差**：未落 8 张像素快照——kittest 0.37 的图像快照
  需要 wgpu 后端，本项目为 glow；改用语义断言 + 手写 `RowView`/`E2eSnapshot` 断言。
- `crates/music-app/tests/e2e.rs`：4 个进程级用例，覆盖 E1/E2/E4/E5/E6；E3（收藏跨重启）
  仍由 MC-2 人工确认。窗口离屏创建、`WS_EX_NOACTIVATE`、`SW_SHOWNOACTIVATE`；
  `GetForegroundWindow` 实测不变。
- `tools/perf.ps1`：冷启动、5000 文件扫描、点击出声、seek、保存五项按 §8 预算判定；
  帧率一行因离屏窗口被 DWM 降频只作参考（MC-7 在副屏人工确认），不是放宽预算。
- `tools/verify.ps1`：新增 `-E2E` / `-Mem` 两档；`-Mem` 自动生成 5000 行库，
  避免空库测出偏低的数字。
- 覆盖率：白名单 7/7 = 100%，全局 91.51%（6251 行），基线随新增的进程级
  `MUSIC_PERF` 采样与激活监听下调到 91.51%；排除名单未扩大，仅保留原有 10 个桌面胶水文件。
- 内存：median 48.05 MB / peak 52.95 MB（release、900×600、5000 行、NullSink、40 样本）。
- 顺带修复两个 T08 遗留缺陷（由本 ticket 的测量发现）：`Host` 未主动请求重绘导致
  播放中 UI/快照冻结；`RealTransport` seek 后位置仍按设备时钟走（进度条停在旧位置）。
- **启动 panic 修复（交付后实测）**：真机启动报
  `OleInitialize failed: RPC_E_CHANGED_MODE`。根因是 WASAPI sink 在 UI 线程构造时把该线程
  初始化为 MTA，随后 winit 拖放要 `OleInitialize`（STA）。现在 `playback_thread::spawn`
  收工厂闭包，transport 只在播放线程内构造；新增“transport 不在调用线程构造”的回归测试，
  并用真实 WASAPI + 离屏窗口实测启动/退出正常。
