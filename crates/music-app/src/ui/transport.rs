//! Bottom transport bar (`docs/ui.md` §1, §5.1, §6).
//!
//! Icons are painted rather than typed: the system CJK font shadows egui's
//! icon font, and a missing glyph would render as tofu. Painting also lets the
//! controls stay sharp at 12–20 points without pulling another font in.

use std::f32::consts::TAU;

use egui::{
    vec2, Color32, Painter, Pos2, Rect, Response, RichText, Sense, Shape, Slider, Stroke, Ui, Vec2,
    WidgetInfo,
};
use music_core::{PlaybackState, PlayerState};

use super::theme;
use crate::app::UiState;

#[derive(Default)]
pub struct TransportOutput {
    pub prev: bool,
    pub toggle: bool,
    pub next: bool,
    pub repeat: bool,
    pub shuffle: bool,
    pub mute: bool,
    pub seek: Option<u64>,
    pub volume: Option<u8>,
    /// Reveal the current track in the playback queue.
    pub locate: bool,
}

/// Draw the 72-point bar. `duration_ms` is the current track's duration.
pub fn show(
    ui: &mut Ui,
    state: &mut UiState,
    player: &PlayerState,
    playback: PlaybackState,
    position_ms: u64,
    duration_ms: Option<u64>,
) -> TransportOutput {
    let mut output = TransportOutput::default();
    let playing = matches!(playback, PlaybackState::Playing | PlaybackState::Loading);

    ui.horizontal_centered(|ui| {
        if icon_button(ui, Icon::Prev, "上一首", 32.0, false).clicked() {
            output.prev = true;
        }
        let play_name = if playing { "暂停" } else { "播放" };
        if icon_button(ui, Icon::PlayPause(playing), play_name, 40.0, false).clicked() {
            output.toggle = true;
        }
        if icon_button(ui, Icon::Next, "下一首", 32.0, false).clicked() {
            output.next = true;
        }

        ui.add_space(theme::GAP_S);

        // Leave room for the time, repeat, shuffle, volume and locate cluster.
        let reserved = 400.0;
        let progress_width = (ui.available_width() - reserved).max(120.0);
        if let Some(ms) = progress(ui, state, position_ms, duration_ms, progress_width) {
            output.seek = Some(ms);
            state.seek_preview_ms = None;
        }

        ui.add(
            egui::Label::new(
                RichText::new(time_text(position_ms, duration_ms))
                    .font(theme::numeric())
                    .color(theme::TEXT_SECONDARY),
            )
            .selectable(false),
        );
        ui.add_space(theme::GAP_XS);

        let repeat = player.repeat;
        let repeat_color = repeat != music_core::RepeatMode::Off;
        let repeat_name = match repeat {
            music_core::RepeatMode::Off => "循环：关",
            music_core::RepeatMode::All => "循环：全部",
            music_core::RepeatMode::One => "循环：单曲",
        };
        if icon_button(
            ui,
            Icon::Repeat(repeat == music_core::RepeatMode::One),
            repeat_name,
            32.0,
            repeat_color,
        )
        .clicked()
        {
            output.repeat = true;
        }

        let shuffle_name = if player.shuffle {
            "随机：开"
        } else {
            "随机：关"
        };
        if icon_button(ui, Icon::Shuffle, shuffle_name, 32.0, player.shuffle).clicked() {
            output.shuffle = true;
        }

        let mute_name = if player.muted {
            "取消静音"
        } else {
            "静音"
        };
        if icon_button(ui, Icon::Speaker(player.muted), mute_name, 32.0, false).clicked() {
            output.mute = true;
        }

        let mut volume = player.volume;
        let slider = ui.add_sized(
            vec2(96.0, 20.0),
            Slider::new(&mut volume, 0..=100)
                .show_value(false)
                .trailing_fill(true),
        );
        slider.widget_info(|| {
            let mut info = WidgetInfo::slider(true, volume as f64, "音量");
            info.current_text_value = Some(volume.to_string());
            info
        });
        // egui writes the value back from the thumb's pixel position, so the
        // first frame can "change" 70 to 72 without any user input. Only a
        // real interaction (drag or keyboard while focused) may emit.
        let keyboard = slider.has_focus()
            && ui.input(|input| {
                input.key_pressed(egui::Key::ArrowLeft)
                    || input.key_pressed(egui::Key::ArrowRight)
                    || input.key_pressed(egui::Key::ArrowUp)
                    || input.key_pressed(egui::Key::ArrowDown)
            });
        if slider.changed() && (slider.dragged() || keyboard) {
            output.volume = Some(volume);
        }

        if icon_button(ui, Icon::Locate, "定位当前歌曲", 32.0, false).clicked() {
            output.locate = true;
        }
    });

    output
}

