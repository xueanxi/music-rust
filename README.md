# 迷你音乐 · music-rust

![Platform](https://img.shields.io/badge/platform-Windows%2011%20x64-0078D4?logo=windows11&logoColor=white)
![Rust](https://img.shields.io/badge/rust-1.100-000000?logo=rust&logoColor=white)
[![License](https://img.shields.io/badge/license-MIT-blue)](LICENSE)
[![Memory](https://img.shields.io/badge/RAM-%E2%89%88%2050%20MB-2ea44f)](#质量与基线)

[English](README.en.md) · **简体中文**

**Windows 11 上的低内存本地音乐播放器。** Rust + egui 编写，单个约 9 MB 的可执行文件，
无安装、无服务、无账号；专用工作集稳态约 50 MB，面向 1000–20000 首的本地曲库。

![迷你音乐界面](docs/assets/screenshot.png)

> 深色界面，正在播放「一生所爱」。截图由真实进程离屏渲染后 `PrintWindow` 抓取。

迷你音乐只做本地播放：不扫全盘、不驻留托盘、不写注册表、不在后台起服务。双击 exe 即用，
退出即走；曲库、收藏、最近播放、播放队列和窗口位置都会从上次离开的地方继续。

应用显示名是「迷你音乐」（窗口标题 / 任务栏 / Alt-Tab）；`music-rust` 是项目名，
仓库、crate、可执行文件 `music-rust.exe` 与数据目录都沿用这个名字。

当前版本 `0.1.1`；v1 功能集已完成（含 WAV / WMA 支持）。

## 功能

- **播放**：MP3 / WAV / WMA；播放、暂停、上一首 / 下一首、拖动进度、音量与静音；
  随机播放（随机袋，短期内不重复）与关 / 全部 / 单曲三态循环；播放到结尾的行为随循环模式变化。
- **曲库**：添加 / 移除文件夹（递归收录，不做全盘扫描）；启动后台重扫；
  按标题、艺术家、专辑搜索；按标题 / 艺术家 / 文件大小 / 时长排序；缺失文件灰显并可一键清理。
- **组织**：收藏、最近播放（最多 200 首）、可拖拽排序的播放队列、切歌自动跟随并高亮、
  一键定位当前歌曲。
- **标签与文件**：右键编辑标题 / 艺术家并写回 MP3、WAV、WMA 原文件；AHA Music 在线识曲后写回；
  在资源管理器中定位文件；行尾垃圾桶删除歌曲（二次确认，会永久删除磁盘文件）。
- **桌面体验**：单实例、退出恢复队列 / 音量 / 排序 / 窗口位置、拖文件夹进窗口导入、
  Win11 深色标题栏、高 DPI 与混合 DPI 拖动修正。
- **键盘**：空格播放 / 暂停，↑ / ↓ 调音量，← / → 切歌，Esc 关闭弹窗。

## 下载与运行

**预编译包（推荐）**

从 [Releases](../../releases) 下载 `music-rust-v0.1.1-windows-x64.zip`，解压到任意目录，
运行 `music-rust.exe`。这是便携版，不需要安装程序。

**从源码构建**

前置条件：

- Windows 11 x64
- [Rust](https://rustup.rs/)（`rust-toolchain.toml` 已锁定 1.100.0，rustup 会自动安装）
- Visual Studio 2022 Build Tools，勾选「使用 C++ 的桌面开发」和 Windows SDK
- 至少 5 GB 空闲磁盘（`target/` 与构建缓存）

```powershell
git clone https://github.com/xueanxi/music-rust.git
cd music-rust
cargo build --release -p music-app
.\target\release\music-rust.exe
```

**首次使用**

1. 点右上角「添加文件夹」，或把文件夹直接拖进窗口。支持 `.mp3`、`.wav`、`.wma`，按文件夹递归收录。
2. 双击任意歌曲开始播放：当前视图（过滤后的列表）整体成为队列，从该行开始。
3. 数据目录：优先 exe 同级的 `data\`；不可写时退回 `%LOCALAPPDATA%\music-rust\data\`。
   其中有 `library.json`、`state.json` 和 `music-rust.log`。
4. 卸载：删除 exe 和数据目录即可，没有其他残留。

## 快捷键

| 按键 | 行为 |
|---|---|
| 空格 | 播放 / 暂停（焦点不在输入框时） |
| ↑ / ↓ | 音量 − / + 5 |
| ← / → | 上一首 / 下一首 |
| Enter | 播放选中行 |
| Esc | 关闭弹窗 / 取消对话框 |
| Tab | 在侧栏、搜索、列表、播放条之间移动焦点 |

鼠标：单击选中，双击播放，右键打开「改名 / 识别歌曲 / 定位音乐文件」，拖动队列行可重排。

## 数据与隐私

- **完全本地**：曲库与播放状态都在上面的数据目录里；没有账号、没有遥测、没有自动更新。
- **唯一的联网功能是「识别歌曲」**：只有你主动触发时，才把当前歌曲文件上传到 AHA Music 的
  公开快速识别接口（无需登录）。不触发就不联网。
- **移除文件夹 ≠ 删除文件**：移除文件夹只删除曲库记录和对应收藏，不动磁盘；
  只有行尾垃圾桶的「删除歌曲」会永久删除文件，并且有二次确认。

## 环境变量

用于调试和自动化，正常使用不需要设置。

| 变量 | 用途 |
|---|---|
| `MUSIC_DATA_DIR` | 覆盖数据目录（测试用） |
| `MUSIC_AUDIO=null` | 不打开音频设备（无声，仍走完整解码） |
| `MUSIC_WINDOW_POS=x,y` | 强制窗口左上角（物理像素） |
| `MUSIC_LOG` | tracing 过滤串，如 `music_app=debug` |
| `MUSIC_PERF=1` | 把帧耗时与点击出声 / seek 延迟写入日志 |

E2E 专用钩子（`MUSIC_E2E_DUMP`、`MUSIC_E2E_AUTOPLAY`）见 [docs/testing.md](docs/testing.md) §6。

## 技术栈与结构

```text
crates/
├── music-core      纯逻辑：曲库、队列、播放状态机、扫描编排、JSON 持久化（不依赖 OS / UI）
├── music-codec     解码与标签：Symphonia（MP3 / WAV）、ID3 / RIFF INFO / ASF 读写
├── music-platform  Win32 胶水：WASAPI、Media Foundation（WMA）、单实例、深色标题栏、
│                   文件对话框、资源管理器定位
└── music-app       egui 界面、线程装配与事件循环（bin: music-rust）
tools/              验证、覆盖率、内存与性能基线脚本（PowerShell 5.1）
docs/               决策、架构、界面、测试与基线记录
```

几个关键取舍：

- **即时模式 UI + 虚拟化列表**：egui 的 `TableBuilder` 只布局可见行，5000 首时滚动仍然轻。
- **解码缓冲有界**：整首歌播放不会按 PCM 速率累积内存；有单元测试守住这条不变量。
- **字形图集有上限**：超过 4 MiB 就重建，避免长时间浏览大量汉字后图集无限增长。
- **依赖方向可验证**：`music-core` 不依赖 egui / windows / symphonia，
  `music-app/tests/dep_guard.rs` 用 `cargo metadata` 守住依赖白名单。
- **持久化可恢复**：JSON 原子写 + `.bak` 回退；曲库目标 2 万首，更大规模建议换 SQLite
  （`Repository` 已留口）。

## 质量与基线

这个项目把「能跑」和「可验收」分开：每个数字都有脚本和文档，不靠感觉。

- **测试**：`cargo test --workspace`；全局行覆盖率门禁 ≥ 90%，最近入仓基线 **91.51%**（6251 行）。
- **白名单**：`music-core` 的 7 个核心文件要求逐文件 100% 行覆盖。
- **E2E**：8 条进程级用例，启动真实 exe、用快照文件驱动，窗口始终在屏幕外。
- **性能**（i7-12700H、release、离屏、5000 首）：冷启动 359 ms、扫描 749 ms、
  点击出声 100 ms、seek 32 ms、保存 24 ms。
- **内存**：目标稳态 ≤ 50 MB、峰值 ≤ 80 MB。实测 900×600 空库 48.14 MB / 峰值 51.02 MB；
  4049 首、720×480、125% 缩放 50.18 MB / 52.89 MB。4 MiB 图集上限合入后的最终基线待重测。

完整记录见 [docs/memory-log.md](docs/memory-log.md) 和 [docs/perf-log.md](docs/perf-log.md)。

## 构建与验证

```powershell
tools/verify.ps1            # fmt + clippy + test
tools/verify.ps1 -Full      # 上面 + 覆盖率门禁
tools/verify.ps1 -E2E       # 8 条进程级 E2E
tools/verify.ps1 -Mem       # 内存基线（离屏）
tools/perf.ps1              # 五项性能预算
```

- 跑覆盖率需要 `cargo install cargo-llvm-cov`。
- 部分 codec golden 测试需要本地 `raw/test2.mp3`（不入库）；文件不存在时自动跳过。
- 若 PowerShell 拒绝执行脚本，用 `powershell -NoProfile -ExecutionPolicy Bypass -File tools/verify.ps1`。
- `verify.ps1` 会在动 Cargo 之前检查 `target/` 所在磁盘至少有 5 GB 空闲。
- 自动化测试、调试和基准测试绝不允许把窗口放到用户可见的屏幕上；完整规则见
  [AGENTS.md](AGENTS.md)。

## 文档

| 文档 | 内容 |
|---|---|
| [docs/decisions.md](docs/decisions.md) | 已定的产品与技术决策、被否掉的方案（含实测数据）、已知风险 |
| [docs/architecture.md](docs/architecture.md) | crate 划分、核心 trait、数据模型、线程模型、内存拆账、磁盘格式 |
| [docs/ui.md](docs/ui.md) | 界面布局、配色、字体、交互与空态 |
| [docs/testing.md](docs/testing.md) | 测试分层、覆盖率门禁、E2E 场景、内存基线、完成定义 |
| [docs/memory-log.md](docs/memory-log.md) | 内存基线与播放期内存记录 |
| [docs/perf-log.md](docs/perf-log.md) | 冷启动、扫描、出声、seek、保存的性能历史 |
| [docs/manual-checks.md](docs/manual-checks.md) | 需要人在副屏确认的检查项 |
| [AGENTS.md](AGENTS.md) | 给 agent 的硬规则（测试窗口绝不出现在用户屏幕上） |

设计文档目前以中文为主；[README.en.md](README.en.md) 是英文项目介绍。

## 范围与非目标

仅支持 **Windows 11 x64**，不支持 Win10 和 ARM64。v1 明确不做：封面图、歌词、EQ、
音量归一化、托盘、全局热键、m3u、拼音搜索、多语言、自动更新、文件关联、多选、
列宽拖拽、自定义主题；在线功能只保留 AHA Music 快速识曲。

## 已知限制

- 曲库是单个 JSON 文件，目标 1000–20000 首；更大规模建议换 SQLite。
- 内存与性能数字来自一台 i7-12700H 基准机，换机需要重测。
- AHA Music 是第三方公开接口，可能限流或不可用；识别失败不会修改原文件。
- 界面仅简体中文。

## 贡献

欢迎 issue 和 PR。提交前请跑 `tools/verify.ps1 -Full`；涉及界面的改动请附离屏截图。
自动化测试和调试不得把窗口放到用户可见的屏幕上，具体约定见 [AGENTS.md](AGENTS.md)。

## License

[MIT](LICENSE) © 2026 Xue Anxi (xueanxi)

## 致谢

[egui / eframe](https://github.com/emilk/egui)、[Symphonia](https://github.com/pdeljanov/Symphonia)、
[id3](https://github.com/Polochon-street/rust-id3)、[windows-rs](https://github.com/microsoft/windows-rs)，
以及提供快速识曲接口的 AHA Music。
