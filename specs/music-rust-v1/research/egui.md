# egui / eframe 0.37.0 de-risking probe — music-rust (Windows 11 x64)

Probe tree: `C:\Users\admin\AppData\Local\Temp\music-rust-probe\egui`
(4 targets: `src/lib.rs` = app, `src/main.rs` = probe runner, `src/bin/apptrait.rs` = minimal App proof,
`tests/kittest.rs` = 4 kittest tests). Nothing in `D:\work\code\github\music-rust` was touched.

Env: Windows 11 26200 x64, rustc/cargo 1.100.0 stable, host x86_64-pc-windows-msvc, 22 cores.
Probe window: `probe-egui-music`, `with_position([-3000.0, 0.0])`, `900x600` logical.
Verified placement: `GetWindowRect = { Left: -3750, Top: 0, Right: -2607, Bottom: 797 }` → `Right <= 0`.
(ppp = 1.25, so -3000 pt = -3750 px; 900x600 logical = 1143x797 physical incl. frame.)

---

## 1. Versions (crates.io, checked 2026-11-30 via api.crates.io)

Latest stable of all four is **0.37.0**; they are a lockstep workspace (0.37.0 released together).

| crate | version | pin |
|---|---|---|
| egui | 0.37.0 | `=0.37.0` |
| eframe | 0.37.0 | `=0.37.0` |
| egui_extras | 0.37.0 | `=0.37.0` |
| egui_kittest | 0.37.0 | `=0.37.0` (dev-dep) |

Mutually compatible by *requirement*, not just by convention — from the registry metadata:

* `eframe 0.37.0` → `egui ^0.37.0`, `egui-winit ^0.37.0`, `egui-wgpu ^0.37.0` (opt), `egui_glow ^0.37.0` (opt), `winit ^0.30.13`, `wgpu ^30.0` (opt)
* `egui_extras 0.37.0` → `egui ^0.37.0` (twice: with/without `default_fonts`)
* `egui_kittest 0.37.0` → `egui ^0.37.0`, `egui_extras ^0.37.0` (features `image`,`http`), `eframe ^0.37.0` (opt), `egui-wgpu ^0.37.0` (opt), `wgpu ^30.0` (opt)

Because `^0.37.0` would also accept a future 0.37.1 with a different egui, **pin with `=`**.

```toml
[dependencies]
egui = "=0.37.0"
eframe = { version = "=0.37.0", default-features = false, features = ["glow", "accesskit", "default_fonts"] }
egui_extras = "=0.37.0"
memmap2 = "0.9"
image = { version = "0.25", default-features = false, features = ["png"] }

[dev-dependencies]
egui_kittest = { version = "=0.37.0", features = ["snapshot", "eframe"] }

[profile.release]
opt-level = 2
debug = false
```

eframe feature notes: `default = [accesskit, clipboard, default_fonts, links, system_fonts, wayland, web_screen_reader, wgpu, winit/default, x11]`.
For a Windows-only app: `default-features = false` + `["glow"|"wgpu", "accesskit", "default_fonts"]`.
`egui_kittest` features: `eframe`, `snapshot` (pulls dify/image/open/tempfile), `wgpu`, `x11`, `video`.

---

## 2. eframe 0.37 `App` trait — the prior probe was RIGHT

`src/epi.rs:152`:

```rust
pub trait App {
    /// optional; called before each `ui`, and while hidden
    fn logic(&mut self, ctx: &egui::Context, frame: &mut Frame) {}

    /// REQUIRED. The given `egui::Ui` has no margin or background color.
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut Frame);

    fn save(&mut self, _storage: &mut dyn Storage) {}
    fn on_exit(&mut self, _gl: Option<&glow::Context>) {}   // cfg(feature="glow")
    // ...
}
```

There is **no `update(&mut self, ctx, frame)`** in 0.37 — `ui()` is the only required method.
Consequences that bit the probe:

* **`SidePanel` / `TopBottomPanel` no longer exist.** They were merged into `egui::Panel`:
  `Panel::left(id) / right / top / bottom` with `.exact_size(f32)`, `.default_size`, `.size_range`,
  `.resizable`, `.frame`, `.show_separator_line`, and `.show(ui, |ui| …)` (takes the root `Ui`
  directly — `.show_inside` still exists but is redundant). `CentralPanel::no_frame()`/`::default_margins()`.
