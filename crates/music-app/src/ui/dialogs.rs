//! In-app modal confirmations (`docs/ui.md` §4.1, §4.2).
//!
//! `egui::Modal` gives the semi-transparent backdrop and blocks input to the
//! shell behind it. Both dialogs are 360 wide, `#2A2A2C`, radius 8, buttons
//! right-aligned; the primary action is accent-coloured, except deletion,
//! which uses the danger red.

use egui::{Align, Button, Context, Id, Key, Label, Layout, Modal, RichText, TextEdit, Ui};
use music_core::{FolderId, TrackId};

use super::theme;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Dialog {
    RemoveFolder {
        id: FolderId,
        path: String,
        count: usize,
    },
    CleanMissing {
        count: usize,
    },
    DeleteTrack {
        id: TrackId,
        title: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogAction {
    Confirm,
    Cancel,
}

impl Dialog {
    pub fn title(&self) -> &'static str {
        match self {
            Self::RemoveFolder { .. } => "移除文件夹",
            Self::CleanMissing { .. } => "清理失效项",
            Self::DeleteTrack { .. } => "删除歌曲",
        }
    }

    pub fn confirm_label(&self) -> &'static str {
        match self {
            Self::RemoveFolder { .. } => "移除",
            Self::CleanMissing { .. } => "清理",
            Self::DeleteTrack { .. } => "删除",
        }
    }
}

/// Show the open dialog, if any. `Esc` cancels, `Enter` confirms.
pub fn show(ctx: &Context, dialog: &mut Option<Dialog>) -> Option<DialogAction> {
    let current = dialog.as_ref()?.clone();
    let escape = ctx.input(|i| i.key_pressed(Key::Escape));
    let enter = ctx.input(|i| i.key_pressed(Key::Enter));

    let mut action = None;
    Modal::new(Id::unique("app-dialog"))
        .frame(theme::popover_frame())
        .show(ctx, |ui| {
            ui.set_width(theme::DIALOG_W);
            ui.vertical(|ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(current.title())
                            .size(15.0)
                            .strong()
                            .color(theme::TEXT_PRIMARY),
                    )
                    .wrap(),
                );
                ui.add_space(theme::GAP_M);
                body(ui, &current);
                ui.add_space(theme::GAP_L);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let color = if matches!(current, Dialog::DeleteTrack { .. }) {
                        theme::DANGER
                    } else {
                        theme::ACCENT
                    };
                    if primary_button(ui, current.confirm_label(), color).clicked() {
                        action = Some(DialogAction::Confirm);
                    }
                    if ui
                        .add(Button::new(
                            RichText::new("取消").color(theme::TEXT_SECONDARY),
                        ))
                        .clicked()
                    {
                        action = Some(DialogAction::Cancel);
                    }
                });
            });
        });

    if action.is_none() {
        if escape {
            action = Some(DialogAction::Cancel);
        } else if enter {
            action = Some(DialogAction::Confirm);
        }
    }
    if action.is_some() {
        *dialog = None;
    }
    action
}

fn body(ui: &mut Ui, dialog: &Dialog) {
    let (text, bold) = match dialog {
        Dialog::RemoveFolder { path, count, .. } => (
            format!(
                "将从曲库中移除《{path}》及其 {} 首曲目，并删除它们的收藏。",
                super::topbar::format_count(*count)
            ),
            "磁盘文件不会被删除。",
        ),
        Dialog::CleanMissing { count } => (
            format!(
                "将移除 {} 首标记为缺失的曲目及它们的收藏。",
                super::topbar::format_count(*count)
            ),
            "磁盘文件不会被删除。",
        ),
        Dialog::DeleteTrack { title, .. } => (
            format!("将从磁盘删除《{title}》，并从曲库、收藏、最近播放和播放队列中移除。"),
            "文件会被永久删除，无法恢复。",
        ),
    };
    ui.add(
        egui::Label::new(
            RichText::new(text)
                .size(theme::FONT_BODY)
                .color(theme::TEXT_SECONDARY),
        )
        .wrap(),
    );
    ui.add(
        egui::Label::new(
            RichText::new(bold)
                .size(theme::FONT_BODY)
                .strong()
                .color(theme::TEXT_PRIMARY),
        )
        .wrap(),
    );
}

/// Values the right-click editor owns while its modal is open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrackEdit {
    pub id: TrackId,
    pub file_name: String,
    pub title: String,
    pub artist: String,
    /// One-shot request to put the caret in the title field.
    pub focus_title: bool,
    /// Set when a save was attempted with an empty title.
    pub error: bool,
}

