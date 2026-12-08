//! Monitor enumeration and pure geometry helpers used by window restore.
//!
//! Enumeration uses `EnumDisplayMonitors` + `GetMonitorInfoW` and never creates
//! a window; it is safe in unit tests and on the E2E self-check path.

use std::mem::size_of;

use tracing::warn;
use windows::core::BOOL;
use windows::Win32::Foundation::{LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;

/// A rectangle in physical pixels (decisions.md P13.1).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    pub fn right(&self) -> i64 {
        self.x as i64 + self.w as i64
    }

    pub fn bottom(&self) -> i64 {
        self.y as i64 + self.h as i64
    }

    pub fn area(&self) -> i64 {
        (self.w.max(0) as i64) * (self.h.max(0) as i64)
    }

    pub fn center(&self) -> (i64, i64) {
        (
            self.x as i64 + self.w as i64 / 2,
            self.y as i64 + self.h as i64 / 2,
        )
    }

    pub fn intersection(&self, other: &Rect) -> Option<Rect> {
        let left = (self.x as i64).max(other.x as i64);
        let top = (self.y as i64).max(other.y as i64);
        let right = self.right().min(other.right());
        let bottom = self.bottom().min(other.bottom());
        if right <= left || bottom <= top {
            return None;
        }
        Some(Rect {
            x: left as i32,
            y: top as i32,
            w: (right - left) as i32,
            h: (bottom - top) as i32,
        })
    }

    /// Area of `self` that lies inside `other`.
    pub fn intersection_area(&self, other: &Rect) -> i64 {
        self.intersection(other).map_or(0, |rect| rect.area())
    }

    pub fn contains_point(&self, x: i32, y: i32) -> bool {
        (x as i64) >= self.x as i64
            && (x as i64) < self.right()
            && (y as i64) >= self.y as i64
            && (y as i64) < self.bottom()
    }

    /// Clamp width/height into the explicit `[min,max]` bounds; position is
    /// left alone. The caller decides whether `max` is the work area (the
    /// recenter path) or the restore safety cap (a visible saved window).
    pub fn clamp_size(&self, min_w: i32, min_h: i32, max_w: i32, max_h: i32) -> Rect {
        let max_w = max_w.max(1);
        let max_h = max_h.max(1);
        let w = self.w.clamp(min_w.min(max_w), max_w);
        let h = self.h.clamp(min_h.min(max_h), max_h);
        Rect { w, h, ..*self }
    }

    /// Center a rect of this size inside `work` (top-left of the result).
    pub fn center_in(&self, work: &Rect) -> Rect {
        Rect {
            x: work.x + (work.w - self.w) / 2,
            y: work.y + (work.h - self.h) / 2,
            ..*self
        }
    }

    /// Scale physical size for a DPI change, keeping the top-left corner.
    pub fn scaled_for_dpi(&self, from_dpi: u32, to_dpi: u32) -> Rect {
        if from_dpi == 0 || to_dpi == 0 || from_dpi == to_dpi {
            return *self;
        }
        let scale = |value: i32| -> i32 {
            ((value as i64 * to_dpi as i64 + from_dpi as i64 / 2) / from_dpi as i64)
                .clamp(1, i32::MAX as i64) as i32
        };
        Rect {
            w: scale(self.w),
            h: scale(self.h),
            ..*self
        }
    }
}

/// One physical monitor: full bounds, working area, effective DPI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Monitor {
    pub device: String,
    pub workspace: Rect,
    pub work: Rect,
    pub dpi: u32,
    pub primary: bool,
}

impl Monitor {
    pub fn new(
        device: impl Into<String>,
        workspace: Rect,
        work: Rect,
        dpi: u32,
        primary: bool,
    ) -> Self {
        Self {
            device: device.into(),
            workspace,
            work,
            dpi,
            primary,
        }
    }
}

/// All monitors in the virtual desktop.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MonitorList {
    monitors: Vec<Monitor>,
}

impl MonitorList {
    pub fn new(monitors: Vec<Monitor>) -> Self {
        Self { monitors }
    }

