//! Shared headless UI driver for interaction tests.

#![allow(dead_code)]

use egui_kittest::{kittest::Queryable, Harness};
use music_app::ui::theme;
use music_app::{App, FakeBackend, UiState};

pub fn harness_with(size: egui::Vec2) -> Harness<'static, App> {
    Harness::builder()
        .with_size(size)
        .with_context_setup(|ctx| {
            theme::setup_fonts(ctx);
            theme::apply_style(ctx);
        })
        .build_ui_state(
            |ui, app: &mut App| app.ui(ui),
            App::new(Box::new(FakeBackend::sample()), UiState::default()),
        )
}

pub fn harness() -> Harness<'static, App> {
    harness_with(egui::vec2(900.0, 700.0))
}

pub fn right_click(harness: &mut Harness<'_, App>, label: &str) {
    {
        let node = harness
            .get_all_by_label(label)
            .next()
            .unwrap_or_else(|| panic!("no row labelled {label:?}"));
        node.click_secondary();
    }
    harness.run();
}

pub fn click(harness: &mut Harness<'_, App>, label: &str) {
    {
        let node = harness
            .get_all_by_label(label)
            .next()
            .unwrap_or_else(|| panic!("no node labelled {label:?}"));
        node.click();
    }
    harness.run();
}

pub fn set_field(harness: &mut Harness<'_, App>, label: &str, value: &str) {
    {
        let node = harness.get_by_role_and_label(egui::Role::TextInput, label);
        node.set_text_value_accesskit(value);
    }
    harness.run();
}