impl TrackEdit {
    pub fn new(id: TrackId, file_name: String, title: String, artist: String) -> Self {
        Self {
            id,
            file_name,
            title,
            artist,
            focus_title: true,
            error: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditorAction {
    Save {
        id: TrackId,
        title: String,
        artist: String,
    },
    Cancel,
}

/// The right-click tag editor. `Esc` discards and `Enter` saves; both buttons
/// stay inside the modal. The caller pushes `UpdateTrackTags` on `Save`.
pub fn show_editor(ctx: &Context, editor: &mut Option<TrackEdit>) -> Option<EditorAction> {
    let escape = ctx.input(|input| input.key_pressed(Key::Escape));
    let enter = ctx.input(|input| input.key_pressed(Key::Enter));
    let mut clicked: Option<bool> = None; // true = save, false = discard
    {
        let edit = editor.as_mut()?;
        Modal::new(Id::unique("track-editor"))
            .frame(theme::popover_frame())
            .show(ctx, |ui| {
                ui.set_width(theme::DIALOG_W);
                ui.vertical(|ui| {
                    ui.add(
                        Label::new(
                            RichText::new("编辑歌曲信息")
                                .size(15.0)
                                .strong()
                                .color(theme::TEXT_PRIMARY),
                        )
                        .wrap(),
                    );
                    ui.add_space(theme::GAP_XS);
                    ui.add(
                        Label::new(
                            RichText::new(&edit.file_name)
                                .size(theme::FONT_DETAIL)
                                .color(theme::TEXT_WEAK),
                        )
                        .truncate(),
                    );
                    ui.add_space(theme::GAP_M);

                    field_label(ui, "标题");
                    let title = ui.add(
                        TextEdit::singleline(&mut edit.title)
                            .desired_width(f32::INFINITY)
                            .char_limit(512),
                    );
                    name_text_edit(&title, "标题");
                    if edit.focus_title {
                        title.request_focus();
                        edit.focus_title = false;
                    }
                    if title.changed() {
                        edit.error = false;
                    }

                    ui.add_space(theme::GAP_M);
                    field_label(ui, "艺术家");
                    let artist = ui.add(
                        TextEdit::singleline(&mut edit.artist)
                            .desired_width(f32::INFINITY)
                            .char_limit(512),
                    );
                    name_text_edit(&artist, "艺术家");

                    if edit.error {
                        ui.add_space(theme::GAP_S);
                        ui.add(
                            Label::new(
                                RichText::new("标题不能为空")
                                    .size(theme::FONT_DETAIL)
                                    .color(theme::DANGER),
                            )
                            .wrap(),
                        );
                    }

                    ui.add_space(theme::GAP_L);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if primary_button(ui, "保存", theme::ACCENT).clicked() {
                            clicked = Some(true);
                        }
                        if ui
                            .add(Button::new(
                                RichText::new("放弃").color(theme::TEXT_SECONDARY),
                            ))
                            .clicked()
                        {
                            clicked = Some(false);
                        }
                    });
                });
            });
    }

    if clicked == Some(false) || (clicked.is_none() && escape) {
        *editor = None;
        return Some(EditorAction::Cancel);
    }
    let save = clicked == Some(true) || (clicked.is_none() && enter);
    if !save {
        return None;
    }
    let edit = editor.as_ref()?;
    let title = edit.title.trim().to_owned();
    let artist = edit.artist.trim().to_owned();
    if title.is_empty() {
        if let Some(edit) = editor.as_mut() {
            edit.error = true;
        }
        return None;
    }
    let id = edit.id.clone();
    *editor = None;
    Some(EditorAction::Save { id, title, artist })
}

fn field_label(ui: &mut Ui, text: &str) {
    ui.add(
        Label::new(
            RichText::new(text)
                .size(theme::FONT_DETAIL)
                .color(theme::TEXT_SECONDARY),
        )
        .selectable(false),
    );
}

/// `TextEdit` has no label parameter, so name it directly in the accessibility
/// tree. Setting only the label leaves the widget's own text-value metadata
/// (and change notifications) intact.
fn name_text_edit(response: &egui::Response, label: &str) {
    response
        .ctx
        .accesskit_node_builder(response.id, |builder| builder.set_label(label));
}

fn primary_button(ui: &mut Ui, label: &str, color: egui::Color32) -> egui::Response {
    let button = Button::new(RichText::new(label).color(egui::Color32::WHITE))
        .fill(color)
        .min_size(egui::vec2(64.0, theme::CONTROL_H))
        .corner_radius(egui::CornerRadius::same(theme::CORNER as u8));
    ui.add(button)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_follow_ui_md() {
        let folder = Dialog::RemoveFolder {
            id: FolderId("d:\\music".into()),
            path: "D:\\Music".into(),
            count: 1204,
        };
        assert_eq!(folder.title(), "移除文件夹");
        assert_eq!(folder.confirm_label(), "移除");
        let clean = Dialog::CleanMissing { count: 3 };
        assert_eq!(clean.title(), "清理失效项");
        assert_eq!(clean.confirm_label(), "清理");
    }

    #[test]
    fn dialog_width_is_360() {
        assert_eq!(theme::DIALOG_W, 360.0);
    }
}
