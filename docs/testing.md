# 测试与验收（music-rust v1）

要求：全局单元测试覆盖率 ≥ 90%，`music-core` 白名单文件 100%，E2E 覆盖五条主路径。
所有测试**不出声、不弹可见窗口、不抢焦点**（见 `AGENTS.md`）。

## 1. 分层

| 层 | 位置 | 跑什么 | 依赖 |
|---|---|---|---|
| 单元 | `music-core/src/**` | 模型不变量、队列、扫描编排、持久化、播放控制器 | 无 IO（repo 用 `tempfile`） |
| 属性 | `music-core/tests/props.rs` | 用 proptest 生成随机操作序列打队列状态机 | —— |
| 契约 | `music-codec/tests/`、`music-audio/tests/` | 同一段音频解码出的 PCM 哈希；`NullAudioSink` 时序 | 真实 mp3 fixture |
| UI | `music-app/tests/ui_*.rs` | `egui_kittest` 驱动：点击/输入/键盘，快照比对 | 无窗口 |
| E2E | `music-app/tests/e2e_*.rs` | 真实窗口，离屏，`NullAudioSink`，accesskit 定位控件 | 桌面会话 |
| 门禁 | `tools/*.ps1` | 覆盖率、内存、clippy、fmt | CI |

## 2. 覆盖率门禁

- 工具：`cargo-llvm-cov`（`llvm-tools-preview` 已装），输出 `lcov` 与文本摘要。
- 全局阈值：**行覆盖 ≥ 90%**（`--fail-under-lines 90`）。
- 白名单 100%：`tools/core-100.txt` 逐行列文件路径，脚本对每个文件单独要求 100%，缺一个失败一个。
  首版白名单：`model.rs`、`library.rs`、`queue.rs`、`scan.rs`、`repo.rs`、`playback.rs`、`ports.rs`。
- 排除项必须写进 `tools/coverage-exclude.txt` 并注明理由（只允许：`main.rs` 装配、WASAPI FFI 薄封装、egui 绘制代码）。
- CI 上覆盖率下降直接红，不做“先合再补”。

## 3. 单元测试要点（core 为什么能到 100%）

- 所有时间相关逻辑经 `Clock` 注入，测试用 `FakeClock` 手动推进，不 `sleep`。
- 所有文件系统经 `MetadataReader` + `Repository` 注入，坏文件/慢文件/无权限目录都是普通用例。
- 队列用“操作序列 + 不变量断言”：随机 10 000 步（增删、重排、随机、循环切换、移除当前项）后检查四条不变量与索引合法性。
- 持久化：round-trip、版本迁移、坏 JSON → `.bak` 回退 → 双坏 → 归档并以空库启动。
- 播放控制器：坏文件连跳 3 首停止、seek 后位置单调、暂停期间位置不变、切歌清空缓冲。

## 4. E2E 五条主路径

固定夹具：`tests/fixtures/lib/`（12 个文件：9 个正常、1 个无 ID3、1 个截断损坏、1 个中文长标题）。

| # | 场景 | 断言 |
|---|---|---|
| E1 | 导入文件夹 | 12 行出现；无 ID3 的显示文件名；损坏文件不崩溃；计数显示“12 首” |
| E2 | 播放 | 双击第 3 行 → 状态为播放、2 秒内位置 > 0；空格 → 暂停且位置不再增长；再空格恢复 |
| E3 | 收藏 | 点 ♡ → 收藏视图出现该曲；重启进程后仍在 |
| E4 | 重启恢复 | 队列、音量、窗口位置尺寸一致；当前曲进度为 0；不自动播放 |
| E5 | 缺失与清理 | 删除 1 个文件后重启 → 该行灰显“缺失”、收藏仍显示；“清理失效项”后行消失、收藏同步消失 |

运行方式：`cargo test --test e2e -- --test-threads=1`（窗口相关必须串行）。
窗口定位：`MUSIC_WINDOW_POS=-3000,0`，每个用例启动后回读 `GetWindowRect`，若 `right > 0` 立即失败并杀进程 —— 测试绝不允许把窗口放到用户屏幕上。

## 5. 内存基线

- 脚本：`tools/mem-baseline.ps1`。
- 夹具：`tools/gen-fixture.ps1` 生成 5000 条 `library.json` + 20 个真实小 mp3（扫描用）。
- 步骤：release 构建 → 离屏启动 → 等 8 s → 采样 `\Process(music-rust)\Working Set - Private` 3 次取中位 → 模拟滚动 10 s 再采 3 次 → 输出稳态/峰值。
- 阈值：稳态 ≤ 50 MB，峰值 ≤ 80 MB；超阈值脚本非零退出。
- 每次 PR 记录两个数字到 `docs/memory-log.md`，与上一版对比，单次上涨 > 3 MB 需要说明。

## 6. 性能预算（超出即视为回归）

| 指标 | 预算 |
|---|---|
| 冷启动到可交互（5000 首） | ≤ 1.5 s |
| 5000 首冷扫描 | ≤ 3 s（SSD） |
| 滚动帧率 | ≥ 55 fps（900×600） |
| 双击到出声 | ≤ 150 ms |
| seek 响应 | ≤ 100 ms |
| 曲库保存（5000 首） | ≤ 50 ms |

## 7. CI

- `windows-latest`：`fmt --check`、`clippy -D warnings`、`cargo test -p music-core`、覆盖率门禁、`cargo build --release`。
- UI 快照测试在 CI 上跑（kittest 不需要桌面），但字体用固定测试字体，避免跨机器像素差异。
- E2E 需要真实桌面会话：跑在自托管 runner 或本地 `tools\verify.ps1`；CI 上跳过并显式标记 `skipped (no desktop)`，不伪装成通过。

## 8. 完成定义（DoD）

- [ ] 五条 E2E 全绿，且运行期间用户屏幕上无任何窗口出现
- [ ] 覆盖率门禁通过，白名单文件 100%
- [ ] 内存基线稳态 ≤ 50 MB、峰值 ≤ 80 MB，数字写入 `docs/memory-log.md`
- [ ] 性能预算全部达标
- [ ] 坏文件、拔耳机、删文件夹、硬盘未插四种异常都有人工验证记录
- [ ] `data/` 目录可整体删除，重启后以空库正常工作