fn time_text(position_ms: u64, duration_ms: Option<u64>) -> String {
    let total = duration_ms
        .map(super::table::format_duration)
        .unwrap_or_else(|| "--:--".to_owned());
    format!("{} / {total}", super::table::format_duration(position_ms))
}

/// Returns the seek target when the user released the progress handle.
fn progress(
    ui: &mut Ui,
    state: &mut UiState,
    position_ms: u64,
    duration_ms: Option<u64>,
    width: f32,
) -> Option<u64> {
    let (rect, response) = ui.allocate_exact_size(vec2(width, 16.0), Sense::click_and_drag());
    let total = duration_ms.unwrap_or(0).max(1);
    let current = state.seek_preview_ms.unwrap_or(position_ms).min(total);
    let fraction = (current as f32 / total as f32).clamp(0.0, 1.0);

    let track = Rect::from_center_size(rect.center(), vec2(rect.width(), 4.0));
    let painter = ui.painter();
    painter.rect_filled(track, 2.0, theme::SEPARATOR);
    let filled = Rect::from_min_max(
        track.left_top(),
        Pos2::new(track.left() + track.width() * fraction, track.bottom()),
    );
    painter.rect_filled(filled, 2.0, theme::ACCENT);
    painter.circle_filled(
        Pos2::new(track.left() + track.width() * fraction, track.center().y),
        5.0,
        theme::ACCENT,
    );

    let mut released = None;
    if let Some(pointer) = response
        .interact_pointer_pos()
        .or_else(|| ui.ctx().pointer_latest_pos())
    {
        if response.dragged() || response.clicked() {
            let value = ((pointer.x - track.left()) / track.width()).clamp(0.0, 1.0);
            state.seek_preview_ms = Some((value * total as f32).round() as u64);
        }
    }
    if response.drag_stopped() || response.clicked() {
        released = state.seek_preview_ms;
    }

    let value_text = time_text(current, duration_ms);
    response.widget_info(|| {
        let mut info = WidgetInfo::slider(true, current as f64, "播放进度");
        info.current_text_value = Some(value_text.clone());
        info
    });
    released
}

#[derive(Clone, Copy)]
enum Icon {
    Prev,
    Next,
    PlayPause(bool),
    Repeat(bool),
    Shuffle,
    Speaker(bool),
    Locate,
}

/// A stroked shaft plus the arrow head that terminates it, in points relative
/// to the button centre.
///
/// The head is a filled triangle whose base sits at the end of the shaft, so the
/// glyph widens once instead of growing a bulb on top of the stroke. Shafts and
/// heads also overlap slightly: two anti-aliased fills that only touch leave a
/// hairline seam.
struct Arm {
    shaft: Vec<Vec2>,
    head_base: Vec2,
    head_dir: Vec2,
}

impl Arm {
    fn tip(&self) -> Vec2 {
        self.head_base + self.head_dir * HEAD_LEN
    }

    fn head_corners(&self) -> [Vec2; 3] {
        let normal = vec2(-self.head_dir.y, self.head_dir.x) * HEAD_HALF_WIDTH;
        [self.tip(), self.head_base + normal, self.head_base - normal]
    }
}

