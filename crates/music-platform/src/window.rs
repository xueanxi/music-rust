//! Window integration: dark title bar, AppUserModelID, icon loading, DPI
//! conversion and the pure window-restore decision from decisions.md P13.2.
//!
//! No function here creates a window, shows one, or calls `SetForegroundWindow`.

use std::cell::Cell;
use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::atomic::{AtomicIsize, Ordering};

use music_core::{StateFile, WindowState};
use tracing::{debug, warn};
use windows::core::{w, BOOL};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWINDOWATTRIBUTE};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO,
    BITMAPINFOHEADER, DIB_RGB_COLORS, HGDIOBJ,
};
use windows::Win32::UI::HiDpi::{
    GetDpiForWindow, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
use windows::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, CreateIconFromResourceEx, DefWindowProcW, DestroyIcon, EnumWindows,
    GetClassLongPtrW, GetIconInfo, GetWindowPlacement, GetWindowTextLengthW,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, IsZoomed, PrivateExtractIconsW,
    SendMessageW, SetClassLongPtrW, GCLP_HICON, GCLP_HICONSM, HICON, ICONINFO, ICON_BIG,
    ICON_SMALL, LR_DEFAULTCOLOR, SW_SHOWMAXIMIZED, WINDOWPLACEMENT, WM_DPICHANGED,
    WM_ENTERSIZEMOVE, WM_EXITSIZEMOVE, WM_GETICON, WM_SETICON, WNDPROC,
};

use crate::monitor::{MonitorList, Rect};

/// `DWMWA_USE_IMMERSIVE_DARK_MODE` (Windows 11 20H1+).
pub const DWMWA_DARK_MODE: u32 = 20;
/// Pre-20H1 attribute number with the same meaning.
pub const DWMWA_DARK_MODE_FALLBACK: u32 = 19;

/// Minimum window size, logical points (ui.md §2: "默认 720×480，最小 720×480").
/// It is converted to physical pixels for the monitor that hosts the window, so
/// the UI never becomes smaller than the 720-point layout it was designed for.
pub const MIN_WINDOW_POINTS_W: i32 = 720;
pub const MIN_WINDOW_POINTS_H: i32 = 480;
/// Fallback used when no geometry can be trusted (P13.2 ④ / §10.2).
///
/// This is also the default for a fresh profile. It equals the minimum so the
/// first window is as small as the layout supports, which keeps the 200% DPI
/// pixel count (and the GL/egui buffers that scale with it) down (P25).
pub const DEFAULT_WINDOW_W: i32 = 720;
pub const DEFAULT_WINDOW_H: i32 = 480;
/// Fraction of the window that must land on some working area (P13.2 ②).
pub const MIN_VISIBLE_FRACTION: f64 = 0.30;
/// Hard sanity cap for one restored window edge, in physical pixels.
///
/// This is deliberately **not** the monitor work area: a user can resize a
/// window larger than the screen (Windows permits it), and clamping to the
/// work area silently changed the restored size on a 192-DPI secondary
/// monitor (2773×1532 became 2560×1504). 16K still rejects absurd/corrupt
/// state without breaking normal multi-monitor windows.
const MAX_RESTORED_WINDOW_EDGE: i32 = 16_384;
/// Title-bar height at 96 DPI; scaled for the monitor DPI.
const TITLE_BAR_HEIGHT_AT_96: i32 = 32;

/// Make the process Per-Monitor-V2 DPI aware.
///
/// This must run **before** anything enumerates monitors: `restore_rect` is
/// called before `eframe::run_native`, and winit only calls
/// `SetProcessDpiAwarenessContext` while creating the event loop. Without this
/// call `EnumDisplayMonitors`/`GetDpiForMonitor` report every monitor at 96 DPI
/// with virtualized (logical) bounds, so a saved 1000×700 window on a 120-DPI
/// monitor is restored at 800×560 and off-screen coordinates land on the wrong
/// monitor. Returns whether the awareness was set by this call (false when the
/// process was already aware, which is harmless).
pub fn set_dpi_awareness() -> bool {
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) }.is_ok()
}

