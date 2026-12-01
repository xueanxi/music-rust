//! Window integration: dark title bar, AppUserModelID, icon loading, DPI
//! conversion and the pure window-restore decision from decisions.md P13.2.
//!
//! No function here creates a window, shows one, or calls `SetForegroundWindow`.

use std::ffi::c_void;
use std::path::Path;

use music_core::{StateFile, WindowState};
use tracing::{debug, warn};
use windows::core::{w, BOOL};
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWINDOWATTRIBUTE};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconFromResourceEx, EnumWindows, GetWindowTextLengthW, GetWindowThreadProcessId,
    IsWindowVisible, HICON, LR_DEFAULTCOLOR,
};

use crate::monitor::{MonitorList, Rect};

/// `DWMWA_USE_IMMERSIVE_DARK_MODE` (Windows 11 20H1+).
pub const DWMWA_DARK_MODE: u32 = 20;
/// Pre-20H1 attribute number with the same meaning.
pub const DWMWA_DARK_MODE_FALLBACK: u32 = 19;

/// Minimum restored window size, physical pixels (decisions.md P13.2 ③).
pub const MIN_WINDOW_W: i32 = 720;
pub const MIN_WINDOW_H: i32 = 480;
/// Fallback used when no geometry can be trusted (P13.2 ④ / §10.2).
pub const DEFAULT_WINDOW_W: i32 = 900;
pub const DEFAULT_WINDOW_H: i32 = 600;
/// Fraction of the window that must land on some working area (P13.2 ②).
pub const MIN_VISIBLE_FRACTION: f64 = 0.30;
/// Title-bar height at 96 DPI; scaled for the saved DPI.
const TITLE_BAR_HEIGHT_AT_96: i32 = 32;

/// Toggle the immersive dark title bar. Returns whether Win11's attribute or
/// the pre-20H1 fallback was accepted.
pub fn apply_dark_titlebar(hwnd: HWND) -> bool {
    let enabled: i32 = 1;
    let ptr = (&enabled as *const i32).cast::<c_void>();
    let size = std::mem::size_of::<i32>() as u32;

    let primary = unsafe {
        DwmSetWindowAttribute(hwnd, DWMWINDOWATTRIBUTE(DWMWA_DARK_MODE as i32), ptr, size)
    };
    if primary.is_ok() {
        return true;
    }

    let fallback = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWINDOWATTRIBUTE(DWMWA_DARK_MODE_FALLBACK as i32),
            ptr,
            size,
        )
    };
    if fallback.is_ok() {
        debug!("dark title bar used the DWMWA 19 fallback");
        return true;
    }

    warn!(
        primary = ?primary,
        fallback = ?fallback,
        "could not enable the dark title bar; keeping the system title bar"
    );
    false
}

/// Give the process its own taskbar identity (§10.2).
pub fn set_app_user_model_id() -> bool {
    match unsafe { SetCurrentProcessExplicitAppUserModelID(w!("music-rust")) } {
        Ok(()) => true,
        Err(err) => {
            warn!(error = %err, "SetCurrentProcessExplicitAppUserModelID failed");
            false
        }
    }
}

/// Load the first image of a 32x32 `.ico` file held in memory.
///
/// `bytes` is the whole ICO container (what `include_bytes!` yields), not a bare
/// DIB. Returns `None` for malformed input or an unsupported icon.
pub fn load_icon(bytes: &[u8]) -> Option<HICON> {
    let (image, width, height) = icon_image(bytes)?;
    match unsafe {
        CreateIconFromResourceEx(image, true, 0x0003_0000, width, height, LR_DEFAULTCOLOR)
    } {
        Ok(icon) => Some(icon),
        Err(err) => {
            warn!(error = %err, "CreateIconFromResourceEx failed");
            None
        }
    }
}