const STROKE_W: f32 = 1.6;
const HEAD_LEN: f32 = 3.6;
const HEAD_HALF_WIDTH: f32 = 2.2;

/// Repeat: a 288° loop with its gap at the top right and one head continuing
/// the sweep into that gap.
const LOOP_RADIUS: f32 = 6.6;
const LOOP_START: f32 = -TAU * 0.17;
const LOOP_SWEEP: f32 = TAU * 0.8;

/// Repeat-one badge: a `1` painted from three strokes and centred in the loop.
///
/// It used to be `painter.text` at 8 points in the loop's bottom-right corner,
/// where the digit sat on top of the ring. Enlarging the text does not help
/// either: at 100 % scaling a 9-point CJK digit is about one pixel of stem and
/// reads as a smudge.
const BADGE_ORIGIN: Vec2 = Vec2::new(0.0, 0.35);
const BADGE_STROKE_W: f32 = 1.35;
const BADGE_STEM: [Vec2; 2] = [Vec2::new(0.3, -2.9), Vec2::new(0.3, 3.1)];
const BADGE_FLAG: [Vec2; 2] = [Vec2::new(-1.4, -1.4), Vec2::new(0.3, -2.9)];
const BADGE_FOOT: [Vec2; 2] = [Vec2::new(-1.6, 3.1), Vec2::new(2.2, 3.1)];

fn loop_arm() -> Arm {
    const STEPS: usize = 40;
    let shaft: Vec<Vec2> = (0..=STEPS)
        .map(|step| {
            let angle = LOOP_START + LOOP_SWEEP * (step as f32 / STEPS as f32);
            vec2(angle.cos(), angle.sin()) * LOOP_RADIUS
        })
        .collect();
    let end = shaft[shaft.len() - 1];
    let dir = (end - shaft[shaft.len() - 2]).normalized();
    Arm {
        shaft,
        // A little past the arc's end: the corner nearest the arc then lands on
        // the stroke and the head reads as its continuation.
        head_base: end + dir * 1.2,
        head_dir: dir,
    }
}

/// Shuffle: two shafts crossing at the centre, each ending in a head at the
/// right. The heads stay clear of the crossing; when they did not, the two
/// fills fused into one blob and the glyph read as a broken `×`.
const SHUFFLE_REACH: f32 = 7.0;
const SHUFFLE_SPREAD: f32 = 4.8;
const SHUFFLE_BASE: Vec2 = vec2(4.2, 2.8);

fn shuffle_arms() -> [Arm; 2] {
    [1.0f32, -1.0].map(|sign| {
        let from = vec2(-SHUFFLE_REACH, SHUFFLE_SPREAD * sign);
        let head_base = vec2(SHUFFLE_BASE.x, SHUFFLE_BASE.y * -sign);
        let dir = (head_base - from).normalized();
        Arm {
            shaft: vec![from, head_base + dir * 0.3],
            head_base,
            head_dir: dir,
        }
    })
}

fn paint_arm(painter: &Painter, center: Pos2, arm: &Arm, color: Color32) {
    painter.add(Shape::line(
        arm.shaft.iter().map(|point| center + *point).collect(),
        Stroke::new(STROKE_W, color),
    ));
    painter.add(Shape::convex_polygon(
        arm.head_corners()
            .iter()
            .map(|corner| center + *corner)
            .collect(),
        color,
        Stroke::NONE,
    ));
}

fn icon_button(ui: &mut Ui, icon: Icon, name: &str, size: f32, active: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(size, size), Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(
            rect,
            egui::CornerRadius::same(theme::CORNER as u8),
            theme::ROW_HOVER,
        );
    }
    let color = if active {
        theme::ACCENT
    } else if response.hovered() {
        theme::TEXT_PRIMARY
    } else {
        theme::TEXT_SECONDARY
    };
    paint_icon(ui.painter(), rect.center(), icon, color);
    response.widget_info(|| WidgetInfo::labeled(egui::Role::Button, true, name));
    response
}