/// Minimum window size for a monitor at `dpi`, in physical pixels.
pub fn min_window_size(dpi: u32) -> (i32, i32) {
    let scale = dpi_to_scale(dpi.max(96));
    (
        (MIN_WINDOW_POINTS_W as f32 * scale).round() as i32,
        (MIN_WINDOW_POINTS_H as f32 * scale).round() as i32,
    )
}

/// Which rect to apply on `WM_DPICHANGED`, per Microsoft's contract.
///
/// `learn.microsoft.com/windows/win32/hidpi/wm-dpichanged`: "we expect the
/// application to reposition and resize the window according to the suggested
/// rectangle in `lParam`". winit 0.30 instead keeps its own rect and nudges the
/// window towards the monitor it believes owns the new DPI; on a mixed-DPI
/// boundary that leaves the window straddling the boundary (or on the old
/// monitor), Windows sends `WM_DPICHANGED` again, and every crossing jitters and
/// grows the window (winit #4600, #4573, #4041).
///
/// Only a real drag is corrected: a programmatic move (`place_window`, restore,
/// `MUSIC_WINDOW_POS`) must keep winit's behaviour, and a maximized/minimized
/// window has no meaningful "suggested" normal rect.
fn dpi_drag_target(
    in_move_loop: bool,
    applying: bool,
    zoomed: bool,
    iconic: bool,
    suggested: Rect,
) -> Option<Rect> {
    if !in_move_loop || applying || zoomed || iconic {
        return None;
    }
    if suggested.w <= 0 || suggested.h <= 0 {
        return None;
    }
    Some(suggested)
}

/// Original window procedure of the window we hooked.
static PREV_WNDPROC: AtomicIsize = AtomicIsize::new(0);

thread_local! {
    /// `(inside WM_ENTERSIZEMOVE..WM_EXITSIZEMOVE, currently applying the fix)`.
    static DRAG_FIX: Cell<(bool, bool)> = const { Cell::new((false, false)) };
}

/// Window procedure that adds the `WM_DPICHANGED` contract on top of winit's.
unsafe extern "system" fn dpi_drag_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let prev = PREV_WNDPROC.load(Ordering::Acquire);
    let result = if prev == 0 {
        // SAFETY: unreachable in practice (install and dispatch share a thread);
        // falling back to the default procedure keeps the window alive.
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    } else {
        // SAFETY: `prev` is the pointer returned by `SetWindowLongPtrW`.
        let prev: WNDPROC = unsafe { std::mem::transmute(prev) };
        unsafe { CallWindowProcW(prev, hwnd, msg, wparam, lparam) }
    };

    match msg {
        WM_ENTERSIZEMOVE => DRAG_FIX.with(|state| state.set((true, false))),
        WM_EXITSIZEMOVE => DRAG_FIX.with(|state| state.set((false, false))),
        WM_DPICHANGED if lparam.0 != 0 => {
            use windows::Win32::UI::WindowsAndMessaging::{
                SetWindowPos, SWP_NOACTIVATE, SWP_NOZORDER,
            };
            // SAFETY: for the duration of `WM_DPICHANGED` the message's `lParam`
            // is a pointer to a `RECT`, and we are still inside that dispatch.
            let suggested = unsafe { *(lparam.0 as *const RECT) };
            let (in_move_loop, applying) = DRAG_FIX.with(Cell::get);
            // SAFETY: plain queries on the window we own.
            let (zoomed, iconic) = unsafe { (IsZoomed(hwnd).as_bool(), IsIconic(hwnd).as_bool()) };
            let target = dpi_drag_target(
                in_move_loop,
                applying,
                zoomed,
                iconic,
                Rect::new(
                    suggested.left,
                    suggested.top,
                    suggested.right - suggested.left,
                    suggested.bottom - suggested.top,
                ),
            );
            if let Some(rect) = target {
                let current = window_rect(hwnd);
                // Usually winit's rect already equals Windows' suggestion (it
                // differs by the border rounding, or by a whole monitor when its
                // nudge misfires). Skip the call when there is nothing to undo,
                // so a plain crossing stays a single resize.
                if current != Some(rect) {
                    debug!(?current, ?rect, "applying the WM_DPICHANGED suggested rect");
                    DRAG_FIX.with(|state| state.set((true, true)));
                    // SAFETY: re-placing our own window on the rect Windows asked for.
                    unsafe {
                        let _ = SetWindowPos(
                            hwnd,
                            None,
                            rect.x,
                            rect.y,
                            rect.w,
                            rect.h,
                            SWP_NOACTIVATE | SWP_NOZORDER,
                        );
                    }
                    DRAG_FIX.with(|state| state.set((true, false)));
                }
            }
        }
        _ => {}
    }

    result
}

