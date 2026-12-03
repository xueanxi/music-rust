//! kittest coverage for the right-click song-identification action.

use egui_kittest::{kittest::Queryable, Harness};
use music_app::{App, UiRequest};
use music_core::{Command, TrackId};

mod test_support;
use test_support::{click, harness, harness_with, right_click};

const ROW_CLEAR: &str = "晴天 - 周杰伦 - 4:29";
const ROW_MISSING: &str = "旧梦 - 未知艺术家 - 缺失，缺失";
const CLEAR_ID: &str = r"d:\music\01 晴天.mp3";

fn start_identification(harness: &mut Harness<'_, App>) {
    right_click(harness, ROW_CLEAR);
    click(harness, "识别歌曲");
}

#[test]
fn right_click_shows_both_choices_without_opening_the_editor() {
    let mut harness = harness();
    harness.run();

    right_click(&mut harness, ROW_CLEAR);

    assert!(harness.query_by_label("改名").is_some());
    assert!(harness.query_by_label("识别歌曲").is_some());
    assert!(harness.state().state().editor.is_none());
    assert!(harness.state().state().identifying.is_none());
}

#[test]
fn identify_queues_upload_request_and_marks_the_track_busy() {
    let mut harness = harness();
    harness.run();

    start_identification(&mut harness);

    let state = harness.state().state();
    assert_eq!(state.selected.as_ref(), Some(&TrackId(CLEAR_ID.to_owned())));
    assert_eq!(
        state.identifying.as_ref(),
        Some(&TrackId(CLEAR_ID.to_owned()))
    );
    assert!(state.editor.is_none());
    assert_eq!(
        harness.state_mut().take_requests(),
        vec![UiRequest::IdentifySong {
            id: TrackId(CLEAR_ID.to_owned()),
            path: r"D:\Music\01 晴天.mp3".to_owned(),
        }]
    );
    assert!(harness.state_mut().take_commands().is_empty());
}

#[test]
fn successful_identification_becomes_one_tag_update() {
    let mut harness = harness();
    harness.run();
    start_identification(&mut harness);

    harness.state_mut().finish_identification(
        TrackId(CLEAR_ID.to_owned()),
        Ok(("新歌名".to_owned(), "新艺术家".to_owned())),
        2.0,
    );

    assert_eq!(
        harness.state_mut().take_commands(),
        vec![Command::UpdateTrackTags {
            id: TrackId(CLEAR_ID.to_owned()),
            title: "新歌名".to_owned(),
            artist: "新艺术家".to_owned(),
        }]
    );
    assert!(harness.state().state().identifying.is_none());
}

#[test]
fn failed_identification_clears_busy_state_and_toasts() {
    let mut harness = harness();
    harness.run();
    start_identification(&mut harness);

    harness.state_mut().finish_identification(
        TrackId(CLEAR_ID.to_owned()),
        Err("没有识别出匹配歌曲".to_owned()),
        2.0,
    );
    harness.run();

    assert!(harness.state_mut().take_commands().is_empty());
    assert!(harness.state().state().identifying.is_none());
    assert!(harness
        .query_by_label("识别失败：没有识别出匹配歌曲")
        .is_some());
}

#[test]
fn missing_track_identification_only_toasts() {
    let mut harness = harness_with(egui::vec2(900.0, 800.0));
    harness.run();

    right_click(&mut harness, ROW_MISSING);
    click(&mut harness, "识别歌曲");

    assert!(harness.state().state().identifying.is_none());
    assert!(harness.state_mut().take_requests().is_empty());
    harness.run();
    assert!(harness
        .query_by_label("该文件已缺失：13 旧梦.mp3")
        .is_some());
}

#[test]
fn a_second_identification_is_rejected_while_one_is_running() {
    let mut harness = harness();
    harness.run();
    start_identification(&mut harness);
    let _ = harness.state_mut().take_requests();

    start_identification(&mut harness);

    assert!(harness.state_mut().take_requests().is_empty());
    harness.run();
    assert!(harness.query_by_label("已有歌曲正在识别，请稍候").is_some());
}
