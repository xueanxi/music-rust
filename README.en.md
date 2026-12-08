# Mini Music · music-rust

![Platform](https://img.shields.io/badge/platform-Windows%2011%20x64-0078D4?logo=windows11&logoColor=white)
![Rust](https://img.shields.io/badge/rust-1.100-000000?logo=rust&logoColor=white)
[![License](https://img.shields.io/badge/license-MIT-blue)](LICENSE)
[![Memory](https://img.shields.io/badge/RAM-%E2%89%88%2050%20MB-2ea44f)](#quality-and-baselines)

**English** · [简体中文](README.md)

**A low-memory local music player for Windows 11.** Built with Rust + egui as a single ~9 MB
executable — no installer, no background service, no account. Private working set stays around
50 MB, with a library target of 1,000–20,000 tracks.

![Mini Music](docs/assets/screenshot.png)

> Dark UI, playing “一生所爱”. The screenshot is rendered by the real process off-screen and
> captured with `PrintWindow`.

Mini Music does local playback and nothing else: it does not scan entire drives, sit in the
tray, write to the registry, or start a service. Double-click the exe and it runs; close it and
it is gone. Your library, favorites, recently played list, queue, and window geometry resume
where you left off.

The display name is 迷你音乐 (“Mini Music”); `music-rust` is the project name, also used for the
repository, the crates, `music-rust.exe`, and the data directory. **The UI is currently
Simplified Chinese only.**

Current version: `0.1.0`. The v1 feature set is complete, including WAV and WMA support.

## Features

- **Playback** — MP3 / WAV / WMA; play, pause, previous / next, seek, volume and mute;
  shuffle with a shuffle bag (no short-term repeats) and off / all / one repeat modes.
- **Library** — add or remove folders (recursive, never a full-drive scan); background
  rescan on startup; search by title, artist, or album; sort by title, artist,
  file size, or duration; missing files are dimmed and can be cleaned up in one action.
- **Organization** — favorites, recently played (up to 200), a drag-to-reorder play queue,
  follow-the-current-track scrolling, and jump-to-now-playing.
- **Tags and files** — right-click to edit title / artist and write the change back to the
  original MP3, WAV, or WMA; identify a song through AHA Music and write the result back;
  reveal a track in Explorer; delete a track from disk with confirmation.
- **Desktop behavior** — single instance, restore queue, volume, sort order, and window geometry on exit,
  drag a folder onto the window to import, dark Windows 11 title bar, high-DPI and mixed-DPI
  drag handling.
- **Keyboard** — Space play / pause, ↑ / ↓ volume, ← / → previous / next, Esc close dialogs.

## Download and run

**Prebuilt package (recommended)**

Download `music-rust-v0.1.0-windows-x64.zip` from [Releases](../../releases), unzip it anywhere,
and run `music-rust.exe`. It is portable; there is no installer.

**Build from source**

Requirements:

- Windows 11 x64
- [Rust](https://rustup.rs/) — `rust-toolchain.toml` pins 1.100.0 and rustup installs it
- Visual Studio 2022 Build Tools with “Desktop development with C++” and the Windows SDK
- At least 5 GB of free disk space for `target/` and the build cache

```powershell
git clone https://github.com/xueanxi/music-rust.git
cd music-rust
cargo build --release -p music-app
.\target\release\music-rust.exe
```

**First run**

1. Click “添加文件夹” (Add folder) in the top-right corner, or drag a folder onto the window. `.mp3`,
   `.wav`, and `.wma` are collected recursively.
2. Double-click a track to play it. The current view (after filtering) becomes the queue,
   starting at that row.
3. Data directory: `data\` next to the exe when writable, otherwise
   `%LOCALAPPDATA%\music-rust\data\`. It holds `library.json`, `state.json`, and
   `music-rust.log`.
4. Uninstall by deleting the exe and that directory; nothing else is left behind.

## Keyboard shortcuts

| Key | Action |
|---|---|
| Space | Play / pause (when focus is not in a text field) |
| ↑ / ↓ | Volume − / + 5 |
| ← / → | Previous / next track |
| Enter | Play the selected row |
| Esc | Close popup / cancel dialog |
| Tab | Move focus between sidebar, search, list, and transport |

Mouse: click to select, double-click to play, right-click for “rename / identify / reveal”,
and drag queue rows to reorder.

## Data and privacy

- **Fully local** — library and playback state live in the data directory above. No account,
  no telemetry, no auto-update.
- **The only network feature is “identify song”** — only when you explicitly invoke it does
  the current audio file get uploaded to AHA Music's public quick endpoint (no login).
  Otherwise the app makes no network requests.
- **Removing a folder is not deleting files** — it only drops library records and their
  favorites. Only the trash button on a row deletes the file from disk, after confirmation.

## Environment variables

For debugging and automation; normal use needs none of them.

| Variable | Purpose |
|---|---|
| `MUSIC_DATA_DIR` | Override the data directory (tests) |
| `MUSIC_AUDIO=null` | Do not open an audio device (silent, full decode still runs) |
| `MUSIC_WINDOW_POS=x,y` | Force the window's top-left corner (physical pixels) |
| `MUSIC_LOG` | tracing filter, e.g. `music_app=debug` |
| `MUSIC_PERF=1` | Log frame timings and click-to-sound / seek latency |

The E2E-only hooks (`MUSIC_E2E_DUMP`, `MUSIC_E2E_AUTOPLAY`) are documented in
[docs/testing.md](docs/testing.md) §6.

## How it is built

```text
crates/
├── music-core      Pure logic: library, queue, playback state machine, scan orchestration,
│                   JSON persistence — no OS or UI dependencies
├── music-codec     Decoding and tags: Symphonia (MP3 / WAV), ID3 / RIFF INFO / ASF read-write
├── music-platform  Win32 glue: WASAPI, Media Foundation (WMA), single instance, dark title
│                   bar, file dialogs, reveal-in-Explorer
└── music-app       egui UI, thread wiring, event loop (bin: music-rust)
tools/              Verification, coverage, memory, and performance scripts (PowerShell 5.1)
docs/               Decisions, architecture, UI, testing, and baseline records
```

A few deliberate choices:

- **Immediate-mode UI with a virtualized table** — egui's `TableBuilder` lays out only visible
  rows, so 5,000 tracks still scroll smoothly.
- **Bounded decode buffer** — playing a whole track does not grow memory at the PCM rate;
  a unit test guards that invariant.
- **Capped glyph atlas** — rebuild above 4 MiB so browsing thousands of CJK glyphs cannot grow
  the atlas without bound.
- **Verifiable dependency direction** — `music-core` cannot depend on egui / windows /
  symphonia; `music-app/tests/dep_guard.rs` enforces the whitelist through `cargo metadata`.
- **Recoverable persistence** — atomic JSON writes with `.bak` fallback. The JSON library
  targets 20,000 tracks; beyond that, swap in SQLite (the `Repository` seam already exists).

## Quality and baselines

The project keeps “it runs” and “it is verified” separate: every number below has a script and
a record behind it.

- **Tests** — `cargo test --workspace`; the global line-coverage gate is ≥ 90%, with the most
  recent committed baseline at **91.51%** (6,251 lines).
- **Whitelist** — 7 core `music-core` files must each stay at 100% line coverage.
- **E2E** — 8 process-level scenarios launch the real exe, driven by snapshot files, with the
  window always off-screen.
- **Performance** (i7-12700H, release, off-screen, 5,000 tracks) — cold start 359 ms,
  scan 749 ms, click-to-sound 100 ms, seek 32 ms, save 24 ms.
- **Memory** — target ≤ 50 MB steady / ≤ 80 MB peak. Measured: 48.14 MB steady and 51.02 MB
  peak for an empty 900×600 library; 50.18 MB steady and 52.89 MB peak for 4,049 tracks at
  720×480 and 125% scaling. The final baseline after the 4 MiB atlas cap still needs a re-run.

Full records: [docs/memory-log.md](docs/memory-log.md) and [docs/perf-log.md](docs/perf-log.md).

## Building and verifying

```powershell
tools/verify.ps1            # fmt + clippy + test
tools/verify.ps1 -Full      # the above + coverage gate
tools/verify.ps1 -E2E       # 8 process-level E2E scenarios
tools/verify.ps1 -Mem       # memory baseline (off-screen)
tools/perf.ps1              # five performance budgets
```

- Coverage needs `cargo install cargo-llvm-cov`.
- Some codec golden tests need a local `raw/test2.mp3` (not committed); they skip when the file is absent.
- If PowerShell blocks the script, run `powershell -NoProfile -ExecutionPolicy Bypass -File tools/verify.ps1`.
- `verify.ps1` checks for at least 5 GB free on the `target/` drive before invoking Cargo.
- Automated tests, debugging, and benchmarks must never place a window where the user can see
  it. The full rules are in [AGENTS.md](AGENTS.md).

## Documentation

| Document | Contents |
|---|---|
| [docs/decisions.md](docs/decisions.md) | Product and technical decisions, rejected alternatives (with measurements), known risks |
| [docs/architecture.md](docs/architecture.md) | Crate layout, core traits, data model, threading, memory accounting, on-disk formats |
| [docs/ui.md](docs/ui.md) | Layout, colors, typography, interactions, empty states |
| [docs/testing.md](docs/testing.md) | Test layers, coverage gates, E2E scenarios, memory protocol, definition of done |
| [docs/memory-log.md](docs/memory-log.md) | Idle and in-playback memory records |
| [docs/perf-log.md](docs/perf-log.md) | Cold start, scan, click-to-sound, seek, save history |
| [docs/manual-checks.md](docs/manual-checks.md) | Checks that need a human on the secondary monitor |
| [AGENTS.md](AGENTS.md) | Hard rules for agents (test windows must never reach the user's screen) |

The design documents are currently written in Chinese.

## Scope and non-goals

Windows 11 x64 only — no Windows 10, no ARM64. Deliberately excluded: cover art, lyrics, EQ,
volume normalization, tray icon, global hotkeys, m3u, pinyin search, localization, auto-update,
file associations, multi-select, column resizing, custom themes. The only online feature is
AHA Music quick identification.

## Known limitations

- The library is a single JSON file, targeting 1,000–20,000 tracks; larger libraries should use
  SQLite.
- Memory and performance figures come from one i7-12700H machine and must be re-measured
  elsewhere.
- AHA Music is a third-party public endpoint and may rate-limit or go away; a failed
  identification never modifies the file.
- The UI is Simplified Chinese only.

## Contributing

Issues and pull requests are welcome. Run `tools/verify.ps1 -Full` before submitting; UI changes
should include an off-screen screenshot. Automated tests and debugging must never put a window
on the user's screen — see [AGENTS.md](AGENTS.md).

## License

[MIT](LICENSE) © 2026 Xue Anxi (xueanxi)

## Credits

[egui / eframe](https://github.com/emilk/egui), [Symphonia](https://github.com/pdeljanov/Symphonia),
[id3](https://github.com/Polochon-street/rust-id3), [windows-rs](https://github.com/microsoft/windows-rs),
and AHA Music for the quick identification endpoint.