/// Extract `(image_bytes, width, height)` from an ICO container.
fn icon_image(bytes: &[u8]) -> Option<(&[u8], i32, i32)> {
    if bytes.len() < 6 + 16 {
        return None;
    }
    let reserved = u16::from_le_bytes([bytes[0], bytes[1]]);
    let kind = u16::from_le_bytes([bytes[2], bytes[3]]);
    let count = u16::from_le_bytes([bytes[4], bytes[5]]);
    if reserved != 0 || kind != 1 || count == 0 {
        return None;
    }

    let entry = &bytes[6..22];
    let width = if entry[0] == 0 { 256 } else { entry[0] as i32 };
    let height = if entry[1] == 0 { 256 } else { entry[1] as i32 };
    let size = u32::from_le_bytes([entry[8], entry[9], entry[10], entry[11]]) as usize;
    let offset = u32::from_le_bytes([entry[12], entry[13], entry[14], entry[15]]) as usize;
    let end = offset.checked_add(size)?;
    if size == 0 || end > bytes.len() {
        return None;
    }
    Some((&bytes[offset..end], width, height))
}

/// Effective DPI reported for a window (never zero).
pub fn window_dpi(hwnd: HWND) -> u32 {
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi == 0 {
        96
    } else {
        dpi
    }
}

pub fn dpi_to_scale(dpi: u32) -> f32 {
    if dpi == 0 {
        1.0
    } else {
        dpi as f32 / 96.0
    }
}

pub fn window_scale(hwnd: HWND) -> f32 {
    dpi_to_scale(window_dpi(hwnd))
}

/// Physical pixels → logical points. This conversion lives only here (P13.1).
pub fn physical_to_logical(physical: f32, dpi: u32) -> f32 {
    physical / dpi_to_scale(dpi)
}

/// Logical points → physical pixels. This conversion lives only here (P13.1).
pub fn logical_to_physical(logical: f32, dpi: u32) -> f32 {
    logical * dpi_to_scale(dpi)
}

/// P13.2 window restore, expressed as a pure function over saved state and the
/// enumerated monitor work areas.
///
/// `maximized` is returned by the caller through the viewport, so for a
/// maximized state this returns the work area of the monitor that should host
/// the window (an invalid saved rect is therefore ignored). `env_override` is
/// `MUSIC_WINDOW_POS`, in physical pixels, and always wins over the saved
/// position, including when the saved state was maximized.
pub fn restore_rect(
    state: &StateFile,
    monitors: &MonitorList,
    env_override: Option<(i32, i32)>,
) -> Rect {
    let saved = rect_from_state(&state.window);

    let Some(primary) = monitors.primary() else {
        return match env_override {
            Some((x, y)) => Rect::new(x, y, DEFAULT_WINDOW_W, DEFAULT_WINDOW_H),
            None => Rect::new(0, 0, DEFAULT_WINDOW_W, DEFAULT_WINDOW_H),
        };
    };

    let target = monitors.nearest(saved.center()).unwrap_or(primary);

    if state.maximized && env_override.is_none() {
        return target.work;
    }

    let mut rect = saved;
    if state.window.dpi > 0 && target.dpi > 0 && state.window.dpi != target.dpi {
        rect = rect.scaled_for_dpi(state.window.dpi, target.dpi);
    }
    rect = rect.clamp_size(MIN_WINDOW_W, MIN_WINDOW_H, target.work.w, target.work.h);

    if let Some((x, y)) = env_override {
        rect.x = x;
        rect.y = y;
        return rect;
    }

    let title_bar = title_bar_height(state.window.dpi, target.dpi);
    let visible = monitors.visible_fraction(&rect) >= MIN_VISIBLE_FRACTION;
    if !visible || !monitors.title_bar_visible(&rect, title_bar) {
        rect = rect.center_in(&target.work);
    }

    rect
}

fn rect_from_state(window: &WindowState) -> Rect {
    Rect::new(window.x, window.y, clamp_u32(window.w), clamp_u32(window.h))
}

fn clamp_u32(value: u32) -> i32 {
    value.min(i32::MAX as u32) as i32
}

fn title_bar_height(saved_dpi: u32, monitor_dpi: u32) -> i32 {
    let dpi = if saved_dpi > 0 {
        saved_dpi
    } else {
        monitor_dpi.max(96)
    };
    ((TITLE_BAR_HEIGHT_AT_96 as i64 * dpi as i64 + 48) / 96).clamp(1, i32::MAX as i64) as i32
}

