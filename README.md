# music-rust

Windows 11 x64 上的低内存 MP3 / WAV / WMA 播放器。Rust + egui，单 exe 绿色版，运行内存
（专用工作集）稳态 ≤ 50 MB。

**当前状态：v1 已实现并通过门禁（v1.1 增加 WAV / WMA）。** 播放/暂停/切歌/进度/音量/随机与循环、可拖拽队列、
添加/移除文件夹（递归）、搜索、排序、显示文件大小、收藏、收藏列表、最近播放（历史播放列表，最多 200 首）、定位当前播放、切歌自动跟随并高亮、右键编辑标题/艺术家（写回原文件）、删除歌曲（含磁盘文件，二次确认）、拖文件夹导入、单实例与重启恢复均可用。

## 快速开始

```powershell
cargo build --release -p music-app
.\target\release\music-rust.exe
```

- 首次启动点右上角「添加文件夹」，或把文件夹直接拖进窗口；支持 `.mp3`、`.wav` 与 `.wma`，
  按文件夹递归收录（不做全盘扫描）。
- 数据目录：优先 exe 同级的 `data\`；不可写时退回 `%LOCALAPPDATA%\music-rust\data\`。
  其中有 `library.json`、`state.json`、`music-rust.log`。
- 日志级别用 `MUSIC_LOG`（默认 `info`，调试用 `MUSIC_LOG=debug`）。
- 快捷键：空格播放/暂停，↑/↓ 音量，←/→ 上一首/下一首，Esc 关闭弹窗。

## 环境变量

| 变量 | 用途 |
|---|---|
| `MUSIC_DATA_DIR` | 覆盖数据目录（测试用） |
| `MUSIC_AUDIO=null` | 不打开音频设备（无声，仍走完整解码） |
| `MUSIC_WINDOW_POS=x,y` | 强制窗口左上角（物理像素） |
| `MUSIC_LOG` | tracing 过滤串，如 `music_app=debug` |
| `MUSIC_PERF=1` | 帧耗时与点击出声/seek 延迟写入日志 |

E2E 专用钩子（`MUSIC_E2E_DUMP`、`MUSIC_E2E_AUTOPLAY`）见
[docs/testing.md](docs/testing.md) §6，正常使用不要设置。

## 验证

```powershell
tools/verify.ps1            # fmt + clippy + test
tools/verify.ps1 -Full      # 上面 + 覆盖率门禁
tools/verify.ps1 -E2E       # 7 条进程级 E2E
tools/verify.ps1 -Mem       # 内存基线（离屏）
tools/perf.ps1              # 五项性能预算（冷启动/扫描/出声/seek/保存）
```

当前数字：全局行覆盖率 92.66%，`music-core` 白名单 7 个文件 100%；release 稳态
48.14 MB / 峰值 51.02 MB 是 **900×600 空库离屏**基线（`mem-baseline.ps1` 只建空数据
目录，未种入 5000 首，不能当作 5000 首的结论；4049 首、900×600 逻辑、125% 实测 51.80 MB）；默认
720×480 + 4 MiB 图集上限（T25/P25）后的数字待重测。冷启动 359 ms、5000 文件扫描 749 ms、
点击出声 100 ms、seek 32 ms、保存 24 ms。基线见 [docs/memory-log.md](docs/memory-log.md)
与 [docs/perf-log.md](docs/perf-log.md)。

## 文档

| 文档 | 内容 |
|---|---|
| [docs/decisions.md](docs/decisions.md) | 已定的产品与技术决策、被否掉的方案（含实测数据）、已知风险 |
| [docs/architecture.md](docs/architecture.md) | crate 划分、核心 trait、数据模型、线程模型、内存拆账、磁盘格式 |
| [docs/ui.md](docs/ui.md) | 界面布局、配色、字体、交互与空态 |
| [docs/testing.md](docs/testing.md) | 测试分层、覆盖率门禁、E2E 场景、内存基线、完成定义 |
| [docs/manual-checks.md](docs/manual-checks.md) | 需要人在副屏确认的检查项 |
| [AGENTS.md](AGENTS.md) | 给 agent 的硬规则（测试窗口绝不出现在用户屏幕上） |

## 范围（v1）

有：MP3/WAV/WMA 播放、播放/暂停/上下曲/进度/音量/随机与循环、可拖拽的播放队列、添加/移除文件夹（递归）、
搜索、排序、文件大小列、收藏与收藏列表、最近播放（最近 200 首，自动去重、满了淘汰最旧）、右键菜单「改名 / 识别歌曲」（编辑标题/艺术家并写回 MP3/WAV/WMA 原文件，或通过 AHA Music 在线识别后写回）、空格播放暂停、方向键切歌与音量、拖文件夹进窗口导入、单实例、重启恢复队列。

没有：封面图、歌词、EQ、音量归一化、托盘、全局热键、m3u、拼音搜索、多语言、自动更新、文件关联；在线功能仅保留 AHA Music 快速识别，不支持登录、full-scan 或其他服务。

## 关键约束

- 仅 Windows 11 / x64；不写注册表、不装服务
- 内存：Release 下专用工作集稳态 ≤ 50 MB，峰值 ≤ 80 MB（测法与门禁见 testing.md）
- 格式：v1 支持 MP3、WAV 与 WMA；解码器经 `AudioSource` / `SourceFactory` 可插拔，新增格式只需注册工厂与元数据读取器（WMA 用系统 Media Foundation，不打包第三方解码器）
- 测试：全局覆盖率 ≥ 90%，`music-core` 白名单 100%，7 条进程级 E2E；自动化窗口必须离屏