    /// Enumerate monitors. No window is created; failures log and yield an empty
    /// list so the caller can fall back to a default rect.
    pub fn enumerate() -> Self {
        let mut raw: Vec<RawMonitor> = Vec::new();
        let data = LPARAM((&mut raw as *mut Vec<RawMonitor>) as isize);
        let ok = unsafe { EnumDisplayMonitors(None, None, Some(enum_monitor), data) };
        if !ok.as_bool() {
            warn!("EnumDisplayMonitors failed; using an empty monitor list");
            return Self::default();
        }

        let monitors = raw
            .into_iter()
            .map(|raw| Monitor {
                device: raw.device,
                workspace: raw.workspace,
                work: raw.work,
                dpi: raw.dpi,
                primary: raw.primary,
            })
            .collect();
        Self { monitors }
    }

    pub fn monitors(&self) -> &[Monitor] {
        &self.monitors
    }

    pub fn len(&self) -> usize {
        self.monitors.len()
    }

    pub fn is_empty(&self) -> bool {
        self.monitors.is_empty()
    }

    pub fn primary(&self) -> Option<&Monitor> {
        self.monitors
            .iter()
            .find(|monitor| monitor.primary)
            .or_else(|| self.monitors.first())
    }

    /// Monitor whose working area is closest to `point` (squared distance to the
    /// nearest point inside the work rect, ties broken by enumeration order).
    pub fn nearest(&self, point: (i64, i64)) -> Option<&Monitor> {
        self.monitors.iter().min_by_key(|monitor| {
            let dx = axis_distance(point.0, monitor.work.x as i64, monitor.work.right());
            let dy = axis_distance(point.1, monitor.work.y as i64, monitor.work.bottom());
            dx * dx + dy * dy
        })
    }

    /// Fraction of `rect` covered by the union of all working areas, `0.0..=1.0`.
    pub fn visible_fraction(&self, rect: &Rect) -> f64 {
        let area = rect.area();
        if area <= 0 {
            return 0.0;
        }
        let covered: i64 = self
            .monitors
            .iter()
            .map(|monitor| rect.intersection_area(&monitor.work))
            .sum();
        (covered as f64 / area as f64).clamp(0.0, 1.0)
    }

    /// True when at least half of the title bar lies inside some working area.
    pub fn title_bar_visible(&self, rect: &Rect, title_bar_height: i32) -> bool {
        if title_bar_height <= 0 {
            return false;
        }
        let title_bar = Rect {
            h: title_bar_height,
            ..*rect
        };
        let title_area = title_bar.area();
        if title_area <= 0 {
            return false;
        }
        let covered: i64 = self
            .monitors
            .iter()
            .map(|monitor| title_bar.intersection_area(&monitor.work))
            .sum();
        covered * 2 >= title_area
    }
}

fn axis_distance(value: i64, low: i64, high: i64) -> i64 {
    if value < low {
        low - value
    } else if value >= high {
        value - high
    } else {
        0
    }
}

struct RawMonitor {
    device: String,
    workspace: Rect,
    work: Rect,
    dpi: u32,
    primary: bool,
}

unsafe extern "system" fn enum_monitor(
    monitor: HMONITOR,
    _hdc: HDC,
    _clip: *mut RECT,
    data: LPARAM,
) -> BOOL {
    // SAFETY: `data` carries the `&mut Vec<RawMonitor>` passed by `enumerate`,
    // which outlives the synchronous enumeration.
    let out = unsafe { &mut *(data.0 as *mut Vec<RawMonitor>) };

    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    let ok = unsafe { GetMonitorInfoW(monitor, &mut info.monitorInfo) };
    if !ok.as_bool() {
        return BOOL(1);
    }

    let mut dpi_x = 0u32;
    let mut dpi_y = 0u32;
    let dpi = if unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) }
        .is_ok()
        && dpi_x > 0
    {
        dpi_x
    } else {
        96
    };

    let end = info
        .szDevice
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(info.szDevice.len());
    let device = String::from_utf16_lossy(&info.szDevice[..end]);

    out.push(RawMonitor {
        device,
        workspace: rect_from_win(info.monitorInfo.rcMonitor),
        work: rect_from_win(info.monitorInfo.rcWork),
        dpi,
        primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
    });
    BOOL(1)
}

