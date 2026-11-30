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

脚本启动离屏基准进程，按 §7 协议采样（首帧后 8 s、每 250 ms × 40 次取中位数；
全程 100 ms 轮询取峰值，含强制保存 + 全量滚动 + 一次重扫），然后把一行追加到「记录」，
并刷新「基准机」表头与 `library.json` 的 sha256。手工只允许补「备注」列，不要改数字。
| 2026-11-30 12:14 | idle 900x600, 5000 rows, release | 46.77 | 46.92 | 20 |
| 2026-11-30 12:47 | idle 900x600, 5000 rows, release, null sink | 48.05 | 52.95 | 40 |
| 2026-11-30 14:58 | idle 900x600, 5000 rows | 47.62 | 50.5 | 40 |
| 2026-11-30 15:15 | idle 900x600, 5000 rows | 48.14 | 51.02 | 40 |
| 2026-11-30 15:54 | idle 900x600, 5000 rows | 48.52 | 51.4 | 40 |
