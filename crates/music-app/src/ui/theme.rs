//! Colours, type sizes and spacing from `docs/ui.md` §2–§3.
//!
//! Everything the shell paints is defined here so a colour never leaks into a
//! widget module. Sizes are logical pixels (egui points).

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{
    Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Frame, Margin, TextStyle,
    Theme,
};

// ---------------------------------------------------------------------------
// §2 Colours
// ---------------------------------------------------------------------------

pub const WINDOW_BG: Color32 = Color32::from_rgb(0x1C, 0x1C, 0x1E);
pub const SIDEBAR_BG: Color32 = Color32::from_rgb(0x16, 0x16, 0x18);
pub const ROW_HOVER: Color32 = Color32::from_rgb(0x26, 0x26, 0x28);
pub const ROW_SELECTED: Color32 = Color32::from_rgb(0x2F, 0x2F, 0x33);
pub const SEPARATOR: Color32 = Color32::from_rgb(0x24, 0x24, 0x26);
pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(0xF2, 0xF2, 0xF7);
pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(0xA1, 0xA1, 0xA6);
pub const TEXT_WEAK: Color32 = Color32::from_rgb(0x8E, 0x8E, 0x93);
pub const ACCENT: Color32 = Color32::from_rgb(0x0A, 0x84, 0xFF);
/// Destructive action (delete confirm).
pub const DANGER: Color32 = Color32::from_rgb(0xFF, 0x45, 0x3A);
pub const TEXT_MISSING: Color32 = Color32::from_rgb(0x5A, 0x5A, 0x5E);
pub const TOAST_BG: Color32 = Color32::from_rgb(0x2A, 0x2A, 0x2C);
/// Same value as [`TOAST_BG`]; used for dialogs (§4.2).
pub const DIALOG_BG: Color32 = TOAST_BG;

// ---------------------------------------------------------------------------
// §3 Type sizes
// ---------------------------------------------------------------------------

pub const FONT_BODY: f32 = 13.0;
pub const FONT_ROW_TITLE: f32 = 14.0;
pub const FONT_DETAIL: f32 = 12.0;

pub fn body() -> FontId {
    FontId::proportional(FONT_BODY)
}

pub fn row_title() -> FontId {
    FontId::proportional(FONT_ROW_TITLE)
}

pub fn detail() -> FontId {
    FontId::proportional(FONT_DETAIL)
}

pub fn numeric() -> FontId {
    FontId::monospace(FONT_DETAIL)
}

// ---------------------------------------------------------------------------
// §1 Sizes and spacing
// ---------------------------------------------------------------------------

pub const SIDEBAR_W: f32 = 160.0;
pub const SIDEBAR_ITEM_H: f32 = 44.0;
pub const TOPBAR_H: f32 = 56.0;
pub const HEADER_H: f32 = 28.0;
pub const ROW_H: f32 = 40.0;
pub const TOAST_H: f32 = 24.0;
pub const TRANSPORT_H: f32 = 72.0;
pub const SEARCH_W: f32 = 320.0;
pub const CONTROL_H: f32 = 32.0;
pub const SMALL_BUTTON_W: f32 = 96.0;
pub const PRIMARY_BUTTON_W: f32 = 104.0;
pub const POPOVER_W: f32 = 360.0;
pub const DIALOG_W: f32 = 360.0;
pub const CORNER: f32 = 6.0;
pub const CORNER_LG: f32 = 8.0;

pub const GAP_XS: f32 = 4.0;
pub const GAP_S: f32 = 8.0;
pub const GAP_M: f32 = 12.0;
pub const GAP_L: f32 = 16.0;

// ---------------------------------------------------------------------------
// Fonts (§3, architecture.md §1.3)
// ---------------------------------------------------------------------------

/// Text-symbol fallback (`♡`, `⚠`, `▲`/`▼` on builds where YaHei lacks them).
pub const SYMBOL_FONT: &str = r"C:\Windows\Fonts\seguisym.ttf";

