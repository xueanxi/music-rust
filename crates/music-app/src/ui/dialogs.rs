//! In-app modal confirmations (`docs/ui.md` §4.1, §4.2).
//!
//! `egui::Modal` gives the semi-transparent backdrop and blocks input to the
//! shell behind it. Both dialogs are 360 wide, `#2A2A2C`, radius 8, buttons
//! right-aligned with the primary action in the accent colour.

use egui::{Align, Button, Context, Id, Key, Layout, Modal, RichText, Ui};
use music_core::FolderId;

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
        }
    }

    pub fn confirm_label(&self) -> &'static str {
        match self {
            Self::RemoveFolder { .. } => "移除",
            Self::CleanMissing { .. } => "清理",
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
                    if primary_button(ui, current.confirm_label()).clicked() {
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

fn primary_button(ui: &mut Ui, label: &str) -> egui::Response {
    let button = Button::new(RichText::new(label).color(egui::Color32::WHITE))
        .fill(theme::ACCENT)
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
