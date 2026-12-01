# 内存基线记录

测法与门禁见 `docs/testing.md` §7。只认 **专用工作集**
（`PROCESS_MEMORY_COUNTERS_EX2.PrivateWorkingSetSize`，与任务管理器“内存(专用工作集)”同源）；
`PrivateUsage` 是提交量，不能混用。门禁：稳态 ≤ 50 MB，峰值 ≤ 80 MB；相对基线 +3 MB 为软告警，
需在 PR 说明。

## 基准机

首次基线运行后冻结本表；换机必须重测，并在「记录」里新开一段注明机器，不得改写历史行。

| 项 | 值 |
|---|---|
| 主机名 | `<hostname>` |
| CPU | `<型号 / 物理核 / 逻辑核>` |
| GPU / 驱动 | `<型号 / 驱动版本>` |
| Defender 状态 | `<实时保护开/关；排除项>` |
| 记录日期 | `<YYYY-MM-DD>` |
| `library.json` sha256 | `<sha256>` |

表头事实可在仓库根目录用下面的命令重取（填表用，不写文件）：

```powershell
powershell -NoProfile -Command "Get-CimInstance Win32_ComputerSystem | Select-Object Name; Get-CimInstance Win32_Processor | Select-Object Name,NumberOfCores,NumberOfLogicalProcessors; Get-CimInstance Win32_VideoController | Select-Object Name,DriverVersion; Get-MpComputerStatus | Select-Object RealTimeProtectionEnabled"
```

## 记录

| 日期 | commit | 场景 | 稳态 MB | 峰值 MB | 相对基线 MB | 判定 | 备注 |
|---|---|---|---|---|---|---|---|
| | | | | | | | |

## 重新生成

在仓库根目录运行（普通 PowerShell 5.1，无需管理员）：

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File tools/mem-baseline.ps1
```

脚本启动离屏基准进程，按 §7 协议采样（首帧后 8 s、每 250 ms × N 次取中位数；
全程 250 ms 轮询取峰值），然后把一行追加到「记录」，并刷新「基准机」表头与
`library.json` 的 sha256。手工只允许补「备注」列，不要改数字。

**测法注意（2026-12-01 校正）**：当前脚本只建一个**空**数据目录，既没有种入 5000 首，
也不会滚动列表或强制保存。所以它测的是空库空闲值，不能当作 5000 首的稳态门禁；
2026-11-30 的 46.77–48.52 MB 行没有种入曲库的证据；按脚本默认路径复跑得到 `row_count = 0`，所以这些行不能作为 5000 首的结论。
| 2026-11-30 12:14 | idle 900x600, 5000 rows, release | 46.77 | 46.92 | 20 |
| 2026-11-30 12:47 | idle 900x600, 5000 rows, release, null sink | 48.05 | 52.95 | 40 |
| 2026-11-30 14:58 | idle 900x600, 5000 rows | 47.62 | 50.5 | 40 |
| 2026-11-30 15:15 | idle 900x600, 5000 rows | 48.14 | 51.02 | 40 |
| 2026-11-30 15:54 | idle 900x600, 5000 rows | 48.52 | 51.4 | 40 |
| 2026-12-01 16:38 | S2 A: 4049 tracks, no scan, 900x600 logical @125% | 51.8 | 55.11 | 24 |
| 2026-12-01 16:38 | S2 B: 4049 tracks, no scan, 720x480 logical @125% | 50.18 | 52.89 | 24 |

## 播放期内存（2026-11-30）

上面的门禁只测空闲窗口，对「解码路径按播放秒数花钱」是盲的。真实播放一曲 4:22 的
`raw/test2.mp3`（离屏、设备 sink、专用工作集，每 5 s 采样）：

| 版本 | 起点 | 45 s 后 | 斜率 | 备注 |
|---|---|---|---|---|
| 修复前 | 48.8 MB | 60.3 MB | **+21.45 MB/min** | 播完整首约 +90 MB |
| 修复后 | 42.6 MB | 44.9 MB | +2.55 MB/min | 稳态 44.4–44.9，首点偏低属采样噪声 |

另一组 90 s 对照：修复前 45.3 → 76.4 MB（+20.73 MB/min），修复后 42.9 → 45.0 MB（+0.47 MB/min）。

原因：`SymphoniaSource` / `WmaSource` 的 `next_chunk` 只推进读游标、不丢弃已交付样本，
仅在缓冲区“恰好读空”时 `clear()`。2048 帧请求对 1152 帧 MP3 包时，剩余量对
`gcd(2304, 4096) = 256` 取模是不变量（实测恒为 94），永远不为 0，于是缓冲区按 PCM 速率增长
（44100×2ch×4B ≈ 20.7 MB/min），切歌时旧 source 被 drop 才释放。修复为交付后 `drain(..end)`。

注意（测法坑）：`MUSIC_AUDIO=null` 不能用于播放期测量——`NullSink` 没有消费者，队列满 10 块后
`PlayerCore::fill` 会一直持有 `pending` 并停止调 `next_chunk`，而播放位置仍随 `IAudioClock`
前进，曲线看起来是平的。实测近静音（gain 约 0）的设备 sink 也会出现同样现象，
所以解码保留量的自动门禁放在单元测试里（`a_whole_track_does_not_accumulate_in_the_decode_buffer`、
`a_whole_stream_does_not_accumulate_in_the_decode_buffer`），进程级数字只能人工在可闻音量下测。

### S1/S2 验证（2026-12-01）

- **S2**：同一 4049 首库（`folders=[]`，启动不重扫）、同一台机器、都落在 125%，
  900×600 → 720×480 逻辑点（物理 1125×750 → 900×600）实测 **51.80 → 50.18 MB，−1.62 MB**
  （约 5.3 MB/MP）。按同一斜率，真实 200% 会话的 1763×1069 → 1440×960 约 **−2.7 MB**；
  若从旧默认 900×600@200% 缩到 720×480，则约 −4.1 MB。
- **S1 字体图集**：2654 个不同汉字 × 3 个字号的 egui 0.37 无头探针，
  100%/125%/200% 分别为 16384×128 / 256 / 512 = **8 / 16 / 32 MB**（CPU 侧 RGBA，
  GPU 纹理另有一份）。T25 的 4 MiB 上限在 200% 下最多省 28 MB；本机 78.5 与同窗口
  96 DPI 63.2 的 15.3 MB 差说明实际图集约 15 MB，预计 **−10～12 MB**。
  `crates/music-app/tests/atlas.rs` 验证重建后回到 2 MB（16384×32）。