/// Largest glyph atlas we keep, in bytes (RGBA, CPU side).
///
/// egui never shrinks its atlas by itself: it only clears when the texture is
/// over 80% of a 16k-tall (1 GiB) atlas. At 200% DPI a fully scrolled CJK
/// library reached 32 MB in the probe, which dominates the app's private
/// working set. One screenful at 200% is ~2 MB (10–20 rows), so 4 MiB leaves
/// about two screens of headroom and bounds the atlas at 4 MB.
pub const ATLAS_CAP_BYTES: usize = 4 * 1024 * 1024;

/// Minimum time between two atlas rebuilds, so fast scrolling cannot force a
/// re-rasterisation on every frame.
pub const ATLAS_REBUILD_COOLDOWN: Duration = Duration::from_secs(5);

/// Bytes occupied by an RGBA atlas of `size`.
pub fn atlas_bytes([w, h]: [usize; 2]) -> usize {
    w.saturating_mul(h).saturating_mul(4)
}

/// Decides when the glyph atlas has grown past [`ATLAS_CAP_BYTES`].
///
/// Rebuilding re-registers the same fonts with a one-ulp scale nudge: egui
/// compares font definitions before reloading, and the nudge is the cheap,
/// visually invisible way to make them differ (`FontData::eq` short-circuits on
/// the tweak, so it never memcmps the 20 MB font file). The next pass drops the
/// old atlas and rasterises only what is on screen again.
#[derive(Debug, Default)]
pub struct AtlasBudget {
    last_rebuild: Option<Instant>,
    variant: bool,
}

impl AtlasBudget {
    pub fn new() -> Self {
        Self::default()
    }

    /// `true` when the caller should call [`rebuild_fonts`] now.
    pub fn should_rebuild(&mut self, size: [usize; 2], now: Instant) -> bool {
        if atlas_bytes(size) <= ATLAS_CAP_BYTES {
            return false;
        }
        if let Some(last) = self.last_rebuild {
            if now.saturating_duration_since(last) < ATLAS_REBUILD_COOLDOWN {
                return false;
            }
        }
        self.last_rebuild = Some(now);
        self.variant = !self.variant;
        true
    }

    /// The nudge state for the next [`rebuild_fonts`] call.
    pub fn variant(&self) -> bool {
        self.variant
    }
}

/// Register the mmapped system CJK font without copying it.
///
/// `msyh.ttc` goes first in the proportional family so Chinese text is shaped
/// by Microsoft YaHei. It is appended to the monospace family instead: putting
/// it first there shadows egui's icon font, which turns `▶`/`⏸` into tofu, and
/// it would also stop digits from using the monospace face.
pub fn setup_fonts(ctx: &egui::Context) {
    install_fonts(ctx, false);
}

/// Re-register the fonts to drop the accumulated glyph atlas (see
/// [`AtlasBudget`]). Returns `false` when the system font is unavailable and
/// nothing was installed.
pub fn rebuild_fonts(ctx: &egui::Context, nudge: bool) -> bool {
    install_fonts(ctx, nudge)
}

fn install_fonts(ctx: &egui::Context, nudge: bool) -> bool {
    let Some(font) = music_platform::font::load_system_cjk() else {
        tracing::warn!("falling back to egui default fonts; Chinese will render as boxes");
        return false;
    };
    let mut data = FontData::from_blob(font.blob(), font.index);
    if nudge {
        // One ulp: invisible at any font size, but makes the definitions differ
        // from the installed set so `set_fonts` reloads them.
        data.tweak.scale = 1.0 + f32::EPSILON;
    }
    let mut fonts = FontDefinitions::default();
    fonts
        .font_data
        .insert("system-cjk".to_owned(), Arc::new(data));
    if let Some(family) = fonts.families.get_mut(&FontFamily::Proportional) {
        family.insert(0, "system-cjk".to_owned());
    }
    if let Some(family) = fonts.families.get_mut(&FontFamily::Monospace) {
        family.push("system-cjk".to_owned());
    }

    // `ui.md` §4 uses `♡` in the favourites empty state; Microsoft YaHei has no
    // glyph for it and egui's bundled fonts do not either. Segoe UI Symbol is a
    // pure fallback (appended, never first), so it only fills symbol gaps.
    if let Some(symbols) = music_platform::font::load_from(Path::new(SYMBOL_FONT)) {
        fonts.font_data.insert(
            "system-symbols".to_owned(),
            Arc::new(FontData::from_blob(symbols.blob(), symbols.index)),
        );
        for family in [FontFamily::Proportional, FontFamily::Monospace] {
            if let Some(list) = fonts.families.get_mut(&family) {
                list.push("system-symbols".to_owned());
            }
        }
    } else {
        tracing::warn!("symbol fallback font missing; ♡ and ⚠ may render as boxes");
    }

    ctx.set_fonts(fonts);
    true
}