* `Frame::winit_window() -> Option<&Arc<winit::window::Window>>` exists if you need the HWND from
  inside the app; otherwise `FindWindowW(None, title)` from another thread works.

Minimal complete, compiling binary (`src/bin/apptrait.rs`, builds against the pin):

```rust
#![windows_subsystem = "windows"]

struct A { n: u32 }

impl eframe::App for A {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        ui.label(format!("hi {}", self.n));
    }
}

fn main() {
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("apptrait")
            .with_position([-3000.0, 0.0])
            .with_inner_size([300.0, 200.0])
            .with_min_inner_size([200.0, 120.0])
            .with_icon(egui::IconData::default()),   // default icon, not egui's branded one
        ..Default::default()
    };
    let _ = eframe::run_native("apptrait", opts, Box::new(|_cc| Ok(Box::new(A { n: 0 }))));
}
```

* `run_native(app_name: &str, NativeOptions, AppCreator<'_>) -> eframe::Result`
  where `AppCreator = Box<dyn FnOnce(&mut CreationContext<'_>) -> Result<Box<dyn App>, Box<dyn Error + Send + Sync>>>`.
  Return `Ok(Box::new(app))` — 0.36+ changed this from returning the app directly.
* `NativeOptions { viewport, renderer, multisampling, depth_buffer, stencil_buffer, run_and_return, .. }`
  (+ `centered`, `persist_window`, `event_loop_builder`, `window_builder`, …).
* `ViewportBuilder::with_position([f32;2])`, `with_inner_size`, `with_min_inner_size`, `with_icon(IconData)`,
  `with_decorations(bool)` are all present and take `impl Into<...>`.
  **`with_position` is honored by winit even for negative, off-screen coordinates** — proven above.
* With `#![windows_subsystem = "windows"]` there is no console; if `run_native` fails you get no output,
  so log to a file and `std::process::exit(1)`.

---

## 3. Fonts — mmap msyh.ttc with **zero bytes copied**

0.37 switched epaint from `ab_glyph` to **skrifa** and introduced an owned-blob API. `epaint::text::FontData`:

```rust
pub type Blob = Arc<dyn AsRef<[u8]> + Send + Sync>;

pub struct FontData { pub font: Blob, pub index: u32, pub tweak: FontTweak }

impl FontData {
    pub fn from_static(font: &'static [u8]) -> Self;   // borrows, no copy
    pub fn from_owned(font: Vec<u8>) -> Self;          // copies 19 MB into private WS  ← avoid
    pub fn from_blob(font: Blob, index: u32) -> Self;  // ← use this with a mapped file
}
```

`FontFace` holds the `Blob` as `self_cell` owner and `skrifa::FontRef<'a>` borrows from it
(`epaint/src/text/font_face.rs`), so the font file is **never copied**. `FontDefinitions.font_data`
is `BTreeMap<String, Arc<FontData>>`, and `.ttc` collections are selected with `index`.

Working code (`src/lib.rs`):

```rust
pub struct MmapBlob(pub memmap2::Mmap);
impl AsRef<[u8]> for MmapBlob { fn as_ref(&self) -> &[u8] { &self.0 } }

pub fn install_msyh(ctx: &egui::Context, index: u32) -> Result<usize, String> {
    let file = std::fs::File::open(r"C:\Windows\Fonts\msyh.ttc").map_err(|e| e.to_string())?;
    let len  = file.metadata().map_err(|e| e.to_string())?.len() as usize;
    let mmap = unsafe { memmap2::Mmap::map(&file) }.map_err(|e| e.to_string())?;
    let blob: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(MmapBlob(mmap));

    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert("msyh".to_owned(), Arc::new(egui::FontData::from_blob(blob, index)));
    fonts.families.get_mut(&egui::FontFamily::Proportional).unwrap().insert(0, "msyh".into());
    fonts.families.get_mut(&egui::FontFamily::Monospace).unwrap().insert(0, "msyh".into());
    ctx.set_fonts(fonts);
    Ok(len)
}
```

Measured: `msyh.ttc` = 19,704,352 bytes; **private WS before `set_fonts` 45.6 MB → after 45.6 MB (delta 0.0 MB)**.
Screenshot proof of Chinese: `out/shot_initial.png` (夜曲 / 晴天 / 红豆 / 富士山下 / 起风了 / 演员 / 成都 /
光年之外 / 平凡之路 / 海阔天空 … all correctly shaped; 音乐库 / 全部歌曲 / 收藏 / 播放队列 / 已导入 5000).