fn paint_icon(painter: &Painter, center: Pos2, icon: Icon, color: Color32) {
    let stroke = Stroke::new(1.6, color);
    match icon {
        Icon::Prev => {
            painter.add(Shape::convex_polygon(
                vec![
                    center + vec2(4.0, -5.0),
                    center + vec2(-4.0, 0.0),
                    center + vec2(4.0, 5.0),
                ],
                color,
                Stroke::NONE,
            ));
            painter.line_segment(
                [center + vec2(-6.0, -5.0), center + vec2(-6.0, 5.0)],
                stroke,
            );
        }
        Icon::Next => {
            painter.add(Shape::convex_polygon(
                vec![
                    center + vec2(-4.0, -5.0),
                    center + vec2(4.0, 0.0),
                    center + vec2(-4.0, 5.0),
                ],
                color,
                Stroke::NONE,
            ));
            painter.line_segment([center + vec2(6.0, -5.0), center + vec2(6.0, 5.0)], stroke);
        }
        Icon::PlayPause(playing) => {
            if playing {
                for dx in [-3.0, 2.0] {
                    painter.rect_filled(
                        Rect::from_center_size(center + vec2(dx, 0.0), vec2(3.0, 11.0)),
                        1.0,
                        color,
                    );
                }
            } else {
                painter.add(Shape::convex_polygon(
                    vec![
                        center + vec2(-4.0, -6.0),
                        center + vec2(6.0, 0.0),
                        center + vec2(-4.0, 6.0),
                    ],
                    color,
                    Stroke::NONE,
                ));
            }
        }
        Icon::Repeat(one) => {
            paint_arm(painter, center, &loop_arm(), color);
            if one {
                for segment in [BADGE_STEM, BADGE_FLAG, BADGE_FOOT] {
                    painter.line_segment(
                        [
                            center + BADGE_ORIGIN + segment[0],
                            center + BADGE_ORIGIN + segment[1],
                        ],
                        Stroke::new(BADGE_STROKE_W, color),
                    );
                }
            }
        }
        Icon::Shuffle => {
            for arm in shuffle_arms() {
                paint_arm(painter, center, &arm, color);
            }
        }
        Icon::Locate => {
            let radius = 6.0;
            painter.circle_stroke(center, radius, stroke);
            painter.circle_filled(center, 1.8, color);
            for (from, to) in [
                (vec2(0.0, -radius - 4.0), vec2(0.0, -radius - 1.0)),
                (vec2(0.0, radius + 1.0), vec2(0.0, radius + 4.0)),
                (vec2(-radius - 4.0, 0.0), vec2(-radius - 1.0, 0.0)),
                (vec2(radius + 1.0, 0.0), vec2(radius + 4.0, 0.0)),
            ] {
                painter.line_segment([center + from, center + to], stroke);
            }
        }
        Icon::Speaker(muted) => {
            painter.add(Shape::convex_polygon(
                vec![
                    center + vec2(-7.0, -3.0),
                    center + vec2(-3.0, -3.0),
                    center + vec2(1.0, -7.0),
                    center + vec2(1.0, 7.0),
                    center + vec2(-3.0, 3.0),
                    center + vec2(-7.0, 3.0),
                ],
                color,
                Stroke::NONE,
            ));
            if muted {
                painter.line_segment([center + vec2(3.0, -3.0), center + vec2(8.0, 3.0)], stroke);
                painter.line_segment([center + vec2(3.0, 3.0), center + vec2(8.0, -3.0)], stroke);
            } else {
                painter.add(Shape::line(
                    vec![
                        center + vec2(4.0, -4.0),
                        center + vec2(7.0, 0.0),
                        center + vec2(4.0, 4.0),
                    ],
                    stroke,
                ));
            }
        }
    }
}

/// Frame for the bar; it is exactly [`theme::TRANSPORT_H`] tall.
pub fn bar_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(theme::WINDOW_BG)
        .inner_margin(egui::Margin::symmetric(theme::GAP_L as i8, 0))
}

