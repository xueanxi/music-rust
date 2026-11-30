# T06b — win32：字体 / 窗口 / 对话框 / 单实例 / 原子写

blocked_by: T02
blocks: T07, T08

## 目标

把 `music-app` 需要的全部 Win32 能力收进 `music-platform`，让 app 层不直接写 FFI。

## 范围（`crates/music-platform/src/`）

- `fs_atomic.rs`：`Win32Writer` 实现 `AtomicWriter`，顺序照 `architecture.md` §9.2：tmp + `sync_all` → `ReplaceFileW(path, bak)` → `MoveFileExW(REPLACE_EXISTING|WRITE_THROUGH)`；错误 5/32 退避 20/40/80 ms 重试 3 次。
- `font.rs`：`load_system_cjk() -> Option<SystemFont>`（`SystemFont { blob: Arc<Mmap>, index: u32 }`，平台层不依赖 egui），`memmap2` 映射 `C:\Windows\Fonts\msyh.ttc`，不得 `fs::read`；转换 `FontData::from_blob` 在 T07 做。
- `window.rs`：
  - `restore_rect(state, monitors, env_override) -> Rect`（P13.2 判定表）。
  - `apply_dark_titlebar(hwnd)`（`DWMWA_USE_IMMERSIVE_DARK_MODE=20`，失败回退 19）。
  - `set_app_user_model_id`、`load_icon`。
  - DPI 换算：物理 ↔ 逻辑，只在此文件出现。
- `dialog.rs`：`pick_folders(parent) -> Vec<PathBuf>`，`IFileOpenDialog` + `FOS_PICKFOLDERS|FOS_ALLOWMULTISELECT|FOS_FORCEFILESYSTEM`。
- `single_instance.rs`：`acquire(data_dir) -> Acquired|AlreadyRunning(InstanceInfo)`、`write_instance`、`wait_for_instance`、`activate(hwnd)`；互斥体 `Local\music-rust-<16 hex>`，哈希用**内联 FNV-1a**（不引入 sha1 crate，跨版本稳定）。
- `monitor.rs`：枚举显示器工作区（`EnumDisplayMonitors` + `GetMonitorInfoW`），供 `restore_rect` 与 E2E 自检。

## 验收

- `restore_rect` 表驱动：最大化、完全越界、部分越界、超小尺寸、DPI 变化、单屏、双屏——全部纯函数，可测。
- `fs_atomic` 用 tempfile 测：正常、无旧文件、目标只读、重试后成功（用可注入的 `FailPolicy`）。
- `single_instance`：同一 data dir 第二次 `acquire` 返回 `AlreadyRunning`；不同 data dir 不冲突。
- `font`：返回的 `FontData` 能渲染中文（在 T07 的快照里验证）。
- `cargo test -p music-platform` 绿。

## 禁止

- 不创建可见窗口（`EnumDisplayMonitors`/`GetMonitorInfo` 不需要窗口）。
- 不在本票实现 UI。