Gotchas:
* `msyh.ttc` is a collection: index 0 = Microsoft YaHei, index 1 = Microsoft YaHei UI. Index 0 verified.
* Putting msyh **first in Monospace too** shadows egui's emoji/icon glyph font: `⏸`/`▶` rendered as tofu boxes
  in the first screenshot. Prefer `.append`/`.push` for Monospace, or use text labels (probe now uses 播放/暂停).
* `from_static` requires a `&'static [u8]`; if you `Box::leak(mmap)` you get that but you can never unmap.
  `from_blob` is strictly better.
* Atlas cost: **16384x32 = 2.00 MB** (`ctx.fonts(|f| f.font_image_size())`) with ~200 distinct CJK glyphs
  on screen. egui 0.37 uses a wide, short strip atlas, not 2048². So the font atlas is *not* a memory problem.
* If the file is missing, log and fall back to defaults (`FontDefinitions::default()` + system_fonts feature).

---

## 4. Virtualized table — TableBuilder is the right tool

`egui_extras::TableBuilder` exists and is virtualized at 0.37: `body.rows(height, 5000, |row| …)` only lays
out the rows intersecting the clip rect (~12 for a 464 px viewport at 40 px). `Table`/`TableBody` are the
same API (`TableBuilder::header()` → `Table::body()`).

```rust
let mut tbl = egui_extras::TableBuilder::new(ui)
    .striped(true)
    .resizable(false)
    .sense(egui::Sense::click())
    .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
    .column(egui_extras::Column::remainder().at_least(200.0).clip(true))
    .column(egui_extras::Column::exact(150.0).clip(true))
    .column(egui_extras::Column::exact(70.0));
if offset > 0.0 { tbl = tbl.vertical_scroll_offset(offset); }   // programmatic scroll

let out = tbl
    .header(28.0, |mut hr| {
        hr.col(|ui| { if ui.add(Label::new("标题 ▲").sense(Sense::click())).clicked() { new_sort = Some(SortKey::Title); } });
        /* … */
    })
    .body(|body| {
        body.rows(40.0, order.len(), |mut row| {
            let i = row.index();
            let song = &rows[order[i]];
            row.set_selected(selected == Some(order[i]));
            row.col(|ui| { ui.add(egui::Label::new(RichText::new(&song.title).size(13.0)).truncate().sense(Sense::click())); });
            /* artist, duration(monospace) */
        });
    });
```

* Ellipsis: `egui::Label::truncate()` (no argument) + `Column::clip(true)`.
* 40 px rows: pass `40.0` as the row height (that is height *without* item spacing; add
  `spacing.item_spacing.y` if you need exactly 40 px pitch).
* **Click-to-select gotcha**: `TableRow::response()` is documented as "a union of the Responses of the
  cells added to the row" — with plain `ui.label()` cells (hover-only sense) it is **never `clicked()`**.
  Give at least the cells a `Sense::click()` (probe does all three) or `ui.interact()` your own row rect.
* Sorting: build `Vec<usize>` of indices, `sort_by` on the key, `reverse()` for descending — never re-sort
  the 5000 structs per frame; cache the order.
* Perf, release, 10 s continuous programmatic scroll through all 5000 rows (200 000 px of content,
  `content_size.y = 214 997`):
  **frame CPU mean 0.310 ms, p50 0.267 ms, p95 0.578 ms, max 0.949 ms** (264 frames).
  Debug build: mean 2.72 ms, p95 6.79 ms, max 34.6 ms. Both are far under 15 ms.
  `ScrollArea::show_rows` would work too, but you would hand-roll the header, column widths and striping —
  no reason to, TableBuilder's virtualization is already O(visible).

---

## 5. Input

* **Space** (works, proven in kittest):
  ```rust
  pub fn space_toggles(ctx: &egui::Context, playing: &mut bool) -> bool {
      let focus = ctx.memory(|m| m.focused());           // don't steal Space from the search box
      if focus.is_none() && ctx.input(|i| i.key_pressed(egui::Key::Space)) {
          *playing = !*playing; return true;
      }
      false
  }
  ```
* **Tab traversal** is built in (`ui` widgets are focusable; `ctx.memory(|m| m.focused())`),
  no code needed. `Key::Tab` moves focus, Shift+Tab reverses; `TextEdit` participates automatically.
