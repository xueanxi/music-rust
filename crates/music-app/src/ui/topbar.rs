//! Top bar: search, track count, folder popover and the import button
//! (`docs/ui.md` §1, §4.1, §5.2, §6).

use egui::{
    vec2, Align, Button, Id, Label, Layout, Popup, PopupCloseBehavior, RichText, TextEdit, Ui,
    WidgetInfo,
};
use music_core::{FolderId, Library, ScanProgress, TrackProblem};

use super::dialogs::Dialog;
use super::{sidebar, theme};
use crate::app::UiState;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TopbarOutput {
    pub add_folder: bool,
    pub rescan: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum PopoverAction {
    Remove(FolderId),
    Rescan,
    Clean,
}

/// Draw the bar. Opens folder dialogs directly on `state`.
pub fn show(
    ui: &mut Ui,
    state: &mut UiState,
    library: &Library,
    scan: ScanProgress,
    visible_count: usize,
) -> TopbarOutput {
    let mut output = TopbarOutput::default();
    let mut action: Option<PopoverAction> = None;
    let missing = missing_count(library);

    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
        // 320 at the default width; at the 720 minimum the bar would overflow,
        // so the box shrinks before the right-hand button group does.
        let search_width = (ui.available_width() - 220.0).clamp(180.0, theme::SEARCH_W);
        let search = ui.add_sized(
            vec2(search_width, theme::CONTROL_H),
            TextEdit::singleline(&mut state.search)
                .hint_text("搜索标题、艺术家…")
                .font(theme::body())
                .text_color(theme::TEXT_PRIMARY)
                .background_color(theme::SIDEBAR_BG)
                .margin(vec2(theme::GAP_S, 6.0)),
        );
        state.editing_search = search.has_focus();
        if search.changed() {
            state.search_changed_at = Some(ui.input(|input| input.time));
        }
        search.widget_info(|| WidgetInfo::labeled(egui::Role::TextInput, true, "搜索"));

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if sidebar::accent_button(ui, "添加文件夹", theme::PRIMARY_BUTTON_W).clicked() {
                output.add_folder = true;
            }

            let folders = Button::new(RichText::new(format!("文件夹 ({})", library.folders.len())))
                .min_size(vec2(theme::SMALL_BUTTON_W, theme::CONTROL_H))
                .corner_radius(egui::CornerRadius::same(theme::CORNER as u8));
            let folders = ui.add(folders);
            folders.widget_info(|| WidgetInfo::labeled(egui::Role::Button, true, "文件夹列表"));

            if ui.ctx().content_rect().width() >= 820.0 {
                let text = if scan.scanning {
                    format!(
                        "正在扫描 {} / {}",
                        format_count(scan.done),
                        format_count(scan.total)
                    )
                } else {
                    format!("{} 首", format_count(visible_count))
                };
                ui.add(Label::new(
                    RichText::new(text)
                        .size(theme::FONT_DETAIL)
                        .color(theme::TEXT_WEAK),
                ));
            }

            let popup_id = Id::unique("folder-popover");
            Popup::from_toggle_button_response(&folders)
                .id(popup_id)
                .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
                .width(theme::POPOVER_W)
                .frame(theme::popover_frame())
                .show(|ui| {
                    action = popover_body(ui, library, missing);
                });
            state.folders_open = Popup::is_id_open(ui.ctx(), popup_id);
        });
    });

    let acted = action.is_some();
    match action {
        Some(PopoverAction::Remove(id)) => {
            let path = library
                .folder(&id)
                .map(|folder| folder.path.clone())
                .unwrap_or_default();
            let count = tracks_in_folder(library, &id);
            state.dialog = Some(Dialog::RemoveFolder { id, path, count });
        }
        Some(PopoverAction::Rescan) => {
            output.rescan = true;
        }
        Some(PopoverAction::Clean) => {
            state.dialog = Some(Dialog::CleanMissing { count: missing });
        }
        None => {}
    }
    if acted {
        Popup::close_id(ui.ctx(), Id::unique("folder-popover"));
        state.folders_open = false;
    }

    output
}

