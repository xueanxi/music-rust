# T13 — 删除歌曲（曲库 + 磁盘）

状态：**完成** ｜ 依赖：T07/T08 ｜ 分支：`main`

## 目标

三个列表（全部歌曲、收藏、播放队列）的每一行都提供垃圾桶按钮；确认后从曲库、收藏、队列移除，
并永久删除磁盘文件。

## 行为

- 行尾 32 px 垃圾桶，悬停变危险红；无障碍名称 `删除 <标题>`。
- 点击只打开确认框，不立即删除；确认框正文说明永久删除，主按钮用危险红。
- 确认后发 `Command::DeleteTrack { id }`：
  - 若删除的是当前曲目，播放线程先 `Transport::close()` 释放解码器/文件句柄，再移除队列项，
    停到 Idle（不自动跳下一首）；
  - 无论是否在队列中，都回 `PlaybackEvent::TrackDeleted { id }`（关键事件，不丢）。
- backend 收到 ack 后 `remove_file`，成功则删曲库行与收藏、保存 `library.json`/`state.json`，
  提示 `已删除：<文件名>`；文件已不存在也视为成功。
- 删除失败（占用/只读/目录）保留曲库行并提示 `删除失败：<文件名>（<错误>）`，可重试。
- 缺失行也可删除（文件本就不存在，直接移除索引）。

## 验收

- [x] PlayerCore：删除当前曲目 close + 队列移除 + Idle + ack；删非当前不 close；删最后一项清空队列
- [x] backend：临时文件被 unlink、曲库/收藏移除；目录路径删除失败时行保留并提示
- [x] kittest：确认前无命令；取消无命令；确认只发一个 `DeleteTrack`；三视图都有垃圾桶
- [x] `docs/ui.md`、`docs/architecture.md`、`docs/decisions.md` 同步
- [x] `verify.ps1` 全绿
