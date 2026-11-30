# T01 — workspace 脚手架与版本锚定

blocked_by: —
blocks: T02..T09

## 目标

让 `cargo build --workspace` 在空实现上成功，并把版本、lint、脚本、目录结构一次性钉死，避免后续 5 个并行 agent 各写一份 Cargo.toml。

## 范围

- 根 `Cargo.toml`（virtual workspace）+ `[workspace.dependencies]`，内容照 `docs/architecture.md` §1.2 逐字抄。
- `rust-toolchain.toml`、`rustfmt.toml`、`.gitignore`（`/target`、`/data`、`*.log`）。
- 四个 crate 骨架：`crates/music-core|music-codec|music-platform|music-app`，各含 `Cargo.toml` 与 `src/lib.rs`（空）。
- `crates/music-app/src/main.rs`：`#![windows_subsystem = "windows"]` + `fn main() {}`。
- `tools/verify.ps1`：`cargo metadata --locked` → `fmt --check` → `clippy --workspace -D warnings` → `test --workspace`；参数 `-Quick` 跳过 test。
- `crates/music-app/tests/dep_guard.rs`：解析 `cargo metadata`，断言 `music-core` 依赖 ⊆ 白名单、workspace 内 `egui` 只解析出一份。

## 验收

- `cargo build --workspace` 成功；`cargo test --workspace` 全绿（dep_guard 通过）。
- `cargo metadata --locked` 无警告。
- `main.rs` 的 subsystem 属性存在（测试里 grep 断言）。
- `tools/verify.ps1 -Quick` 成功。

## 禁止

- 不要提前实现任何业务模块；不要引入白名单外的依赖。