/// Make `hwnd` follow Microsoft's `WM_DPICHANGED` contract while the user drags.
///
/// This works around winit 0.30's mixed-DPI drag feedback loop (winit #4600):
/// without it, dragging a window from a 200 % monitor to a 125 % one switches
/// the scale factor several times per crossing, leaves the window straddling
/// the boundary, and grows it on every switch. See `docs/decisions.md` P13.3.
///
/// The hook only acts between `WM_ENTERSIZEMOVE` and `WM_EXITSIZEMOVE`, so
/// programmatic moves keep winit's behaviour. Returns whether it was installed
/// (a second call is a no-op, the process has one main window).
pub fn install_dpi_drag_fix(hwnd: HWND) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{SetWindowLongPtrW, GWLP_WNDPROC};

    if PREV_WNDPROC.load(Ordering::Acquire) != 0 {
        return false;
    }
    // SAFETY: subclassing our own window; every message is forwarded to the
    // previous procedure unless the `WM_DPICHANGED` contract applies.
    let prev = unsafe {
        SetWindowLongPtrW(
            hwnd,
            GWLP_WNDPROC,
            dpi_drag_proc as *const () as usize as isize,
        )
    };
    if prev == 0 {
        warn!("SetWindowLongPtrW(GWLP_WNDPROC) failed; the DPI drag fix is off");
        return false;
    }
    PREV_WNDPROC.store(prev, Ordering::Release);
    debug!("installed the WM_DPICHANGED drag fix");
    true
}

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

/// Read the icon of `size` px embedded in a PE file as RGBA pixels.
///
/// This is the icon Explorer, shortcuts and a taskbar that misses `WM_SETICON`
/// fall back to. If it is absent Windows shows its generic blank application
/// icon, so the process E2E asserts it explicitly.
pub fn icon_pixels_from_file(path: &Path, size: u32) -> Option<IconPixels> {
    if size == 0 || size > 256 {
        return None;
    }
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    if wide.len() > 260 {
        return None;
    }
    let mut file = [0u16; 260];
    file[..wide.len()].copy_from_slice(&wide);
    let mut icons = [HICON::default(); 1];
    // SAFETY: `file` is a NUL-terminated path in the fixed array the API wants,
    // and `icons` has exactly one slot for the one requested icon.
    let count = unsafe {
        PrivateExtractIconsW(
            &file,
            0,
            size as i32,
            size as i32,
            Some(&mut icons),
            None,
            0,
        )
    };
    if count == 0 || icons[0].0.is_null() {
        return None;
    }
    let pixels = icon_pixels_from_handle(icons[0].0 as usize);
    // SAFETY: PrivateExtractIconsW returns an icon owned by the caller.
    unsafe {
        let _ = DestroyIcon(icons[0]);
    }
    pixels
}