// ---------------------------------------------------------------------------
// Style
// ---------------------------------------------------------------------------

/// Install colours, corner radii and type sizes on `ctx`.
pub fn apply_style(ctx: &egui::Context) {
    let mut style = (*ctx.style_of(Theme::Dark)).clone();

    let mut visuals = egui::Visuals::dark();
    visuals.window_fill = WINDOW_BG;
    visuals.panel_fill = WINDOW_BG;
    visuals.extreme_bg_color = SIDEBAR_BG;
    visuals.faint_bg_color = SEPARATOR;
    visuals.code_bg_color = SIDEBAR_BG;
    visuals.override_text_color = Some(TEXT_PRIMARY);
    visuals.weak_text_color = Some(TEXT_SECONDARY);
    visuals.hyperlink_color = ACCENT;
    visuals.window_corner_radius = CornerRadius::same(CORNER_LG as u8);
    visuals.window_shadow = egui::epaint::Shadow::NONE;
    visuals.popup_shadow = egui::epaint::Shadow::NONE;
    visuals.window_stroke = egui::Stroke::NONE;
    visuals.striped = false;
    visuals.slider_trailing_fill = true;

    // Table rows use `selection.bg_fill` for the selected background, so it is
    // the spec's row colour, not the accent (ui.md §2).
    visuals.selection.bg_fill = ROW_SELECTED;
    visuals.selection.stroke = egui::Stroke::new(1.0, TEXT_PRIMARY);

    for widget in [
        &mut visuals.widgets.noninteractive,
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
    ] {
        widget.corner_radius = CornerRadius::same(CORNER as u8);
        widget.bg_stroke = egui::Stroke::NONE;
        widget.fg_stroke = egui::Stroke::new(1.0, TEXT_PRIMARY);
        widget.expansion = 0.0;
    }
    visuals.widgets.noninteractive.bg_fill = Color32::TRANSPARENT;
    visuals.widgets.noninteractive.weak_bg_fill = Color32::TRANSPARENT;
    visuals.widgets.noninteractive.fg_stroke = egui::Stroke::new(1.0, TEXT_SECONDARY);

    visuals.widgets.inactive.bg_fill = ROW_HOVER;
    visuals.widgets.inactive.weak_bg_fill = ROW_HOVER;
    visuals.widgets.inactive.fg_stroke = egui::Stroke::new(1.0, TEXT_PRIMARY);

    visuals.widgets.hovered.bg_fill = ROW_HOVER;
    visuals.widgets.hovered.weak_bg_fill = ROW_HOVER;
    visuals.widgets.hovered.fg_stroke = egui::Stroke::new(1.0, TEXT_PRIMARY);

    visuals.widgets.active.bg_fill = ROW_SELECTED;
    visuals.widgets.active.weak_bg_fill = ROW_SELECTED;
    visuals.widgets.active.fg_stroke = egui::Stroke::new(1.0, TEXT_PRIMARY);

    visuals.widgets.open.bg_fill = ROW_HOVER;
    visuals.widgets.open.weak_bg_fill = ROW_HOVER;

    style.visuals = visuals;

    style.spacing.item_spacing = egui::vec2(GAP_S, GAP_S);
    style.spacing.button_padding = egui::vec2(GAP_M, GAP_XS);
    style.spacing.interact_size = egui::vec2(32.0, CONTROL_H);
    style.spacing.slider_width = 96.0;

    style.text_styles = [
        (TextStyle::Body, body()),
        (TextStyle::Button, body()),
        (TextStyle::Small, detail()),
        (TextStyle::Monospace, numeric()),
        (TextStyle::Heading, FontId::proportional(18.0)),
    ]
    .into();

    // egui 0.37 keeps a dark and a light style; pin both so a system theme
    // switch can never repaint the app light.
    ctx.set_style_of(Theme::Dark, style.clone());
    ctx.set_style_of(Theme::Light, style);
    ctx.set_theme(Theme::Dark);
}