/// Read back a real window rect (the §10.2 self-check). No window is created.
pub fn window_rect(hwnd: HWND) -> Option<Rect> {
    let mut rect = RECT::default();
    unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowRect(hwnd, &mut rect) }
        .ok()
        .map(|()| Rect {
            x: rect.left,
            y: rect.top,
            w: rect.right.saturating_sub(rect.left),
            h: rect.bottom.saturating_sub(rect.top),
        })
}

/// First visible top-level window owned by `pid` (the music-rust frame).
///
/// Used to prove placement and to fill `E2eSnapshot.window_rect` without
/// threading an HWND through the UI code. Returns `None` before the window
/// exists.
pub fn main_window_for_pid(pid: u32) -> Option<HWND> {
    find_window(pid, true)
}

/// Like [`main_window_for_pid`], optionally including windows that are not
/// visible yet (E2E creates the frame hidden, styles it, then shows it without
/// activating).
pub fn find_window(pid: u32, require_visible: bool) -> Option<HWND> {
    struct Search {
        pid: u32,
        require_visible: bool,
        found: Option<HWND>,
        area: i64,
    }

    unsafe extern "system" fn callback(hwnd: HWND, lparam: LPARAM) -> BOOL {
        // SAFETY: `lparam` is the `&mut Search` passed by `main_window_for_pid`,
        // which outlives the enumeration.
        let search = unsafe { &mut *(lparam.0 as *mut Search) };
        let mut owner = 0u32;
        let _ = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut owner)) };
        if owner == search.pid
            && (!search.require_visible || unsafe { IsWindowVisible(hwnd) }.as_bool())
            && unsafe { GetWindowTextLengthW(hwnd) } > 0
        {
            // Some processes own several titled windows (IME, helpers); the
            // frame is the one with the largest area.
            let area = window_rect(hwnd)
                .map(|rect| i64::from(rect.w) * i64::from(rect.h))
                .unwrap_or(0);
            if search.found.is_none() || area > search.area {
                search.found = Some(hwnd);
                search.area = area;
            }
        }
        BOOL(1)
    }

    let mut search = Search {
        pid,
        require_visible,
        found: None,
        area: -1,
    };
    let _ = unsafe {
        EnumWindows(
            Some(callback),
            LPARAM((&mut search as *mut Search).cast::<core::ffi::c_void>() as isize),
        )
    };
    search.found
}

/// [`window_rect`] for a handle stored as `usize` (see `instance.json`).
pub fn window_rect_raw(hwnd: usize) -> Option<Rect> {
    if hwnd == 0 {
        return None;
    }
    window_rect(HWND(hwnd as *mut core::ffi::c_void))
}

/// Rect of the first visible top-level window owned by `pid`.
pub fn process_window_rect(pid: u32) -> Option<Rect> {
    main_window_for_pid(pid).and_then(window_rect)
}

/// Move and resize a window in physical pixels without activating it.
///
/// eframe sizes viewports in points, so at a non-96 DPI the created window
/// comes out larger than the saved physical rect; this reasserts the exact
/// geometry. `SWP_NOACTIVATE | SWP_NOZORDER` keeps focus where the user has it.
pub fn place_window(hwnd: HWND, rect: &Rect) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{SetWindowPos, SWP_NOACTIVATE, SWP_NOZORDER};
    unsafe {
        SetWindowPos(
            hwnd,
            None,
            rect.x,
            rect.y,
            rect.w,
            rect.h,
            SWP_NOACTIVATE | SWP_NOZORDER,
        )
    }
    .is_ok()
}

/// Show a window without activating it (`SW_SHOWNOACTIVATE`).
pub fn show_no_activate(hwnd: HWND) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_SHOWNOACTIVATE};
    unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) }.as_bool()
}