/// Read the color bitmap of an HICON as RGBA pixels.
///
/// Used by the process E2E test to prove that the taskbar is showing the
/// embedded application icon rather than merely any non-null default icon.
pub fn icon_pixels_from_handle(handle: usize) -> Option<IconPixels> {
    if handle == 0 {
        return None;
    }
    let mut info = ICONINFO::default();
    // SAFETY: `handle` comes from WM_GETICON/GetClassLongPtrW for a live window.
    unsafe { GetIconInfo(HICON(handle as *mut c_void), &mut info) }.ok()?;
    let color = info.hbmColor;
    let mask = info.hbmMask;
    let result = (|| {
        let mut bitmap = BITMAP::default();
        // SAFETY: `color` is a live bitmap owned by this ICONINFO.
        let read = unsafe {
            GetObjectW(
                HGDIOBJ(color.0),
                std::mem::size_of::<BITMAP>() as i32,
                Some((&mut bitmap as *mut BITMAP).cast::<c_void>()),
            )
        };
        if read == 0 || bitmap.bmWidth <= 0 || bitmap.bmHeight <= 0 {
            return None;
        }
        let width = bitmap.bmWidth;
        let height = bitmap.bmHeight;
        let mut bgra = vec![0u8; width as usize * height as usize * 4];
        // SAFETY: the DC is process-local and deleted immediately after the read.
        let dc = unsafe { CreateCompatibleDC(None) };
        if dc.0.is_null() {
            return None;
        }
        let mut header = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: 0,
                biSizeImage: bgra.len() as u32,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: `bgra` has room for `width * height` 32-bit pixels and `header`
        // describes a top-down 32-bit DIB.
        let copied = unsafe {
            GetDIBits(
                dc,
                color,
                0,
                height as u32,
                Some(bgra.as_mut_ptr().cast::<c_void>()),
                &mut header,
                DIB_RGB_COLORS,
            )
        };
        let _ = unsafe { DeleteDC(dc) };
        if copied != height {
            return None;
        }
        let mut rgba = vec![0u8; bgra.len()];
        for (src, dst) in bgra
            .as_chunks::<4>()
            .0
            .iter()
            .zip(rgba.as_chunks_mut::<4>().0.iter_mut())
        {
            dst.copy_from_slice(&[src[2], src[1], src[0], src[3]]);
        }
        Some(IconPixels {
            rgba,
            width: width as u32,
            height: height as u32,
        })
    })();
    // SAFETY: GetIconInfo gives the caller ownership of both bitmap handles.
    unsafe {
        let _ = DeleteObject(HGDIOBJ(color.0));
        let _ = DeleteObject(HGDIOBJ(mask.0));
    }
    result
}