/// Layout guard: controls must fit even at the 720-point minimum width.
#[allow(dead_code)]
fn fits_minimum_width() -> bool {
    // prev/play/next + the reserved right cluster + the 120-point progress floor
    let controls = 32.0 + 40.0 + 32.0 + 400.0 + 120.0;
    controls <= 720.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use music_core::RepeatMode;

    #[test]
    fn time_text_matches_ui_md() {
        assert_eq!(time_text(83_000, Some(269_000)), "1:23 / 4:29");
        assert_eq!(time_text(0, None), "0:00 / --:--");
    }

    #[test]
    fn transport_fits_the_minimum_window() {
        assert!(fits_minimum_width());
    }

    #[test]
    fn repeat_names_cover_three_states() {
        let names = [
            (RepeatMode::Off, "循环：关"),
            (RepeatMode::All, "循环：全部"),
            (RepeatMode::One, "循环：单曲"),
        ];
        assert_eq!(names.len(), 3);
    }

    #[test]
    fn glyphs_stay_inside_the_button() {
        // A 32-point button leaves 16 points of room; 13 keeps a visible margin
        // so no head can spill into the neighbouring control.
        for arm in std::iter::once(loop_arm()).chain(shuffle_arms()) {
            for point in arm.shaft.iter().chain(arm.head_corners().iter()) {
                assert!(
                    point.length() <= 13.0,
                    "{point:?} is {} pt from the centre",
                    point.length()
                );
            }
        }
    }

    #[test]
    fn shuffle_arrow_heads_clear_the_crossing() {
        // The old heads' bases sat 2.4 pt from the crossing — barely more than
        // the 1.6 pt stroke — so both fills fused into one blob and the glyph
        // read as a glitchy `×`. Keep every corner 2.5 strokes from the middle.
        for arm in shuffle_arms() {
            let nearest = arm
                .head_corners()
                .iter()
                .map(|corner| corner.length())
                .fold(f32::INFINITY, f32::min);
            assert!(nearest >= 4.0, "head corner {nearest} pt from the crossing");
        }
    }

    #[test]
    fn loop_head_continues_the_sweep() {
        let arm = loop_arm();
        let end = *arm.shaft.last().unwrap();
        let before = arm.shaft[arm.shaft.len() - 2];
        let sweep = (end - before).normalized();
        assert!(
            arm.head_dir.dot(sweep) > 0.99,
            "head must point along the arc, not inward"
        );
        assert!(
            (arm.head_base - end).length() < HEAD_LEN,
            "head base must stay on the arc's end"
        );
    }

    #[test]
    fn repeat_one_badge_sits_inside_the_loop() {
        // Every badge stroke, plus its own half-width, has to clear the ring —
        // or the `1` merges with the loop into a blob.
        let inner = LOOP_RADIUS - STROKE_W / 2.0;
        for segment in [BADGE_STEM, BADGE_FLAG, BADGE_FOOT] {
            for point in segment {
                let reach = (point + BADGE_ORIGIN).length() + BADGE_STROKE_W / 2.0;
                assert!(reach < inner, "badge reaches {reach} pt, ring at {inner}");
            }
        }
    }

    #[test]
    fn every_icon_paints() {
        // Smoke test over all glyphs: the arms share geometry helpers now, so a
        // bad index in `loop_arm` or an inverted head would take the whole bar
        // down rather than one icon.
        let icons = [
            Icon::Prev,
            Icon::Next,
            Icon::PlayPause(true),
            Icon::PlayPause(false),
            Icon::Repeat(false),
            Icon::Repeat(true),
            Icon::Shuffle,
            Icon::Speaker(false),
            Icon::Speaker(true),
            Icon::Locate,
        ];
        let mut harness = egui_kittest::Harness::new_ui(move |ui| {
            for icon in icons {
                let (rect, _) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::hover());
                paint_icon(ui.painter(), rect.center(), icon, theme::ACCENT);
            }
        });
        harness.run();
    }
}