fn popover_body(ui: &mut Ui, library: &Library, missing: usize) -> Option<PopoverAction> {
    let mut action = None;
    ui.set_width(theme::POPOVER_W - 2.0 * theme::GAP_M);
    ui.add(
        Label::new(
            RichText::new("已添加的文件夹")
                .size(theme::FONT_DETAIL)
                .color(theme::TEXT_WEAK),
        )
        .selectable(false),
    );
    ui.add_space(theme::GAP_XS);

    for folder in &library.folders {
        let count = tracks_in_folder(library, &folder.id);
        let display = if folder.unavailable {
            format!("⚠ {}（不可访问）", folder.path)
        } else {
            folder.path.clone()
        };
        ui.horizontal(|ui| {
            let remove_width = 48.0;
            let text_width = (ui.available_width() - remove_width - 56.0 - theme::GAP_S).max(80.0);
            ui.add_sized(
                vec2(text_width, 20.0),
                Label::new(RichText::new(display).size(theme::FONT_BODY).color(
                    if folder.unavailable {
                        theme::TEXT_MISSING
                    } else {
                        theme::TEXT_PRIMARY
                    },
                ))
                .truncate()
                .selectable(false),
            );
            ui.add(
                Label::new(
                    RichText::new(format!("{} 首", format_count(count)))
                        .size(theme::FONT_DETAIL)
                        .color(theme::TEXT_WEAK),
                )
                .selectable(false),
            );
            let remove = ui.add(
                Button::new(
                    RichText::new("移除")
                        .size(theme::FONT_DETAIL)
                        .color(theme::TEXT_SECONDARY),
                )
                .min_size(vec2(remove_width, 20.0)),
            );
            let name = format!("移除文件夹 {}", folder.path);
            remove.widget_info(|| WidgetInfo::labeled(egui::Role::Button, true, name.clone()));
            if remove.clicked() {
                action = Some(PopoverAction::Remove(folder.id.clone()));
            }
        });
    }

    theme::separator(ui);
    ui.add_space(theme::GAP_XS);
    ui.horizontal(|ui| {
        if ui.add(Button::new(RichText::new("全部重扫"))).clicked() {
            action = Some(PopoverAction::Rescan);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if missing > 0 {
                let clean = ui.add(Button::new(RichText::new(format!(
                    "清理失效项 ({missing})"
                ))));
                clean.widget_info(|| WidgetInfo::labeled(egui::Role::Button, true, "清理失效项"));
                if clean.clicked() {
                    action = Some(PopoverAction::Clean);
                }
            }
        });
    });
    action
}

fn missing_count(library: &Library) -> usize {
    library
        .tracks
        .values()
        .filter(|track| track.problem == Some(TrackProblem::Missing))
        .count()
}

fn tracks_in_folder(library: &Library, folder: &FolderId) -> usize {
    library
        .tracks
        .keys()
        .filter(|id| is_under(&id.0, &folder.0))
        .count()
}

fn is_under(id: &str, parent: &str) -> bool {
    id == parent
        || id
            .strip_prefix(parent)
            .is_some_and(|rest| rest.starts_with('\\'))
}

/// `1234` -> `1,234`.
pub fn format_count(value: usize) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_are_grouped_thousands() {
        assert_eq!(format_count(0), "0");
        assert_eq!(format_count(7), "7");
        assert_eq!(format_count(1000), "1,000");
        assert_eq!(format_count(1204), "1,204");
        assert_eq!(format_count(1_234_567), "1,234,567");
    }

    #[test]
    fn is_under_matches_children_only() {
        assert!(is_under(r"d:\music\a.mp3", r"d:\music"));
        assert!(!is_under(r"d:\music2\a.mp3", r"d:\music"));
        assert!(is_under(r"d:\music", r"d:\music"));
    }
}
