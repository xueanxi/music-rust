//! kittest coverage for the right-click tag editor (`docs/ui.md` §4.2).

use egui_kittest::{kittest::Queryable, Harness};
use music_app::ui::theme;
use music_app::{App, FakeBackend, UiState};
use music_core::{Command, TrackId};

const ROW_CLEAR: &str = "晴天 - 周杰伦 - 4:29";
const ROW_MISSING: &str = "旧梦 - 未知艺术家 - 缺失，缺失";
const CLEAR_ID: &str = r"d:\music\01 晴天.mp3";

fn harness_with(size: egui::Vec2) -> Harness<'static, App> {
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

fn harness() -> Harness<'static, App> {
    harness_with(egui::vec2(900.0, 700.0))
}

fn right_click(harness: &mut Harness<'_, App>, label: &str) {
    {
        let node = harness
            .get_all_by_label(label)
            .next()
            .unwrap_or_else(|| panic!("no row labelled {label:?}"));
        node.click_secondary();
    }
    harness.run();
}

fn click(harness: &mut Harness<'_, App>, label: &str) {
    {
        let node = harness
            .get_all_by_label(label)
            .next()
            .unwrap_or_else(|| panic!("no node labelled {label:?}"));
        node.click();
    }
    harness.run();
}

fn set_field(harness: &mut Harness<'_, App>, label: &str, value: &str) {
    {
        let node = harness.get_by_role_and_label(egui::Role::TextInput, label);
        node.set_text_value_accesskit(value);
    }
    harness.run();
}

fn open_editor(harness: &mut Harness<'_, App>) {
    right_click(harness, ROW_CLEAR);
    assert!(
        harness.state().state().editor.is_some(),
        "right-click must open the editor"
    );
}

#[test]
fn right_click_opens_a_prefilled_editor_and_selects_the_row() {
    let mut harness = harness();
    harness.run();
    open_editor(&mut harness);

    let state = harness.state().state();
    let edit = state.editor.as_ref().expect("editor state");
    assert_eq!(edit.id, TrackId(CLEAR_ID.to_owned()));
    assert_eq!(edit.file_name, "01 晴天.mp3");
    assert_eq!(edit.title, "晴天");
    assert_eq!(edit.artist, "周杰伦");
    assert_eq!(state.selected.as_ref(), Some(&edit.id));
    assert!(harness.query_by_label("编辑歌曲信息").is_some());
    assert!(harness.query_by_label("保存").is_some());
    assert!(harness.query_by_label("放弃").is_some());

    let title = harness.get_by_role_and_label(egui::Role::TextInput, "标题");
    assert_eq!(title.value().as_deref(), Some("晴天"));
    let artist = harness.get_by_role_and_label(egui::Role::TextInput, "艺术家");
    assert_eq!(artist.value().as_deref(), Some("周杰伦"));
}

#[test]
fn discard_closes_the_editor_without_a_command() {
    let mut harness = harness();
    harness.run();
    open_editor(&mut harness);

    click(&mut harness, "放弃");

    assert!(harness.state().state().editor.is_none());
    assert!(
        harness.state_mut().take_commands().is_empty(),
        "discard must not touch the file"
    );
}

#[test]
fn escape_discards_the_editor() {
    let mut harness = harness();
    harness.run();
    open_editor(&mut harness);

    harness.key_press(egui::Key::Escape);
    harness.run();

    assert!(harness.state().state().editor.is_none());
    assert!(harness.state_mut().take_commands().is_empty());
}

#[test]
fn save_emits_one_command_with_trimmed_values() {
    let mut harness = harness();
    harness.run();
    open_editor(&mut harness);

    set_field(&mut harness, "标题", "  新标题  ");
    set_field(&mut harness, "艺术家", "  新艺术家  ");
    click(&mut harness, "保存");

    assert!(harness.state().state().editor.is_none());
    let commands = harness.state_mut().take_commands();
    assert_eq!(
        commands,
        vec![Command::UpdateTrackTags {
            id: TrackId(CLEAR_ID.to_owned()),
            title: "新标题".to_owned(),
            artist: "新艺术家".to_owned(),
        }]
    );
}

#[test]
fn enter_saves_the_editor() {
    let mut harness = harness();
    harness.run();
    open_editor(&mut harness);

    set_field(&mut harness, "标题", "回车标题");
    harness.key_press(egui::Key::Enter);
    harness.run();

    assert!(harness.state().state().editor.is_none());
    assert_eq!(
        harness.state_mut().take_commands(),
        vec![Command::UpdateTrackTags {
            id: TrackId(CLEAR_ID.to_owned()),
            title: "回车标题".to_owned(),
            artist: "周杰伦".to_owned(),
        }]
    );
}

#[test]
fn empty_artist_is_allowed_and_sent_as_an_empty_string() {
    let mut harness = harness();
    harness.run();
    open_editor(&mut harness);

    set_field(&mut harness, "艺术家", "   ");
    click(&mut harness, "保存");

    let commands = harness.state_mut().take_commands();
    assert_eq!(
        commands,
        vec![Command::UpdateTrackTags {
            id: TrackId(CLEAR_ID.to_owned()),
            title: "晴天".to_owned(),
            artist: String::new(),
        }]
    );
}

#[test]
fn empty_title_keeps_the_editor_open_and_shows_an_error() {
    let mut harness = harness();
    harness.run();
    open_editor(&mut harness);

    set_field(&mut harness, "标题", "   ");
    click(&mut harness, "保存");

    let state = harness.state().state();
    let edit = state.editor.as_ref().expect("editor must stay open");
    assert!(edit.error);
    assert!(harness.query_by_label("标题不能为空").is_some());
    assert!(
        harness.state_mut().take_commands().is_empty(),
        "an invalid title must not reach the file"
    );
}

#[test]
fn right_click_on_a_missing_row_only_toasts() {
    let mut harness = harness_with(egui::vec2(900.0, 800.0));
    harness.run();

    right_click(&mut harness, ROW_MISSING);

    assert!(harness.state().state().editor.is_none());
    assert!(harness.state_mut().take_commands().is_empty());
    // The toast panel is laid out before the click is handled.
    harness.run();
    assert!(
        harness
            .query_by_label("该文件已缺失：13 旧梦.mp3")
            .is_some(),
        "the missing-file toast should be visible"
    );
}