* **Dropped files** — API changed in 0.37: `i.raw.dropped_files` is `Vec<Arc<dyn DroppedFile>>`,
  and fields became methods:
  ```rust
  for f in ctx.input(|i| i.raw.dropped_files.clone()) {
      let path: &std::path::Path = f.path();     // &Path, NOT Option<PathBuf> anymore
      let is_dir = path.is_dir();
      let _bytes = f.bytes();                    // Result<Vec<u8>, String> — reads the file, skip for folders
  }
  let n = ctx.input(|i| i.raw.hovered_files.len());   // hover preview, same `Arc<dyn DroppedFile>` shape
  ```
  Compiles against 0.37 (this is the verified part). **Whether Windows eframe delivers directories:** winit
  delivers every dropped shell item as a `PathBuf`, including directories, and egui forwards them unfiltered —
  but I could not perform a real drag-and-drop on this machine (it would mean touching the user's desktop),
  so **treat "directories arrive as paths" as UNVERIFIED-BY-MEASUREMENT**; guard with `path.is_dir()` and
  recurse yourself. `hovered_files` fires continuously while dragging over the window (it is not a one-shot),
  so use it only for the overlay; dedupe or you will log/flood per frame. `bytes()` on a directory returns
  `Err`, another reason to check `is_dir()` first.

---

## 6. egui_kittest 0.37 — works headless, no display, no GPU

```rust
use egui_kittest::{Harness, kittest::Queryable as _};

let mut h = Harness::new_eframe(|cc| ProbeApp::new(cc));  // the REAL eframe::App
h.run();                                                  // run until settled
h.get_all_by_label("夜曲 08").next().unwrap().click();    // a11y-label query + synthetic click
h.key_press(egui::Key::Space);                            // synthetic key
h.run();
assert!(h.state().playing);                               // &State back out
```

* Constructors: `Harness::new_ui(fn(&mut Ui))`, `new_ui_state(fn(&mut Ui,&mut S), S)`, `new_eframe(fn(&mut CreationContext) -> S)`
  where `S: eframe::App`. Also `Harness::builder()` → `with_size`, `with_theme`, `with_pixels_per_point`,
  `with_max_steps`, `allow_missing_glyphs`, `with_accessibility_check`, `with_os`, `renderer(...)`, `wgpu()`.
* Measured: **4 tests, 0.14 s total, no window, no display, no GPU, no accesskit adapter needed**.
  `Harness::step_impl` asserts on `platform_output.accesskit_update` → egui's `accesskit` feature must be on
  (egui_kittest turns it on for you; `expect("AccessKit was disabled")` if not).
* Gotchas found:
  * Only *visible* rows exist in the tree (a 5000-row table exposes ~12) — query a row you know is on screen.
  * The same text can appear **twice** (sizing pass + real pass): `get_by_label` panics with
    "Found two or more nodes matching the query". Use `get_all_by_label(..).next()`.
  * `h.run()` panics with `ExceededMaxSteps` if your app calls `request_repaint()` unconditionally
    (my probe does) — gate the driver loop behind an env var in tests (`PROBE_TEST=1`).
* **Snapshots: you need BOTH `snapshot` AND `wgpu`.** `snapshot` only adds `dify`/`image`/`tempfile` and the
  comparison logic; the *renderer* comes from the `wgpu` feature (`LazyRenderer::default()` →
  `WgpuTestRenderer`). With `features = ["snapshot"]` alone, `harness.snapshot("x")` panics with:

  ```
  No default renderer available. Enable the wgpu feature or set one via HarnessBuilder::renderer
  ```

  (Proven by `tests/kittest.rs::snapshot_without_wgpu_panics`, a `#[should_panic(expected = "No default renderer available")]` test.)
  So: `egui_kittest = { version = "=0.37.0", features = ["snapshot", "wgpu", "eframe"] }`, or supply your own
  `TestRenderer`. Images land in `tests/snapshots/{name}.png` (+ `.new.png` / `.diff.png`).
* **Deterministic text across machines: not verified** — that needs the wgpu renderer, which I could not build
  (see §8). Expect it to be deterministic only if you ship the same font (msyh is a Windows system font whose
  version varies by build) *and* pin `pixels_per_point` via `with_pixels_per_point(1.0)`. Treat snapshot tests
  as "same OS image only" unless you bundle a font.

---

## 7. accesskit / UIA — real UIA tree, readable off-screen and unfocused. E2E is viable.

* eframe's `accesskit` feature (on by default) → `egui-winit` `init_accesskit()` → `accesskit_winit::Adapter`
  → on Windows `accesskit_windows::SubclassingAdapter` (a `SetWindowSubclass` on the HWND).
* The tree is **lazy**: `SubclassingAdapter` starts `State::Inactive`; it only becomes active when a UIA client
  sends `WM_GETOBJECT`, at which point `ActivationHandler::request_initial_tree` runs and egui is asked for a
  tree. Until then `update_if_active()` is a no-op — so accesskit costs ~0 when nobody is listening.
* **Measured, cross-process, window fully off-screen at x = -3750 and never focused** (PowerShell +
  `UIAutomationClient`, i.e. the OS UIA stack, not a mock):

  ```
  hwnd=44901042
  root: name='probe-egui-music' type=ControlType.Window
  descendants=59
    ControlType.Text   | 音乐库
    ControlType.Button | 全部歌曲
    ControlType.Button | 收藏
    ControlType.Button | 播放队列
    ControlType.Text   | 已导入 5000
    ControlType.Button | 播放
    ControlType.Text   | 未选择
    ControlType.Text   | 0:42
    ControlType.ProgressBar |
    ControlType.Text   | 5:00
    ControlType.Text   | 已暂停 (Space)
    ControlType.Edit   |
    ControlType.Text   | 5000 首
    ControlType.Text   | 标题 ▲ / 艺人 / 时长
  ```

* **Input without focus stealing — proven.** From the same external process:

  ```
  buttons=4   (全部歌曲 / 收藏 / 播放队列 / 播放)
  invoking: 播放   focus=False
  texts after: … 播放中 (Space) …      ← the app's own state changed
  ```
  `InvokePattern.Invoke()` on the off-screen, unfocused button flipped play/pause. No `SetForegroundWindow`,
  no `SetFocus`, `HasKeyboardFocus = False`. This is the E2E strategy: **UIA tree read + pattern invoke, both
  focus-free**; only raw keyboard/mouse synthesis needs focus (skip it, use patterns).
* Rust crates to drive it from a test process: **`uiautomation`** (safe COM wrapper over `IUIAutomation`,
  supports `find_element`, `InvokePattern`, `ValuePattern`, no focus APIs needed) or the `windows` crate's
  `Win32::UI::Accessibility` (`IUIAutomation`). Either can be a dev-dependency of the test binary; they talk
  to the OS, so they see the accesskit tree exactly like Inspect.exe does. There is no "drive accesskit
  in-process from another process" crate — accesskit is server-side only.
* Gotchas: nodes need names (`ui.label` gives `ControlType::Text`; a bare `ui.add(Label)` inside a table cell
  also works, but the *row* itself is not a named control unless you add `.on_hover_text`/`labelled_by` or an
  explicit `WidgetInfo`). In the dump the table rows showed as unnamed nodes past the header — for E2E on rows
  either query by the cell's text node or give rows an accessible label. Also: `HasKeyboardFocus` is false by
  design when off-screen; don't assert on focus.

---

## 8. The combined probe app + memory numbers

One binary does everything (`src/lib.rs` + `src/main.rs`): off-screen window, dark theme, 3-item sidebar,
search box, 5000-row virtualized table with mmapped msyh CJK + Latin text, 40 px rows, ellipsis,
click-to-sort headers, click-to-select rows, bottom transport bar, Space toggle, dropped-files handler,
and **PrintWindow(PW_RENDERFULLCONTENT)** screenshots written to disk.

```rust
#![windows_subsystem = "windows"]

fn main() {
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("probe-egui-music")
            .with_position([-3000.0, 0.0])          // must be in code, never the WM default
            .with_inner_size([900.0, 600.0])
            .with_min_inner_size([700.0, 400.0])
            .with_icon(egui::IconData::default()),
        ..Default::default()
    };
    let r = eframe::run_native("probe-egui-music", opts, Box::new(|cc| Ok(Box::new(ProbeApp::new(cc)))));
    std::process::exit(if r.is_ok() { 0 } else { 1 });
}
```

Screenshot (raw Win32, no desktop capture, works on the **glow** window — not black):

```rust
let ok = PrintWindow(hwnd, mem_dc, 0x0000_0002 /* PW_RENDERFULLCONTENT */);
// created with GetDC(0) -> CreateCompatibleDC -> CreateDIBSection(32bpp, negative height = top-down)
// then BGRA->RGBA and image::RgbaImage::save(png)
```

Measured, **release** build, window off-screen, `\Process(probe)\Working Set - Private` via
`GetProcessMemoryInfo(...).PrivateUsage` in-process (identical to perfmon's counter):

| measurement | value |
|---|---|
| idle private WS, 5 samples | **56.7 / 56.7 / 56.7 / 56.7 / 56.7 MB** (median **56.7 MB**) |
| after `set_fonts` only (no glyphs yet) | 45.6 MB (delta over "before font" = **0.0 MB**) |
| after first screenful of CJK glyphs | 56.7 MB |
| after 10 s scroll to the end of the list | 59.5 MB (working set 167.8 MB — includes file-backed/shared) |
| frame CPU during 10 s scroll | mean 0.310 ms, p50 0.267, p95 0.578, max 0.949 (264 frames) |
| paint rate, off-screen | 26–33 fps (compositor throttles an occluded window; not UI cost) |
| font atlas | 16384×32 = 2.00 MB, ~200 distinct CJK glyphs |
| `msyh.ttc` copied into private WS | **0 bytes** (mmap + `FontData::from_blob`) |

Screenshots (1143×797, PW_RENDERFULLCONTENT, `blank=false` both times):
* `C:\Users\admin\AppData\Local\Temp\music-rust-probe\egui\out\shot_initial.png`
* `C:\Users\admin\AppData\Local\Temp\music-rust-probe\egui\out\shot_scrolled.png`
* `out\shot_native.png` — the same frame via `ViewportCommand::Screenshot(ScreenshotCallback::new(|img: Arc<ColorImage>| …))`
  (new 0.37 API; useful as a backend-independent fallback, but PrintWindow already works).

### Budget verdict: 50 MB private WS is NOT reachable with eframe, at least not with the glow backend

* **Bare eframe 0.37 + glow window containing a single `ui.label("hi")` = 58.9 MB private WS** (3 samples,
  `Get-Process … .PrivateMemorySize64`). That is the floor before any app code, table, font or 5000 rows.
  The full probe measures *lower* (56.7 MB) only because it allocates/settles differently — i.e. the number is
  dominated by the window + OpenGL driver + winit, not by the UI.
* Therefore: **egui/eframe at 0.37 cannot hit a 50 MB private working set on this machine** with glow.
  Options for the design review: (a) raise the budget to ~65–70 MB, (b) drop to a non-GPU UI (native Win32
  controls / Direct2D `SwapChainPanel`, or a CPU rasterizer into a DIB), (c) keep egui but treat 50 MB as a
  *working-set* (incl. shared) target rather than *private*.
* **wgpu backend number: BLOCKED.** Enabling `eframe/wgpu` started building `wgpu 30` + `naga` + `ash` and the
  build **exhausted the disk**: `error: failed to write to ...\target\release\build\ash\...\full.rmeta: 磁盘空间不足 (os error 112)`,
  `rustc-LLVM ERROR: IO failure on output stream: no space on device`, C: went to **0.0 GB free**. I deleted
  `target/debug` (2.0 GB) to restore the machine to 1.9 GB free — **the box is very low on disk; a wgpu build
  needs ≥4 GB free.** Nobody should retry the wgpu comparison until space is freed. Expect wgpu to be *worse*
  (its DX12 device + shader compiler add committed private pages), but that is an expectation, not a measurement.

### Other gotchas

* The probe's own `FindWindowW` → `GetWindowRect` check runs every frame and `exit(9)`s on violation; placement
  is only "done" when the rect proves it. Do this in the app, not just in the test driver.
* `ctx.request_repaint()` per frame while off-screen still paints at ~26–33 fps; if you benchmark, measure
  **frame CPU time**, not fps, or you will chase a compositor artifact.
* `egui_extras::install_image_loaders(&cc.egui_ctx)` pulls the `image` crates into the binary; a music player
  that only shows its own icon does not need it (drop it to save binary size / pages).
* `IconData::default()` gives no icon; otherwise eframe installs egui's logo in the title bar and taskbar.
* Debug builds are ~6× slower per frame than release (2.7 ms vs 0.31 ms mean); always quote release numbers.
