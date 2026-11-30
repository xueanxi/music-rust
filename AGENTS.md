# music-rust — agent rules

Project: a low-memory MP3 player for Windows 11 x64 (Rust). Status: design under review —
no production code yet. Source of truth for decisions: `docs/decisions.md`.

## Hard rules

### 1. Never let a test window reach a screen the user can see

The user works on the primary monitor. Any automated test, spike, benchmark, or debug
run that opens a window must be invisible to them.

- Primary: `\\.\DISPLAY2`, origin (0,0), 2048x1152 — **forbidden**
- Secondary: `\\.\DISPLAY1`, origin (2048,0), 1280x800 — allowed only for deliberate
  human review, never for batch runs

Default for automation: place the window **fully off-screen** (e.g. `-3000, 0`), which
still renders and can be captured with `PrintWindow`. Rules that follow from this:

- The position is set in code (egui `ViewportBuilder::with_position`, Win32
  `SetWindowPos` with `SWP_NOACTIVATE`), never left to the window manager's default.
  A window created at the default position lands centered on the primary screen.
- The harness must read back `GetWindowRect` after placement and abort if the rect
  touches any monitor (`right > 0` given every monitor here starts at x >= 0).
  Placement is not "done" because `set_position` was called; it is done when
  `GetWindowRect` proves it.
- Screenshots and video artifacts are cropped to the window. Never capture the full
  virtual desktop.
- If a window must be shown on the secondary monitor, verify the rect is inside
  (2048..3328, 0..800) and use `SWP_NOACTIVATE` (no `SetForegroundWindow`).

### 2. Test binaries must never open a console window

A console-subsystem Rust binary spawns a conhost window — on the primary screen — even
when the GUI window itself is placed correctly. Every binary that is ever launched for
testing carries `#![windows_subsystem = "windows"]` from the first commit.

### 3. Keep the repo clean during experiments

Spikes, benchmarks and throwaway builds go to `%TEMP%`, not into this repository.