/// Add `WS_EX_NOACTIVATE` and re-apply the frame style without activating.
///
/// Used by the process E2E runs: creating a visible window normally activates
/// it, which steals focus from the user's foreground app (AGENTS.md rule 1).
pub fn make_no_activate(hwnd: HWND) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, SetWindowLongPtrW, SetWindowPos, GWL_EXSTYLE, SWP_FRAMECHANGED,
        SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, WS_EX_NOACTIVATE,
    };
    let style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
    if style & WS_EX_NOACTIVATE.0 == 0 {
        unsafe { SetWindowLongPtrW(hwnd, GWL_EXSTYLE, (style | WS_EX_NOACTIVATE.0) as isize) };
    }
    unsafe {
        SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER,
        )
    }
    .is_ok()
}

/// §10.2 self-check: does a real window rect touch any monitor's working area?
pub fn rect_touches_any_work_area(rect: &Rect, monitors: &MonitorList) -> bool {
    monitors
        .monitors()
        .iter()
        .any(|monitor| rect.intersection_area(&monitor.work) > 0)
}

/// Convenience for callers that only have a path (the production ICO is
/// `include_bytes!`; this exists for tests and tooling).
pub fn load_icon_file(path: &Path) -> Option<HICON> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) => {
            warn!(path = %path.display(), error = %err, "could not read icon file");
            return None;
        }
    };
    load_icon(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monitor::Monitor;

    fn primary(dpi: u32) -> Monitor {
        Monitor::new(
            "PRIMARY",
            Rect::new(0, 0, 1920, 1080),
            Rect::new(0, 0, 1920, 1040),
            dpi,
            true,
        )
    }

    fn secondary(dpi: u32) -> Monitor {
        Monitor::new(
            "SECONDARY",
            Rect::new(1920, 0, 1280, 800),
            Rect::new(1920, 0, 1280, 760),
            dpi,
            false,
        )
    }

    fn two(dpi: u32) -> MonitorList {
        MonitorList::new(vec![primary(dpi), secondary(dpi)])
    }

    fn state(x: i32, y: i32, w: u32, h: u32, dpi: u32, maximized: bool) -> StateFile {
        StateFile {
            version: 1,
            queue: Vec::new(),
            current: None,
            repeat: music_core::RepeatMode::All,
            shuffle: false,
            history: Vec::new(),
            volume: 72,
            muted: false,
            position_ms: 0,
            sort_key: "title".into(),
            sort_dir: "asc".into(),
            window: WindowState { x, y, w, h, dpi },
            maximized,
        }
    }

    struct Case {
        name: &'static str,
        state: StateFile,
        monitors: MonitorList,
        env: Option<(i32, i32)>,
        expected: Rect,
    }

    #[test]
    fn restore_rect_table() {
        let cases = vec![
            Case {
                name: "maximized ignores an off-screen rect",
                state: state(-5000, -5000, 900, 600, 96, true),
                monitors: two(96),
                env: None,
                expected: Rect::new(0, 0, 1920, 1040),
            },
            Case {
                name: "maximized restores on the secondary monitor",
                state: state(2500, 100, 900, 600, 96, true),
                monitors: two(96),
                env: None,
                expected: Rect::new(1920, 0, 1280, 760),
            },
            Case {
                name: "fully off-screen recenters on the nearest monitor",
                state: state(5000, 100, 900, 600, 96, false),
                monitors: two(96),
                env: None,
                expected: Rect::new(2110, 80, 900, 600),
            },
            Case {
                name: "partially off-screen but >30% visible is kept",
                state: state(-100, 100, 900, 600, 96, false),
                monitors: two(96),
                env: None,
                expected: Rect::new(-100, 100, 900, 600),
            },
            Case {
                name: "partially off-screen below 30% recenters",
                state: state(-800, 100, 900, 600, 96, false),
                monitors: two(96),
                env: None,
                expected: Rect::new(510, 220, 900, 600),
            },
            Case {
                name: "too small is clamped to the 720x480 minimum",
                state: state(100, 100, 400, 300, 96, false),
                monitors: two(96),
                env: None,
                expected: Rect::new(100, 100, 720, 480),
            },
            Case {
                name: "too large is clamped to the work area",
                state: state(0, 0, 3000, 2000, 96, false),
                monitors: two(96),
                env: None,
                expected: Rect::new(0, 0, 1920, 1040),
            },
            Case {
                name: "DPI change scales the window size",
                state: state(100, 100, 900, 600, 96, false),
                monitors: MonitorList::new(vec![primary(144)]),
                env: None,
                expected: Rect::new(100, 100, 1350, 900),
            },
            Case {
                name: "single monitor: secondary coords recenter on primary",
                state: state(2500, 100, 900, 600, 96, false),
                monitors: MonitorList::new(vec![primary(96)]),
                env: None,
                expected: Rect::new(510, 220, 900, 600),
            },
            Case {
                name: "dual monitor: saved secondary position is kept",
                state: state(2000, 50, 900, 600, 96, false),
                monitors: two(96),
                env: None,
                expected: Rect::new(2000, 50, 900, 600),
            },
            Case {
                name: "env override wins even when off-screen",
                state: state(100, 100, 900, 600, 96, false),
                monitors: two(96),
                env: Some((-3000, 0)),
                expected: Rect::new(-3000, 0, 900, 600),
            },
            Case {
                name: "env override wins over maximized",
                state: state(-5000, -5000, 900, 600, 96, true),
                monitors: two(96),
                env: Some((100, 50)),
                expected: Rect::new(100, 50, 900, 600),
            },
            Case {
                name: "hidden title bar recenters",
                state: state(100, -100, 900, 600, 96, false),
                monitors: two(96),
                env: None,
                expected: Rect::new(510, 220, 900, 600),
            },
            Case {
                name: "no monitors falls back to 900x600",
                state: state(-5000, -5000, 900, 600, 96, true),
                monitors: MonitorList::default(),
                env: None,
                expected: Rect::new(0, 0, 900, 600),
            },
        ];

        assert!(cases.len() >= 8);
        for case in cases {
            let actual = restore_rect(&case.state, &case.monitors, case.env);
            assert_eq!(actual, case.expected, "case: {}", case.name);
        }
    }

    #[test]
    fn dpi_conversion_round_trips() {
        assert_eq!(dpi_to_scale(96), 1.0);
        assert_eq!(dpi_to_scale(120), 1.25);
        assert_eq!(dpi_to_scale(144), 1.5);
        assert_eq!(dpi_to_scale(0), 1.0);
        assert_eq!(logical_to_physical(100.0, 144), 150.0);
        assert!((physical_to_logical(150.0, 144) - 100.0).abs() < f32::EPSILON);
        assert_eq!(title_bar_height(96, 96), 32);
        assert_eq!(title_bar_height(144, 144), 48);
        assert_eq!(title_bar_height(0, 144), 48);
    }

    #[test]
    fn ico_container_is_parsed() {
        let mut bytes = vec![0u8; 6 + 16 + 8];
        bytes[2] = 1; // type = icon
        bytes[4] = 1; // one image
        bytes[6] = 32; // width
        bytes[7] = 32; // height
        bytes[14..18].copy_from_slice(&8u32.to_le_bytes()); // size
        bytes[18..22].copy_from_slice(&22u32.to_le_bytes()); // offset
        bytes[22..26].copy_from_slice(b"fake");
        let (image, width, height) = icon_image(&bytes).expect("valid container");
        assert_eq!((width, height), (32, 32));
        assert_eq!(image.len(), 8);
        assert_eq!(&image[..4], b"fake");
    }

    #[test]
    fn malformed_icons_are_rejected() {
        assert!(icon_image(&[]).is_none());
        assert!(icon_image(&[0u8; 10]).is_none());
        let mut bytes = vec![0u8; 22];
        bytes[2] = 1;
        bytes[4] = 1;
        bytes[14..18].copy_from_slice(&8u32.to_le_bytes());
        bytes[18..22].copy_from_slice(&1000u32.to_le_bytes());
        assert!(icon_image(&bytes).is_none());
    }

    #[test]
    fn self_check_detects_off_screen_rects() {
        let monitors = two(96);
        assert!(!rect_touches_any_work_area(
            &Rect::new(-3000, 0, 900, 600),
            &monitors
        ));
        assert!(rect_touches_any_work_area(
            &Rect::new(100, 100, 900, 600),
            &monitors
        ));
    }
}
