# music-rust v1 — 任务图

规格：`docs/decisions.md`、`docs/architecture.md`、`docs/ui.md`、`docs/testing.md`。
探查笔记：`research/audio.md`（实测数据，遇到 API 细节先看它）。

## 工作方式

- 集成分支 `feat/v1`；每张票一个 worktree + 分支 `ticket/Txx`，从 `feat/v1` 切出。
- worktree 根：`D:\work\code\github\music-rust-wt\Txx`。
- 完成定义：本票的测试全绿、`cargo fmt --check`、`cargo clippy -p <crate> -- -D warnings`、改动范围内不引入 exclude。
- 提交信息：`Txx: <一句话>`，一个票可以多笔提交。
- 合并由控制器逐个 `git merge --no-ff` 到 `feat/v1`，合并后跑全量 `cargo test --workspace`。
- 任何票不得修改 `docs/` 的契约内容；发现契约错误先在票里停下并上报。

## 状态（v1 完成，v1.1 增加 WAV/WMA）

T01–T09 全部合并到 `feat/v1`；T10（WAV）、T11（WMA）、T12（定位当前播放）、T13（删除歌曲）、T14（切歌跟随并高亮）为交付后的增量票。完成时的数字：

- `tools/verify.ps1 -Full` 绿：全局行覆盖率 ≥ 91%，`music-core` 白名单 7 文件 100%
- `tools/verify.ps1 -E2E` 6/6；窗口全程离屏，`GetForegroundWindow` 不变
- `tools/verify.ps1 -Mem`：median 48.05 MB / peak 52.95 MB（5000 行，release）
- `tools/perf.ps1`：冷启动 286 ms、扫描 547 ms、点击出声 60 ms、seek 32 ms、保存 11 ms
- 已知人工项：MC-2/3/4/6/7（收藏跨重启、队列恢复、单文件缺失、真实窗口、副屏滚动帧率）

## 依赖图

```
T01 脚手架
 └─ T02 契约（model/ports/errors/messages/timeline/volume）
     ├─ T03 core 逻辑（library + queue + player）──┐
     ├─ T04 core IO（repo + scan）─────────────────┤
     ├─ T05 codec（symphonia + id3）───────────────┤
     ├─ T06a audio（WASAPI + NullSink）────────────┤
     └─ T06b win32（字体/窗口/对话框/单实例/原子写）┤
                                                    ├─ T07 app shell（UI）── T08 接线 ── T09 测试与门禁
                                                    └──────────────────────────┘
```

T07 依赖 T02 + T06b；T08 依赖 T03/T04/T05/T06a/T06b/T07；T09 依赖 T08。

## 票据

| 票 | 标题 | blocked_by | 产出 crate |
|---|---|---|---|
| T01 | workspace 脚手架与版本锚定 | — | 全仓 |
| T02 | core 契约层 | T01 | music-core |
| T03 | core：library / queue / player | T02 | music-core |
| T04 | core：repo / scan | T02 | music-core |
| T05 | codec：symphonia + id3 | T02 | music-codec |
| T06a | audio：WASAPI sink | T02 | music-platform |
| T06b | win32：字体/窗口/对话框/单实例/原子写 | T02 | music-platform |
| T07 | app shell：三视图、表格、播放条、对话框 | T02, T06b | music-app |
| T08 | 接线：线程、持久化、拖放、E2E 快照 | T03,T04,T05,T06a,T06b,T07 | music-app |
| T09 | 夹具、kittest、E2E、覆盖率与内存门禁 | T08 | tests/tools |
| T10 | WAV 格式：解码/元数据/扫描/门禁（v1.1） | T09 | music-codec, music-app, music-core |
| T11 | WMA 格式：Media Foundation 解码 + ASF 元数据（v1.1） | T09 | music-platform, music-codec, music-app |
| T12 | 定位当前播放：切队列并滚动到当前行（v1.1） | T07 | music-app |
| T13 | 删除歌曲：曲库 + 磁盘文件 + 二次确认（v1.1） | T07/T08 | music-core, music-app |
| T14 | 播放中切歌自动跟随并高亮当前行（v1.1） | T12 | music-app |
| T15 | 最近播放：历史播放列表，最多 200 首（v1.1） | T07/T08 | music-core, music-app |
| T16 | 右键编辑标题/艺术家并写回原文件（v1.1） | T13 | music-core, music-codec, music-app |

## 并行波次

1. T01
2. T02
3. T03 / T04 / T05 / T06a / T06b（5 路并行）
4. T07
5. T08
6. T09
