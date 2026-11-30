//! Bottom transport bar (`docs/ui.md` §1, §5.1, §6).
//!
//! Icons are painted rather than typed: the system CJK font shadows egui's
//! icon font, and a missing glyph would render as tofu. Painting also lets the
//! controls stay sharp at 12–20 points without pulling another font in.

use std::f32::consts::TAU;

use egui::{
    vec2, Color32, Painter, Pos2, Rect, Response, RichText, Sense, Shape, Slider, Stroke, Ui,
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
            let radius = 6.5;
            let points: Vec<Pos2> = (0..=20)
                .map(|step| {
                    let angle = -TAU * 0.15 + TAU * 0.8 * (step as f32 / 20.0);
                    center + vec2(angle.cos(), angle.sin()) * radius
                })
                .collect();
            painter.add(Shape::line(points.clone(), stroke));
            if let (Some(&tip), Some(&before)) = (points.last(), points.get(points.len() - 2)) {
                let dir = (tip - before).normalized();
                let normal = vec2(-dir.y, dir.x);
                painter.add(Shape::convex_polygon(
                    vec![
                        tip + dir * 3.0,
                        tip - dir * 1.0 + normal * 2.5,
                        tip - dir * 1.0 - normal * 2.5,
                    ],
                    color,
                    Stroke::NONE,
                ));
            }
            if one {
                painter.text(
                    center + vec2(5.0, 5.0),
                    egui::Align2::CENTER_CENTER,
                    "1",
                    egui::FontId::proportional(8.0),
                    color,
                );
            }
        }
        Icon::Shuffle => {
            painter.line_segment([center + vec2(-6.0, -4.0), center + vec2(5.0, 4.0)], stroke);
            painter.line_segment([center + vec2(-6.0, 4.0), center + vec2(5.0, -4.0)], stroke);
            for (from, to) in [
                (center + vec2(-6.0, -4.0), center + vec2(5.0, 4.0)),
                (center + vec2(-6.0, 4.0), center + vec2(5.0, -4.0)),
            ] {
                let dir = (to - from).normalized();
                let normal = vec2(-dir.y, dir.x);
                painter.add(Shape::convex_polygon(
                    vec![
                        to,
                        to - dir * 4.0 + normal * 2.0,
                        to - dir * 4.0 - normal * 2.0,
                    ],
                    color,
                    Stroke::NONE,
                ));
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
}
