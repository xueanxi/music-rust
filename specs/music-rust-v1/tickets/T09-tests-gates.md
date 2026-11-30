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
