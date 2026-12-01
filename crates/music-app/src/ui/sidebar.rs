//! Left navigation: the four views (`docs/ui.md` §1, §4, §6).
//!
//! Items are 44 high, 6-radius, selected items get `#2F2F33`. The accessible
//! name is exactly the view label, because kittest and UIA query by it.

use egui::{vec2, Align2, Color32, FontId, Response, RichText, Sense, Ui, WidgetInfo};
use music_core::ViewKind;

use super::theme;
use crate::app::UiState;

const VIEWS: [(ViewKind, &str); 4] = [
    (ViewKind::All, "全部歌曲"),
    (ViewKind::Favorites, "收藏"),
    (ViewKind::History, "最近播放"),
    (ViewKind::Queue, "播放队列"),
];

/// Draw the sidebar. Returns the view the user asked for, if any.
pub fn show(ui: &mut Ui, state: &UiState) -> Option<ViewKind> {
    let mut clicked = None;
    ui.vertical(|ui| {
        ui.add_space(theme::GAP_S);
        for (view, label) in VIEWS {
            if item(ui, label, state.view == view).clicked() {
                clicked = Some(view);
            }
            ui.add_space(theme::GAP_XS);
        }
    });
    clicked
}

fn item(ui: &mut Ui, label: &str, selected: bool) -> Response {
    let width = ui.available_width();
    let (rect, response) =
        ui.allocate_exact_size(vec2(width, theme::SIDEBAR_ITEM_H), Sense::click());
    let fill = if selected {
        theme::ROW_SELECTED
    } else if response.hovered() {
        theme::ROW_HOVER
    } else {
        Color32::TRANSPARENT
    };
    if fill != Color32::TRANSPARENT {
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(theme::CORNER as u8), fill);
    }
    let color = if selected {
        theme::TEXT_PRIMARY
    } else {
        theme::TEXT_SECONDARY
    };
    ui.painter().text(
        rect.left_center() + vec2(theme::GAP_M, 0.0),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(theme::FONT_BODY),
        color,
    );
    response.widget_info(|| WidgetInfo::selected(egui::Role::Button, true, selected, label));
    response
}

/// Small helper used by the empty states and top bar for the accent button.
pub fn accent_button(ui: &mut Ui, label: &str, width: f32) -> Response {
    let button = egui::Button::new(RichText::new(label).color(Color32::WHITE))
        .fill(theme::ACCENT)
        .min_size(vec2(width, theme::CONTROL_H))
        .corner_radius(egui::CornerRadius::same(theme::CORNER as u8));
    ui.add(button)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn view_labels_match_ui_md() {
        let labels: Vec<&str> = VIEWS.iter().map(|(_, label)| *label).collect();
        assert_eq!(labels, vec!["全部歌曲", "收藏", "最近播放", "播放队列"]);
    }
}