/// Decoded pixels for the first image in an ICO file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IconPixels {
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// Decode the first 32-bit BI_RGB image in an ICO file into RGBA pixels.
///
/// eframe needs raw RGBA before the native window exists, while the Win32
/// fallback needs the original ICO bytes. Decoding here keeps both paths on the
/// same embedded asset without adding an image dependency to `music-app`.
pub fn load_icon_pixels(bytes: &[u8]) -> Option<IconPixels> {
    let (image, width, height) = icon_image(bytes)?;
    let (width, height) = (u32::try_from(width).ok()?, u32::try_from(height).ok()?);
    if width == 0 || height == 0 || image.len() < 40 {
        return None;
    }
    let header_size = u32::from_le_bytes(image[0..4].try_into().ok()?) as usize;
    if header_size < 40 || header_size > image.len() {
        return None;
    }
    let dib_width = i32::from_le_bytes(image[4..8].try_into().ok()?);
    let dib_height = i32::from_le_bytes(image[8..12].try_into().ok()?);
    let planes = u16::from_le_bytes(image[12..14].try_into().ok()?);
    let bit_count = u16::from_le_bytes(image[14..16].try_into().ok()?);
    let compression = u32::from_le_bytes(image[16..20].try_into().ok()?);
    if dib_width != width as i32
        || dib_height != (height as i32).checked_mul(2)?
        || planes != 1
        || bit_count != 32
        || compression != 0
    {
        return None;
    }

    let stride = width.checked_mul(4)? as usize;
    let mask_stride = width.div_ceil(32) as usize * 4;
    let pixels_offset = header_size;
    let mask_offset = pixels_offset.checked_add(stride.checked_mul(height as usize)?)?;
    let end = mask_offset.checked_add(mask_stride.checked_mul(height as usize)?)?;
    if end > image.len() {
        return None;
    }

    let mut rgba = vec![0u8; stride.checked_mul(height as usize)?];
    for y in 0..height as usize {
        // A positive DIB height is stored bottom-up; the ICO directory stores
        // the undoubled height, so the second half of the DIB is the AND mask.
        let src_y = height as usize - 1 - y;
        for x in 0..width as usize {
            let src = pixels_offset + src_y * stride + x * 4;
            let mask = image[mask_offset + src_y * mask_stride + x / 8];
            let alpha = if mask & (0x80 >> (x % 8)) != 0 {
                0
            } else {
                image[src + 3]
            };
            let dst = y * stride + x * 4;
            rgba[dst..dst + 4].copy_from_slice(&[
                image[src + 2],
                image[src + 1],
                image[src],
                alpha,
            ]);
        }
    }
    Some(IconPixels {
        rgba,
        width,
        height,
    })
}

/// Icon handles Windows currently associates with a window.
///
/// `big`/`small` are the per-window `WM_SETICON` icons used by the taskbar and
/// title bar. `class_big`/`class_small` are the fallback icons stored on the
/// window class. Keeping all four observable lets the process E2E test prove
/// that the icon is installed before the window is ever activated.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WindowIcons {
    pub big: usize,
    pub small: usize,
    pub class_big: usize,
    pub class_small: usize,
}

/// Read the icon handles associated with `hwnd`. Zero means no icon is set.
pub fn window_icons(hwnd: HWND) -> WindowIcons {
    unsafe {
        WindowIcons {
            big: SendMessageW(
                hwnd,
                WM_GETICON,
                Some(WPARAM(ICON_BIG as usize)),
                Some(LPARAM(0)),
            )
            .0 as usize,
            small: SendMessageW(
                hwnd,
                WM_GETICON,
                Some(WPARAM(ICON_SMALL as usize)),
                Some(LPARAM(0)),
            )
            .0 as usize,
            class_big: GetClassLongPtrW(hwnd, GCLP_HICON),
            class_small: GetClassLongPtrW(hwnd, GCLP_HICONSM),
        }
    }
}

/// [`window_icons`] for a handle stored as `usize` (see `instance.json`).
pub fn window_icons_raw(hwnd: usize) -> Option<WindowIcons> {
    if hwnd == 0 {
        return None;
    }
    Some(window_icons(HWND(hwnd as *mut c_void)))
}

