//! Headless check for the glyph-atlas cap (`docs/decisions.md` T20).
//!
//! No window and no GPU: an `egui::Context` rasterises CJK glyphs at 200% DPI
//! until the atlas is over the cap, then a rebuild must drop it back to the
//! initial 2 MB.

use egui::{pos2, vec2, Color32, Context, FontId, RawInput, Rect};
use music_app::ui::theme;

#[test]
fn rebuilding_fonts_drops_the_accumulated_atlas() {
    if music_platform::font::load_system_cjk().is_none() {
        // The cap logic is still covered by the unit tests; this check needs
        // the real Windows font to grow past 4 MB.
        return;
    }

    let ctx = Context::default();
    ctx.set_pixels_per_point(2.0);
    theme::setup_fonts(&ctx);

    // 1800 distinct CJK glyphs × three sizes ≈ 20 MB at 2x.
    let text: String = (0x4E00u32..0x4E00 + 1800)
        .filter_map(char::from_u32)
        .collect();
    let raw = RawInput {
        screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 600.0))),
        max_texture_side: Some(16384),
        ..Default::default()
    };
    let mut output = ctx.run_pass(raw, |ctx| {
        for size in [14.0, 13.0, 12.0] {
            let _ = ctx.fonts_mut(|fonts| {
                fonts.layout(
                    text.clone(),
                    FontId::proportional(size),
                    Color32::WHITE,
                    f32::INFINITY,
                )
            });
        }
    });
    output.textures_delta.clear();

    let [w, h] = ctx.fonts(|fonts| fonts.font_image_size());
    let before = theme::atlas_bytes([w, h]);
    assert!(
        before > theme::ATLAS_CAP_BYTES,
        "atlas stayed at {w}x{h} ({before} bytes)"
    );

    assert!(theme::rebuild_fonts(&ctx, true));
    let mut output = ctx.run_pass(RawInput::default(), |_| {});
    output.textures_delta.clear();

    let [w, h] = ctx.fonts(|fonts| fonts.font_image_size());
    let after = theme::atlas_bytes([w, h]);
    assert!(
        after < before,
        "atlas did not shrink: {before} -> {after} bytes"
    );
    assert!(
        after <= theme::ATLAS_CAP_BYTES,
        "rebuilt atlas is {w}x{h} ({after} bytes)"
    );
}
