# music-rust

Windows 11 x64 上的低内存 MP3 播放器。Rust + egui，单 exe 绿色版，目标运行内存
（专用工作集）稳态 ≤ 50 MB。

**当前状态：设计待审，尚未写业务代码。**

## 文档

| 文档 | 内容 |
|---|---|
| [docs/decisions.md](docs/decisions.md) | 已定的产品与技术决策、被否掉的方案（含实测数据）、已知风险 |
| [docs/architecture.md](docs/architecture.md) | crate 划分、核心 trait、数据模型、线程模型、内存拆账、磁盘格式 |
| [docs/ui.md](docs/ui.md) | 界面布局、配色、字体、交互与空态 |
| [docs/testing.md](docs/testing.md) | 测试分层、覆盖率门禁、E2E 场景、内存基线、完成定义 |
| [AGENTS.md](AGENTS.md) | 给 agent 的硬规则（测试窗口绝不出现在用户屏幕上） |

## 范围（v1）

有：播放/暂停/上下曲/进度/音量/随机与循环、可拖拽的播放队列、添加/移除文件夹（递归）、
搜索、排序、收藏与收藏列表、空格播放暂停、拖文件夹进窗口导入、单实例、重启恢复队列。

没有：封面图、歌词、EQ、音量归一化、托盘、全局热键、右键菜单、m3u、拼音搜索、多语言、
在线功能、自动更新、文件关联。

## 关键约束

- 仅 Windows 11 / x64；不写注册表、不装服务
- 内存：Release 下专用工作集稳态 ≤ 50 MB，峰值 ≤ 80 MB（测法与门禁见 testing.md）
- 格式：v1 只支持 MP3，解码器经 `AudioSource` trait 可插拔
- 测试：全局覆盖率 ≥ 90%，`music-core` 白名单 100%，五条 E2E 主路径
