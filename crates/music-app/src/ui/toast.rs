//! Transient status strip (`docs/ui.md` §1 “提示条”, §7).
//!
//! 24 points tall, appears only while a message is live, disappears after 3 s.
//! The message is rendered as a real [`egui::Label`] so kittest (and UIA) can
//! read it back by name.

use egui::{Align, Frame, Label, Layout, Margin, RichText, Ui};

use super::theme;

#[derive(Clone, Debug, PartialEq)]
pub struct Toast {
    pub text: String,
    pub until: f64,
}

impl Toast {
    /// Keep `text` on screen for three seconds starting at `now`.
    pub fn new(text: impl Into<String>, now: f64) -> Self {
        Self {
            text: text.into(),
            until: now + 3.0,
        }
    }

    pub fn visible(&self, now: f64) -> bool {
        now < self.until
    }
}

/// Draw the strip, dropping an expired toast first.
pub fn show(ui: &mut Ui, toast: &mut Option<Toast>, now: f64) {
    if toast.as_ref().is_some_and(|toast| !toast.visible(now)) {
        *toast = None;
    }
    let Some(active) = toast.as_ref() else {
        return;
    };
    let text = active.text.clone();
    Frame::new()
        .fill(theme::TOAST_BG)
        .inner_margin(Margin::symmetric(theme::GAP_M as i8, 0))
        .show(ui, |ui| {
            ui.set_height(theme::TOAST_H);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add(
                    Label::new(
                        RichText::new(text)
                            .size(theme::FONT_DETAIL)
                            .color(theme::TEXT_SECONDARY),
                    )
                    .truncate(),
                );
            });
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toast_expires_after_three_seconds() {
        let toast = Toast::new("无法播放：a.mp3", 10.0);
        assert!(toast.visible(10.0));
        assert!(toast.visible(12.999));
        assert!(!toast.visible(13.0));
    }
}