/// Frameless full-window surface.
pub fn window_frame() -> Frame {
    Frame::new().fill(WINDOW_BG)
}

pub fn panel_frame(fill: Color32) -> Frame {
    Frame::new().fill(fill)
}

pub fn sidebar_frame() -> Frame {
    Frame::new()
        .fill(SIDEBAR_BG)
        .inner_margin(Margin::symmetric(GAP_S as i8, GAP_S as i8))
}

pub fn popover_frame() -> Frame {
    Frame::new()
        .fill(TOAST_BG)
        .corner_radius(CornerRadius::same(CORNER_LG as u8))
        .inner_margin(Margin::same(GAP_M as i8))
}

/// Horizontal separator line, one point tall.
pub fn separator(ui: &mut egui::Ui) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 1.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 0.0, SEPARATOR);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_match_ui_md() {
        assert_eq!(WINDOW_BG, Color32::from_hex("#1C1C1E").unwrap());
        assert_eq!(SIDEBAR_BG, Color32::from_hex("#161618").unwrap());
        assert_eq!(ROW_HOVER, Color32::from_hex("#262628").unwrap());
        assert_eq!(ROW_SELECTED, Color32::from_hex("#2F2F33").unwrap());
        assert_eq!(SEPARATOR, Color32::from_hex("#242426").unwrap());
        assert_eq!(TEXT_PRIMARY, Color32::from_hex("#F2F2F7").unwrap());
        assert_eq!(TEXT_SECONDARY, Color32::from_hex("#A1A1A6").unwrap());
        assert_eq!(TEXT_WEAK, Color32::from_hex("#8E8E93").unwrap());
        assert_eq!(ACCENT, Color32::from_hex("#0A84FF").unwrap());
        assert_eq!(TEXT_MISSING, Color32::from_hex("#5A5A5E").unwrap());
        assert_eq!(TOAST_BG, Color32::from_hex("#2A2A2C").unwrap());
    }

    #[test]
    fn sizes_match_ui_md() {
        assert_eq!(SIDEBAR_W, 160.0);
        assert_eq!(SIDEBAR_ITEM_H, 44.0);
        assert_eq!(TOPBAR_H, 56.0);
        assert_eq!(HEADER_H, 28.0);
        assert_eq!(ROW_H, 40.0);
        assert_eq!(TOAST_H, 24.0);
        assert_eq!(TRANSPORT_H, 72.0);
        assert_eq!(SEARCH_W, 320.0);
        assert_eq!(PRIMARY_BUTTON_W, 104.0);
        assert_eq!(SMALL_BUTTON_W, 96.0);
        assert_eq!(POPOVER_W, 360.0);
        assert_eq!(DIALOG_W, 360.0);
    }

    #[test]
    fn one_screen_at_200_percent_fits_the_cap() {
        // 10 rows of CJK text at 2x measured 16384x32; 50 rows 16384x64.
        assert!(atlas_bytes([16384, 32]) <= ATLAS_CAP_BYTES);
        assert!(atlas_bytes([16384, 64]) <= ATLAS_CAP_BYTES);
        assert!(atlas_bytes([16384, 96]) > ATLAS_CAP_BYTES);
    }

    #[test]
    fn atlas_rebuild_is_rate_limited_and_toggles_the_nudge() {
        let mut budget = AtlasBudget::new();
        let t0 = Instant::now();
        assert!(!budget.should_rebuild([16384, 32], t0));
        assert!(budget.should_rebuild([16384, 128], t0));
        assert!(budget.variant());

        // Over the cap, but inside the cooldown: no second rebuild.
        assert!(!budget.should_rebuild([16384, 128], t0 + ATLAS_REBUILD_COOLDOWN / 2));
        assert!(budget.should_rebuild([16384, 128], t0 + ATLAS_REBUILD_COOLDOWN));
        assert!(!budget.variant());

        // Back under the cap: nothing to do, even after the cooldown.
        assert!(!budget.should_rebuild([16384, 32], t0 + ATLAS_REBUILD_COOLDOWN * 2));
    }
}