fn rect_from_win(rect: RECT) -> Rect {
    Rect {
        x: rect.left,
        y: rect.top,
        w: rect.right.saturating_sub(rect.left),
        h: rect.bottom.saturating_sub(rect.top),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn primary() -> Monitor {
        Monitor::new(
            "PRIMARY",
            Rect::new(0, 0, 1920, 1080),
            Rect::new(0, 0, 1920, 1040),
            96,
            true,
        )
    }

    fn secondary() -> Monitor {
        Monitor::new(
            "SECONDARY",
            Rect::new(1920, 0, 1280, 800),
            Rect::new(1920, 0, 1280, 760),
            144,
            false,
        )
    }

    fn two() -> MonitorList {
        MonitorList::new(vec![primary(), secondary()])
    }

    #[test]
    fn rect_intersection_and_area() {
        let a = Rect::new(0, 0, 100, 100);
        let b = Rect::new(50, 50, 100, 100);
        assert_eq!(a.intersection(&b), Some(Rect::new(50, 50, 50, 50)));
        assert_eq!(a.intersection_area(&b), 2500);
        assert_eq!(a.intersection(&Rect::new(200, 0, 10, 10)), None);
        assert_eq!(a.intersection_area(&Rect::new(200, 0, 10, 10)), 0);
    }

    #[test]
    fn rect_clamp_and_center() {
        let rect = Rect::new(10, 20, 100, 100);
        let clamped = rect.clamp_size(720, 480, 1920, 1040);
        assert_eq!(clamped, Rect::new(10, 20, 720, 480));

        let huge = Rect::new(0, 0, 5000, 5000);
        assert_eq!(
            huge.clamp_size(720, 480, 1920, 1040),
            Rect::new(0, 0, 1920, 1040)
        );

        let centered = Rect::new(0, 0, 900, 600).center_in(&Rect::new(0, 0, 1920, 1040));
        assert_eq!(centered, Rect::new(510, 220, 900, 600));
    }

    #[test]
    fn dpi_scaling_keeps_top_left() {
        let rect = Rect::new(100, 200, 900, 600);
        assert_eq!(rect.scaled_for_dpi(96, 144), Rect::new(100, 200, 1350, 900));
        assert_eq!(rect.scaled_for_dpi(96, 96), rect);
        assert_eq!(rect.scaled_for_dpi(0, 144), rect);
    }

    #[test]
    fn nearest_uses_working_area_distance() {
        let monitors = two();
        assert_eq!(
            monitors.nearest((100, 100)).map(|m| m.device.as_str()),
            Some("PRIMARY")
        );
        assert_eq!(
            monitors.nearest((2500, 100)).map(|m| m.device.as_str()),
            Some("SECONDARY")
        );
        // Far off to the right: still the secondary.
        assert_eq!(
            monitors.nearest((9000, 100)).map(|m| m.device.as_str()),
            Some("SECONDARY")
        );
        assert_eq!(MonitorList::default().nearest((0, 0)), None);
    }

    #[test]
    fn visible_fraction_uses_all_work_areas() {
        let monitors = two();
        assert_eq!(
            monitors.visible_fraction(&Rect::new(100, 100, 900, 600)),
            1.0
        );
        assert_eq!(
            monitors.visible_fraction(&Rect::new(-100, 100, 900, 600)),
            800.0 / 900.0
        );
        assert_eq!(
            monitors.visible_fraction(&Rect::new(5000, 100, 900, 600)),
            0.0
        );
        assert_eq!(monitors.visible_fraction(&Rect::new(0, 0, 0, 0)), 0.0);
    }

    #[test]
    fn title_bar_visibility_needs_half_of_the_strip() {
        let monitors = two();
        assert!(monitors.title_bar_visible(&Rect::new(100, 100, 900, 600), 32));
        assert!(monitors.title_bar_visible(&Rect::new(-100, 100, 900, 600), 32));
        assert!(!monitors.title_bar_visible(&Rect::new(-800, 100, 900, 600), 32));
        assert!(!monitors.title_bar_visible(&Rect::new(100, -100, 900, 600), 32));
        assert!(!monitors.title_bar_visible(&Rect::new(100, 100, 900, 600), 0));
    }

    #[test]
    fn primary_flag_wins_then_first_monitor() {
        let monitors = two();
        assert_eq!(
            monitors.primary().map(|m| m.device.as_str()),
            Some("PRIMARY")
        );
        let no_primary = MonitorList::new(vec![secondary()]);
        assert_eq!(
            no_primary.primary().map(|m| m.device.as_str()),
            Some("SECONDARY")
        );
        assert_eq!(MonitorList::default().primary(), None);
    }

    #[test]
    fn enumeration_returns_plausible_monitors_without_windows() {
        let monitors = MonitorList::enumerate();
        for monitor in monitors.monitors() {
            assert!(monitor.work.w > 0 && monitor.work.h > 0);
            assert!(monitor.dpi > 0);
            assert!(monitor.workspace.w >= monitor.work.w);
        }
    }
}