/// Install the same application icon for the taskbar, title bar and Alt-Tab.
///
/// This is deliberately done against the real HWND instead of relying on
/// eframe's `GetActiveWindow`-based fallback: a window can be shown without
/// activation (automation, focus-stealing prevention), and then that fallback
/// never installs the large taskbar icon. The icon lives for the process
/// lifetime, so neither the window nor its class outlives the allocation.
pub fn set_window_icon(hwnd: HWND, icon: HICON) -> bool {
    if icon.0.is_null() {
        return false;
    }
    unsafe {
        SetClassLongPtrW(hwnd, GCLP_HICON, icon.0 as isize);
        SetClassLongPtrW(hwnd, GCLP_HICONSM, icon.0 as isize);
        SendMessageW(
            hwnd,
            WM_SETICON,
            Some(WPARAM(ICON_BIG as usize)),
            Some(LPARAM(icon.0 as isize)),
        );
        SendMessageW(
            hwnd,
            WM_SETICON,
            Some(WPARAM(ICON_SMALL as usize)),
            Some(LPARAM(icon.0 as isize)),
        );
    }
    true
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
    let (min_w, min_h) = min_window_size(target.dpi);
    // Preserve a window the user deliberately made larger than the work area.
    // Only a corrupt/absurd saved edge is capped here; the work-area fit is
    // applied if the window has to be recentered below.
    rect = rect.clamp_size(
        min_w,
        min_h,
        MAX_RESTORED_WINDOW_EDGE,
        MAX_RESTORED_WINDOW_EDGE,
    );

    if let Some((x, y)) = env_override {
        rect.x = x;
        rect.y = y;
        return rect;
    }

    let title_bar = title_bar_height(target.dpi);
    let visible = monitors.visible_fraction(&rect) >= MIN_VISIBLE_FRACTION;
    if !visible || !monitors.title_bar_visible(&rect, title_bar) {
        // Shrink to the work area before centering; otherwise a huge saved
        // window would be "centered" with its title bar still off-screen.
        rect = rect
            .clamp_size(min_w, min_h, target.work.w, target.work.h)
            .center_in(&target.work);
    }

    rect
}

fn rect_from_state(window: &WindowState) -> Rect {
    Rect::new(window.x, window.y, clamp_u32(window.w), clamp_u32(window.h))
}

fn clamp_u32(value: u32) -> i32 {
    value.min(i32::MAX as u32) as i32
}

fn title_bar_height(dpi: u32) -> i32 {
    let dpi = dpi.max(96);
    ((TITLE_BAR_HEIGHT_AT_96 as i64 * dpi as i64 + 48) / 96).clamp(1, i32::MAX as i64) as i32
}

/// Convert a physical rect (as stored in `state.json`) to egui logical points
/// for a monitor at `dpi` (decisions.md P13.1: conversion lives here only).
pub fn rect_to_points(rect: &Rect, dpi: u32) -> (f32, f32, f32, f32) {
    let scale = dpi_to_scale(dpi);
    (
        rect.x as f32 / scale,
        rect.y as f32 / scale,
        rect.w as f32 / scale,
        rect.h as f32 / scale,
    )
}

/// Live geometry of a top-level window, sampled fresh (docs/architecture.md §10.2).
///
/// [`rect`](Self::rect) is always the *restore* rect: while maximized or
/// minimized it is `GetWindowPlacement`'s `rcNormalPosition`, so persistence
/// never records the maximized/minimized rectangle as the future window size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowPlacement {
    pub rect: Rect,
    pub maximized: bool,
    pub dpi: u32,
}

