# Test-infrastructure gates for a Rust Windows desktop app — measured facts

Machine: Windows 11 build 26200 x64, rustc 1.100.0 (0ef1bc386 2026-11-09), cargo 1.100.0,
x86_64-pc-windows-msvc, VS2022, PowerShell 5.1.
Everything below was executed. All artifacts live in
`C:\Users\admin\AppData\Local\Temp\music-rust-probe\gates` (nothing in `D:\work\code\github\music-rust`).

## TL;DR verdicts

| Question | Verdict |
|---|---|
| `cargo llvm-cov` lcov on Windows | **Works.** `--fail-under-lines` is honest (exit 1 below threshold). |
| Per-file 100% gate from lcov | **Practical**, and better than `--ignore-filename-regex`. Script below tested PASS and FAIL. |
| `egui_kittest` 0.37 without display/GPU | **Yes** — creates zero windows, zero conhost. |
| Snapshot determinism | **Byte-identical 5/5** on this machine (`sha256 74eceaaf…76c4`, 16152 B). |
| Process smoke test off-screen | **PASS** all 6 assertions; ready in ~643 ms, exit 0 in 73 ms after WM_CLOSE. |
| Focus theft for input to off-screen window | **`PostMessage` = safe. `SendInput` = impossible and DANGEROUS** (coordinates clamp onto the user's monitor). `SetForegroundWindow`/`AttachThreadInput` steal by definition. |
| Also: full GUI window creation steals focus | **Yes, unless `WS_EX_NOACTIVATE`.** Proven both ways. |

**Incidental hazard found:** `C:` was at **100%, 0 bytes free** during this work (my own 2.6 GB
`kittest-probe/target` build contributed; deleted). `rustc` fails with
`rustc-LLVM ERROR: IO failure on output stream: no space on device`. A 2-crate egui_kittest
debug target is **2.6 GB** — budget for it before adding egui to CI.

---

## 1. cargo-llvm-cov recipe

```powershell
rustup component add llvm-tools-preview          # installs llvm-tools-x86_64-pc-windows-msvc
cargo install cargo-llvm-cov --locked            # got 0.9.2, 1m06s
```

`cargo llvm-cov` locates `llvm-profdata`/`llvm-cov` through rustup automatically — **no
`LLVM_PROFILE_FILE` or `-Cinstrument-coverage` flags needed**, no `[build] rustflags` changes.
It builds into `target/llvm-cov-target` (separate from your normal `target`).

Probe workspace (`covprobe`): `probe-core` (lib + `branchy.rs` + `ui.rs`) and `probe-app`
(lib + a `main.rs` that no test touches).

```powershell
# lcov artifact
cargo llvm-cov --workspace --lcov --output-path lcov.info

# human table
cargo llvm-cov report

# machine-readable, per file (what the gate should consume if you prefer JSON)
cargo llvm-cov report --json --summary-only > cov.json

# gate
cargo llvm-cov --workspace --fail-under-lines 100
```

Measured on the probe:

| command | total line % | exit |
|---|---|---|
| `--fail-under-lines 100` | 96.36% | **1** |
| `--fail-under-lines 97` | 96.36% | **1** |
| `--fail-under-lines 96` | 96.36% | **0** |
| `--fail-under-lines 90` | 96.36% | **0** |

So the flag compares the **aggregate** line percentage and uses `>=` for pass. It is a
whole-workspace gate only — it cannot express "this file must be 100%".

Per-file dump from `--json --summary-only`:

```
TOTAL lines: covered=106 count=110 pct=96.36
app/src/lib.rs      15/ 15 100.00%
app/src/main.rs      0/  3   0.00%
core/src/branchy.rs 25/ 26  96.15%   <- the deliberately uncovered `n < 0` arm
core/src/lib.rs     12/ 12 100.00%
core/src/ui.rs      54/ 54 100.00%
```

**Gotcha:** `--fail-under-lines` is evaluated after the test run, so a *failing test* also
exits 101/1 and looks like a coverage failure. Check the test summary, not just the code.

---

## 2. Per-file 100% gating

Script: `gates\ps\gate_cov.ps1` (parses lcov `SF:`/`DA:` records directly — no extra deps,
works on PS 5.1).

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File ps\gate_cov.ps1 `
  -Lcov lcov.info -Whitelist coverage-whitelist.txt
```

Whitelist = one path substring per line, `#` comments, matched against the lcov `SF:` path
after normalising `\` → `/`, case-insensitively. `-AllowMissing` downgrades "whitelisted file
has no lcov record" from failure to skip; default is **fail** (catches renames that would
silently disable a gate).

Measured:

* PASS case — whitelist `core/src/lib.rs`, `core/src/ui.rs`, both 12/12 and 54/54:
  `whitelisted files: 2  lines: 66/66 (100.00%)` → `GATE PASSED`, exit **0**.
  It also prints what it ignored: `ignored (not whitelisted): 3 files, 40/44 lines`
  (`app/src/lib.rs 15/15`, `app/src/main.rs 0/3`, `core/src/branchy.rs 25/26`) — so the
  denominator story is explicit in the log.
* FAIL case — whitelist includes `gate90/src/lib.rs`, deliberately left at exactly 90%:
  ```
  gate90/src/lib.rs   18  20  90  False  13,14
  whitelisted files: 1  lines: 18/20  (90.00%)
  GATE FAILED (2 file(s) below 100%)
  ```
  exit **1**, with the uncovered line numbers (`13,14`) printed for the fix-up.

The 90% fixture was tuned until `cargo llvm-cov report` said exactly
`Lines 20, Missed 2, Cover 90.00%`. Note how it got there: two dead statements inside
`if n == 777_777 { … }`. The `if` *line* is not counted as a line by LLVM (it becomes a
branch); only the statements inside it are. This matters when you try to reason about
"which lines are in the denominator" — see below.

### How egui-style paint code inflates the denominator

`core/src/ui.rs` is a faithful miniature of egui immediate-mode code: a `Style` struct with
`Default`, a `Rect`/`Color`/`Align` triple, and `paint_row` which builds three rects and
pushes them into a `Vec`.

* **54 lines**, **71 regions**, **5 functions**, and exactly **one real decision**: the
  three-arm `match style.align`.
* The other ~45 lines are `let` bindings, struct literals and field copies. Each is a
  distinct instrumented line, and each is hit on every call, so the file reads 100% while
  proving almost nothing. Conversely, one untested arm in a 60-line `paint` function costs
  you ~1.7% of that file and is invisible in the aggregate.
* Practical consequence: in an egui app the line denominator is dominated by layout/paint
  plumbing, so a workspace-wide `--fail-under-lines 80` is satisfiable by *rendering* code
  while the playback/persistence state machine — the part that actually breaks — sits at
  60%. **Gate a whitelist of logic modules at 100%, and let the paint layer ride on
  snapshot tests instead of line counts.**
* Branch coverage is **not** available on stable: `cargo llvm-cov report` shows
  `Branches 0 0 -` for every file. Getting branch data needs a nightly
  `-Zcoverage-options=branch`. So "uncovered branch" in a stable setup is only observable
  through the *lines inside* the branch, as in the fixture above.

### Is `--ignore-filename-regex` reliable?

It works, but it is **path-separator sensitive and fail-open in the wrong direction**.
Measured in the same workspace:

* `--ignore-filename-regex 'ui\.rs'` → `ui.rs` disappears; TOTAL lines drop 110 → 56
  (92.86%). Correct.
* `--ignore-filename-regex 'core/src'` → **no effect at all**; `core\src\ui.rs` is still in
  the report. The regex is applied to the raw Windows path, which contains backslashes, so
  a forward-slash pattern silently matches nothing.

That second case is the danger: a typo'd exclusion silently *keeps* a file (noisy but safe),
while a too-broad exclusion silently *drops* files you meant to gate, and nothing in the
output tells you. Because the exclusion list is a subtractive regex over every file cargo
knows about, it also drifts as the crate grows. **Recommendation: use the positive
whitelist (`gate_cov.ps1`) as the gate of record; keep `--ignore-filename-regex` only to
quiet the human-readable table** (e.g. `--ignore-filename-regex '(\\|\/)(target|tests)(\\|\/)'`
if you must, always with `[\\/]`-style separators).

---

## 3. egui_kittest

Version pairing: `egui_kittest 0.37.0` ↔ `egui 0.37.0` (crates.io max stable for both).
Feature flags actually used:

```toml
[dependencies]
egui = { version = "0.37", features = ["default_fonts"] }   # REQUIRED, see gotcha

[dev-dependencies]
egui_kittest = { version = "0.37", features = ["snapshot", "wgpu"] }
```

Available features on 0.37.0: `eframe`, `snapshot` (`dify`+`image`+`open`+`tempfile`),
`video` (= snapshot), `wgpu`, `x11`. `x11` is Linux-only; on Windows `wgpu` is what gives
you the offscreen renderer used by snapshots.

**Gotcha that cost the first run:** `egui_kittest` depends on `egui` with
`default-features = false`. Without an explicit `features = ["default_fonts"]` on your own
`egui` dependency, every test panics with
`No glyph for "p" (U+0070) in Proportional. Installed fonts: [].` Feature unification makes
the explicit opt-in work.

### Does it run with no display / no GPU?

**Yes, and it does not even create a window.** Two independent proofs:

1. Source: `egui_kittest::wgpu::default_wgpu_setup()` calls
   `egui_wgpu::WgpuSetupCreateNew::without_display_handle()` and installs a
   `native_adapter_selector` that **sorts candidates to prefer software rasterizers**
   (Metal < Vulkan < Dx12 < Gl), explicitly commented "No display handle needed for headless
   testing — we don't present to a window."
2. Empirical: while `cargo test --test snapshot` ran, a poller
   (`gates\ps\watch.py`) sampled the full top-level window list every 250 ms.
   `new_windows=0`, `conhost windows seen: 0`. Nothing appeared on any monitor, and no
   console was created (the test process is a console app under `cargo test`, but it never
   creates a *window* — `conhost` only shows up when a console is attached to a visible
   window; none was observed).

So kittest needs no GPU in practice (it will pick WARP/Dx12 or lavapipe if that is all that
exists) and needs no display at all.

### Determinism

Same test, snapshot regenerated 5 times with `UPDATE_SNAPSHOTS=1`:

```
run1 sha256=74eceaaf451084add17a8d9560c7a6b7d562e8e43bdcf3b25437ae69337f76c4 size=16152
run2 … identical …
run3 … identical …
run4 … identical …
run5 … identical …
```

Then three runs *without* `UPDATE_SNAPSHOTS`: `test result: ok. 1 passed` each time
(0.58 s / 0.57 s / 0.68 s). **Deterministic on this machine, byte-for-byte.**

Caveat to carry into CI: this is one machine, one GPU-stack, one egui version. The usual
sources of drift remain (different adapter → different AA/rasterisation, font fallback
differences, egui version bumps). Pin the egui/egui_kittest version exactly and treat a
snapshot diff on a *different* machine as "re-baseline there", not "the UI broke".

### insta / snapshot integration

**`insta` is not used.** egui_kittest has its own snapshot store, and the env var is
`UPDATE_SNAPSHOTS=1` (not `INSTA_UPDATE`). Layout:

```
tests/snapshot.rs                       harness.snapshot("snapshot_after_two_clicks")
tests/snapshots/snapshot_after_two_clicks.png        committed baseline
tests/snapshots/snapshot_after_two_clicks.new.png    written every run
tests/snapshots/snapshot_after_two_clicks.diff.png   written on mismatch
tests/snapshots/snapshot_after_two_clicks.old.png    backup when UPDATE_SNAPSHOTS=1
```

`UPDATE_SNAPSHOTS` accepts values parsed at `snapshot.rs:391` (unset/`1`/…); any unsupported
value panics with `Unsupported value for UPDATE_SNAPSHOTS`. Failure message points at
`Run UPDATE_SNAPSHOTS=1 cargo test --all-features to update the snapshots.`
API: `harness.snapshot(name)` (panics on mismatch, result collected and re-panicked on drop)
or `harness.try_snapshot(name)`; `snapshot_options`/`try_snapshot_options` for a custom
`SnapshotOptions` (e.g. `output_path`, threshold).

Interaction API that worked (kittest 0.5.0 underneath):

```rust
let mut harness = Harness::new_ui_state(|ui, app: &mut App| app.ui(ui), App::new());
harness.run();
harness.get_by_label("+1").click();
harness.run(); harness.run();               // second run settles the repaint
assert_eq!(harness.state().count, 1);       // Harness<App> -> &App
```

`Harness::new_ui(...)` gives `Harness<()>` (no state) — use `new_ui_state` when you need to
assert on app state. Note `run()` twice after a click: egui needs the extra frame for the
click to be processed and then re-laid-out.

---

## 4. Process-level smoke test

Binary `gates\guiprobe\src\smoke.rs`, built as `[[bin]] name = "smoke"`, first line
`#![windows_subsystem = "windows"]`. Zero dependencies — raw `extern "system"` FFI in
`src/win.rs` (keeps the build at ~1.6 s and avoids pulling `windows`/`winapi`).

What it does: `RegisterClassW` → `CreateWindowExW` **already at (-3000, 0)** with
`WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE` → `SetWindowPos(..., SWP_NOACTIVATE|SWP_NOZORDER|SWP_SHOWWINDOW)`
→ reads back `GetWindowRect` and **`exit(3)` if `right > 0`** (never runs a visible window)
→ `SetTimer(hwnd, 1, 500)` → on `WM_TIMER` writes the JSON and `KillTimer`s → on `WM_CLOSE`
`DestroyWindow` → `WM_DESTROY` → `PostQuitMessage(0)` → `exit(0)`.

Driver `gates\ps\smoke_test.ps1` asserts (a) window exists, (b) no console, (c) rect
fully off-screen per Win32, (d) JSON appears, (e) `WM_CLOSE` posted, (f) exit 0 within 3 s.
Console check is three-way: no `ConsoleWindowClass`/`CASCADIA_*` window owned by the pid, no
`conhost.exe` child (`Get-CimInstance Win32_Process -Filter ParentProcessId=…`), and
`AttachConsole(pid)` must fail (it returns `ERROR_INVALID_HANDLE` = 6), plus the binary
self-reports `GetConsoleWindow() == 0`.

Measured run (release build, Win32 calls inlined into the PS process so the numbers are not
polluted by `powershell.exe` startup):

```
launch_ms            366.1
window_found_ms      688.1     class=GuiprobeSmoke  title=guiprobe-smoke
child_conhost        0
attach_console_ok    false      attach_console_err=6 (ERROR_INVALID_HANDLE)
rect                 Left=-3000 Top=0 Right=-2520 Bottom=320   offscreen=true
app_reported_ready_ms 642.7     (500 ms timer + window creation)
app_reported_console  0
close_posted_ms     2061.7
exit_ms             2134.6     -> 72.9 ms from WM_CLOSE to process gone
exit_code            0
total_ms            2138.9
PASS
```

`rect` from Win32 and `rect` self-reported by the app agree exactly (-3000…-2520), which is
the point: placement is proven by `GetWindowRect`, not by the `SetWindowPos` call.

Costs worth knowing: `Start-Process -PassThru` ≈ 366 ms; the `Add-Type` that compiles the
P/Invoke block ≈ 0.4 s **and must happen before you start the stopwatch**; a single
`Get-CimInstance Win32_Process` is ~1 s (that is the gap between `app_reported_ready_ms`
643 ms and `artifact_ms` 1840 ms). An earlier version that shelled out to
`powershell -File win.ps1` per check reported `total_ms` 18578 ms — **don't do that**; inline
the P/Invoke.

### The focus-theft result that changes the smoke design

With `WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`, `foreground_at_ready` was
`{"hwnd":42146174,"title":"BaoCode","class":"FLUTTER_RUNNER_WIN32_WINDOW"}` — i.e. the
user's window was still foreground while our window was visible off-screen. **`WS_EX_NOACTIVATE`
is what makes an off-screen window free**; position alone is not enough (see §5).

---

## 5. Focus stealing — verdict

Probe `gates\guiprobe\src\focus.rs`, an **activatable** window (deliberately *without*
`WS_EX_NOACTIVATE`) at (-3000, 0, -2520, 320), counting `WM_ACTIVATE`, `WM_SETFOCUS`,
`WM_MOUSEACTIVATE` and `WM_LBUTTONDOWN`. Driver `gates\ps\focus_run.ps1` records
`GetForegroundWindow` before/after and restores the user's window afterwards.

```
cursor before [508,606] -> after [0,122]
step                                fg_hwnd     act focus clicks mouseact  fg_title
baseline                            3605962      1    1     0      0       guiprobe-focus
PostMessage(WM_LBUTTONDOWN/UP)      3605962      1    1     1      0       guiprobe-focus
SendInput(abs, -2900,120)           42146174     2    1     1      0       BaoCode
SetForegroundWindow                 3605962      3    2     1      0       guiprobe-focus
AttachThreadInput+SetFocus          3605962      3    2     1      0       guiprobe-focus
```

Read the `baseline` row first: the probe window was **already** foreground
(`act=1, focus=1`) before any input was sent. **Creating a `WS_VISIBLE` window activates it
even at x=-3000.** Off-screen position does not protect you; the window manager does not
care that no monitor covers the rect. This is the single most important result here — it
means "we place it off-screen" is *not* a focus-safety argument.

Per technique:

* **`PostMessage(hwnd, WM_LBUTTONDOWN/UP)`** — `clicks=1`, and `fg_hwnd` did not change.
  It injects straight into the target's message queue, bypassing the input system and the
  hit-test/activation path entirely. `mouseact=0`: `WM_MOUSEACTIVATE` is never sent.
  **Safe, and it does not move the user's cursor.**
* **`SendInput` with absolute coordinates at the off-screen rect** — **impossible, and it
  backfired.** `fg_hwnd` became `42146174` = **BaoCode, the user's own window**, and the
  cursor jumped from (508,606) to **(0,122)**. The absolute coordinate is normalised
  against the virtual desktop (which starts at x=0 here), so `-2900` clamped to `x=0` and
  the synthetic click landed on the user's editor. This is worse than "doesn't work": it
  **delivers real clicks to the user's screen**. `SetCursorPos`/`SendInput` are permanently
  disqualified for off-screen windows on this machine.
* **`SetForegroundWindow(hwnd)`** — steals focus, as documented (`act` 2→3). Never call it.
* **`AttachThreadInput` + `SetFocus`/`SetActiveWindow`** — keeps focus on the probe (it was
  already there), `focus` 1→2. This is the classic bypass for foreground-lock; it works and
  is therefore also disqualified.

### Plainly stated

> A test **can** deliver input to an off-screen window without touching the user's
> foreground window — but **only** by `PostMessage`-ing synthetic window messages (and
> `PostThreadMessage`/UIA's `Invoke` pattern, which is the same idea). It **cannot** do so
> through `SendInput`, `SetCursorPos`, `SetForegroundWindow`, or `AttachThreadInput`; those
> either steal focus by construction or, in the `SendInput` case, leak the click onto the
> user's monitor because negative coordinates are clamped into the virtual desktop.
>
> Corollary: the window must be created with `WS_EX_NOACTIVATE` (and shown with
> `SW_SHOWNOACTIVATE`/`SWP_NOACTIVATE`). Without it, merely creating the off-screen window
> steals focus before your first assertion runs.

A `PostMessage`-driven test also cannot exercise anything that depends on real cursor
position, hover, drag, IME, or raw input — those are unreachable off-screen. That is the
boundary the architecture below is drawn around.

---

## 6. Recommended E2E architecture

Two tiers, split by what each can actually observe. The rule: **the real `App` is driven
in-process by kittest; the process-level test only proves startup/IPC/shutdown.** Never try
to drive the real app through synthetic Win32 input.

```
music-rust/
  Cargo.toml                     # [workspace] members = ["crates/app","crates/core","crates/platform"]
  crates/core/                   # playback pipeline, queue, persistence -- no egui types
    src/lib.rs
    src/player.rs                # real decode/output via the platform trait
    src/store.rs                 # real persistence (SQLite/JSON on disk)
  crates/app/
    src/lib.rs                   # pub struct App { player: Player, store: Store, ... }
    src/ui.rs                    # impl App { pub fn ui(&mut self, ui: &mut egui::Ui) }
    src/main.rs                  # #![windows_subsystem = "windows"] eframe shell, ~40 lines
  crates/app/tests/
    interaction.rs               # Harness::new_ui_state(|ui, app| app.ui(ui), App::new_offline())
    snapshot.rs                  # harness.snapshot("...")
    snapshots/*.png              # committed baselines
  crates/platform/tests/
    smoke.rs                     # ignored by default; spawns the real exe
  xtask/ or tool/
    verify.ps1                   # the only entry point CI calls
    gate_cov.ps1
    smoke_test.ps1
    coverage-whitelist.txt       # crates/core/src/*.rs  (100%), NOT ui.rs
```

Key seam: `App::ui(&mut self, ui: &mut egui::Ui)` must not mention `eframe`, `Frame`, or a
window handle. `main.rs` owns the eframe boilerplate and calls `app.ui`. That single
signature is what lets kittest drive the *real* app object — same `Player`, same `Store`,
same state machine — with no window.

**Tier 1 — kittest, in-process (the bulk of E2E).**
`App::new_offline()` wires the real `Player` against a real temp-file `Store` and a
`NullAudioSink` implementing the same `AudioSink` trait as WASAPI. Covers: real app logic,
real persistence (files on disk, reopened and asserted), real playback *pipeline* (decode →
queue → position/seek/stop state transitions) with the device boundary swapped. Adds
interaction (`get_by_label`/`get_by_role` + `click`/`type_text`) and one snapshot per
screen. No window, no focus, no GPU dependency, deterministic (5/5 identical here).
This is where "does pressing Next at the end of the queue wrap and persist the new index"
lives — the bug class line coverage misses.

**Tier 2 — process smoke, out-of-process (thin).**
The real `.exe`, `#![windows_subsystem = "windows"]`, `WS_EX_NOACTIVATE`, created at
(-3000,0), JSON heartbeat + `WM_CLOSE`. Asserts only: the binary starts, the window is
provably off-screen, no console exists, the IPC/heartbeat file appears, `WM_CLOSE` exits 0
within 3 s. Optionally a second variant that starts with a real WASAPI device and asserts
the pipeline reaches `Playing` (reported through the JSON, not through the UI). **Do not**
assert UI content here and **do not** send `SendInput`.
If you need to poke the running process, use a named-pipe/JSON-RPC control channel
(`--control-pipe \\.\pipe\music-rust-test-<pid>`) rather than window messages: it is
focus-free, observable, and survives the window being `WS_EX_NOACTIVATE`.

**Tier 3 (deliberate, human-gated)** — the only place a visible window is allowed: secondary
monitor (2048..3328, 0..800), `SWP_NOACTIVATE`, `PrintWindow` for artifacts, run manually.

### Exact commands `verify.ps1` would run

```powershell
# 0. preflight: disk, toolchain, no stale probes
if ((Get-PSDrive C).Free -lt 8GB) { throw "less than 8 GB free on C: -- rustc will fail" }
cargo --version; rustup component list --installed | Select-String llvm-tools

# 1. build + unit/integration tests (fast, no coverage)
cargo test --workspace --all-targets

# 2. Tier 1: kittest interaction + snapshots (headless, no window)
cargo test -p music-app --test interaction --test snapshot
#    re-baseline deliberately, never in CI:
#    $env:UPDATE_SNAPSHOTS=1; cargo test -p music-app --test snapshot; Remove-Item Env:UPDATE_SNAPSHOTS

# 3. coverage: lcov artifact + aggregate floor
cargo llvm-cov --workspace --lcov --output-path target\coverage\lcov.info
cargo llvm-cov --workspace --fail-under-lines 70      # coarse backstop only

# 4. per-file 100% gate on the logic modules
powershell -NoProfile -ExecutionPolicy Bypass -File tool\gate_cov.ps1 `
  -Lcov target\coverage\lcov.info -Whitelist tool\coverage-whitelist.txt

# 5. Tier 2: off-screen process smoke (the only thing that runs the real exe)
cargo build -p music-app --release
powershell -NoProfile -ExecutionPolicy Bypass -File tool\smoke_test.ps1 `
  -Exe target\release\music-app.exe -Artifact target\smoke\smoke.json
```

Exit codes: 0 pass, 1 gate failure, 2 missing artifact/tool, 3 the binary refused to run
because its own `GetWindowRect` was not off-screen.

`coverage-whitelist.txt` should list `crates/core/src/*.rs` and `crates/app/src/state*.rs`
— **not** `ui.rs`. Let the paint layer be covered by snapshots; a 100% line gate on
immediate-mode paint code is a maintenance tax that measures nothing.

### What each tier cannot do (state this in the test docs)

* kittest: no real audio device, no real window, no GPU presentation path, no IME/hover/drag.
  Snapshot determinism is machine-local — pin versions, re-baseline per machine.
* process smoke: cannot assert UI content without OCR/PrintWindow (fragile), cannot drive
  input without focus theft, and cannot see internal state except through the control pipe.
* Nothing here covers "the window looks right on a real monitor at real DPI" — that stays a
  human review on the secondary display.

---

## Reproduction index

| Artifact | Path (under `…\Temp\music-rust-probe\gates`) |
|---|---|
| 2-crate coverage workspace | `covprobe\` (`lcov.info`, `cov.json`) |
| exactly-90% file fixture | `gate90\` (`lcov90.info`) |
| per-file gate script | `ps\gate_cov.ps1` |
| whitelists (pass / fail) | `wl_pass.txt`, `wl_fail.txt` |
| kittest project | `kittest-probe\` (target deleted to reclaim 2.6 GB) |
| committed snapshot | `evidence\snapshot_after_two_clicks.png` |
| GUI probes (zero-dep FFI) | `guiprobe\src\{win,smoke,focus}.rs` |
| smoke driver / focus driver | `ps\smoke_test.ps1`, `ps\focus_run.ps1` |
| window inventory helper | `ps\win.ps1`, `ps\watch.py` |
| evidence JSON | `evidence\{smoke.json,focus.json}` |

Pre-existing stale off-screen window observed and **left alone** (not started by this work):
class `Window Class`, title `probe-egui-music`, pid 31304, rect (-3000,0,-2086,638).