/// Read the live position/size/maximized state/DPI of `hwnd`.
///
/// Sampling this every frame is how a drag between monitors (which changes both
/// the rect and the DPI) reaches `state.json`; the old code read it once at
/// startup and then only compared the stale copy against itself.
pub fn window_placement(hwnd: HWND) -> Option<WindowPlacement> {
    let mut placement = WINDOWPLACEMENT {
        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    unsafe { GetWindowPlacement(hwnd, &mut placement) }.ok()?;

    let maximized =
        placement.showCmd == SW_SHOWMAXIMIZED.0 as u32 || unsafe { IsZoomed(hwnd) }.as_bool();
    let minimized = unsafe { IsIconic(hwnd) }.as_bool();
    let rect = if maximized || minimized {
        // GetWindowRect would report the maximized (or the -32000,-32000
        // minimized) rect; the restore rect is what belongs in state.json.
        rect_from_win(placement.rcNormalPosition)
    } else {
        window_rect(hwnd)?
    };
    if rect.w <= 0 || rect.h <= 0 {
        // A window that is being minimized/destroyed can report an empty rect;
        // never let that become the persisted geometry.
        return None;
    }
    Some(WindowPlacement {
        rect,
        maximized,
        dpi: window_dpi(hwnd),
    })
}

fn rect_from_win(rect: RECT) -> Rect {
    Rect {
        x: rect.left,
        y: rect.top,
        w: rect.right.saturating_sub(rect.left),
        h: rect.bottom.saturating_sub(rect.top),
    }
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

/// [`window_placement`] for a handle stored as `usize` (see `instance.json`).
pub fn window_placement_raw(hwnd: usize) -> Option<WindowPlacement> {
    if hwnd == 0 {
        return None;
    }
    window_placement(HWND(hwnd as *mut core::ffi::c_void))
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

/// [`place_window`] for a handle stored as `usize` (E2E tests and tooling).
pub fn place_window_raw(hwnd: usize, rect: &Rect) -> bool {
    if hwnd == 0 {
        return false;
    }
    place_window(HWND(hwnd as *mut core::ffi::c_void), rect)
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

    /// The actual machine layout that exposed the secondary-monitor bug:
    /// 2560×1440 @120 on the left, 2560×1600 @192 on the right.
    fn two_high_dpi_secondary() -> MonitorList {
        MonitorList::new(vec![
            Monitor::new(
                "PRIMARY",
                Rect::new(0, 0, 2560, 1440),
                Rect::new(0, 0, 2560, 1380),
                120,
                true,
            ),
            Monitor::new(
                "SECONDARY",
                Rect::new(2560, 0, 2560, 1600),
                Rect::new(2560, 0, 2560, 1504),
                192,
                false,
            ),
        ])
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
                name: "the minimum is 720x480 logical points, scaled to the monitor DPI",
                state: state(100, 100, 400, 300, 120, false),
                monitors: two(120),
                env: None,
                expected: Rect::new(100, 100, 900, 600),
            },
            Case {
                name: "a saved window larger than the work area is kept",
                state: state(0, 0, 3000, 2000, 96, false),
                monitors: two(96),
                env: None,
                expected: Rect::new(0, 0, 3000, 2000),
            },
            Case {
                name: "a 192-DPI secondary keeps its saved 2773x1532 window",
                state: state(3009, 209, 2773, 1532, 192, false),
                monitors: two_high_dpi_secondary(),
                env: None,
                expected: Rect::new(3009, 209, 2773, 1532),
            },
            Case {
                name: "an oversized mostly off-screen window recenters into the work area",
                state: state(5000, 100, 3000, 2000, 96, false),
                monitors: two(96),
                env: None,
                expected: Rect::new(1920, 0, 1280, 760),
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
                name: "saved on a 2x monitor and restored to a 1.25x monitor",
                state: state(100, 100, 1440, 960, 192, false),
                monitors: MonitorList::new(vec![Monitor::new(
                    "PRIMARY",
                    Rect::new(0, 0, 2560, 1440),
                    Rect::new(0, 0, 2560, 1380),
                    120,
                    true,
                )]),
                env: None,
                expected: Rect::new(100, 100, 900, 600),
            },
            Case {
                name: "the physical minimum follows a 2x monitor",
                state: state(100, 100, 300, 200, 192, false),
                monitors: MonitorList::new(vec![primary(192)]),
                env: None,
                expected: Rect::new(100, 100, 1440, 960),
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
                name: "no monitors falls back to 720x480",
                state: state(-5000, -5000, 900, 600, 96, true),
                monitors: MonitorList::default(),
                env: None,
                expected: Rect::new(0, 0, 720, 480),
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
        assert_eq!(title_bar_height(96), 32);
        assert_eq!(title_bar_height(144), 48);
        assert_eq!(title_bar_height(0), 32);
        assert_eq!(
            rect_to_points(&Rect::new(300, 150, 900, 600), 144),
            (200.0, 100.0, 600.0, 400.0)
        );
    }

    #[test]
    fn dpi_drag_fix_only_rewrites_the_rect_during_a_drag() {
        let suggested = Rect::new(100, 50, 900, 600);
        // A real drag: apply Windows' suggested rect (P13.3).
        assert_eq!(
            dpi_drag_target(true, false, false, false, suggested),
            Some(suggested)
        );
        // Programmatic moves keep winit's behaviour.
        assert_eq!(dpi_drag_target(false, false, false, false, suggested), None);
        // Re-entrant call caused by our own SetWindowPos.
        assert_eq!(dpi_drag_target(true, true, false, false, suggested), None);
        // Maximized/minimized windows have no meaningful normal rect.
        assert_eq!(dpi_drag_target(true, false, true, false, suggested), None);
        assert_eq!(dpi_drag_target(true, false, false, true, suggested), None);
        // A degenerate suggestion is ignored.
        assert_eq!(
            dpi_drag_target(true, false, false, false, Rect::new(0, 0, 0, 600)),
            None
        );
        assert_eq!(
            dpi_drag_target(true, false, false, false, Rect::new(0, 0, 900, 0)),
            None
        );
    }

    #[test]
    fn minimum_size_is_logical_and_scales_with_the_monitor() {
        assert_eq!(min_window_size(96), (720, 480));
        assert_eq!(min_window_size(120), (900, 600));
        assert_eq!(min_window_size(144), (1080, 720));
        assert_eq!(min_window_size(192), (1440, 960));
        assert_eq!(min_window_size(0), (720, 480));
    }

    #[test]
    fn icon_pixels_are_converted_from_bgra_to_rgba() {
        let mut bytes = vec![0u8; 6 + 16 + 40 + 4 + 4];
        bytes[2..4].copy_from_slice(&1u16.to_le_bytes());
        bytes[4..6].copy_from_slice(&1u16.to_le_bytes());
        bytes[6] = 1;
        bytes[7] = 1;
        bytes[10..12].copy_from_slice(&1u16.to_le_bytes());
        bytes[12..14].copy_from_slice(&32u16.to_le_bytes());
        bytes[14..18].copy_from_slice(&48u32.to_le_bytes());
        bytes[18..22].copy_from_slice(&22u32.to_le_bytes());
        let dib = &mut bytes[22..];
        dib[0..4].copy_from_slice(&40u32.to_le_bytes());
        dib[4..8].copy_from_slice(&1i32.to_le_bytes());
        dib[8..12].copy_from_slice(&2i32.to_le_bytes());
        dib[12..14].copy_from_slice(&1u16.to_le_bytes());
        dib[14..16].copy_from_slice(&32u16.to_le_bytes());
        dib[40..44].copy_from_slice(&[10, 20, 30, 255]);
        assert_eq!(
            load_icon_pixels(&bytes),
            Some(IconPixels {
                rgba: vec![30, 20, 10, 255],
                width: 1,
                height: 1,
            })
        );

        // A set AND-mask bit means transparent, regardless of the color alpha.
        bytes[22 + 44] = 0x80;
        assert_eq!(
            load_icon_pixels(&bytes).expect("masked icon").rgba,
            vec![30, 20, 10, 0]
        );
    }

    #[test]
    fn embedded_icon_decodes_to_rgba() {
        let pixels = load_icon_pixels(include_bytes!("../../music-app/assets/icon.ico"))
            .expect("embedded application icon");
        assert_eq!((pixels.width, pixels.height), (32, 32));
        assert_eq!(pixels.rgba.len(), 32 * 32 * 4);
        assert!(pixels
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .any(|pixel| pixel[3] == 0));
        assert!(pixels
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .any(|pixel| pixel[3] == 255));
    }

    #[test]
    fn icon_handle_pixels_match_the_embedded_icon() {
        let bytes = include_bytes!("../../music-app/assets/icon.ico");
        let expected = load_icon_pixels(bytes).expect("embedded application icon");
        let icon = load_icon(bytes).expect("embedded application HICON");
        let actual = icon_pixels_from_handle(icon.0 as usize).expect("HICON pixels");
        assert_eq!(actual, expected);
        unsafe { DestroyIcon(icon) }.expect("destroy test icon");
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
