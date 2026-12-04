//! kittest coverage for the right-click "定位音乐文件" action.

use egui_kittest::kittest::Queryable;
use music_app::UiRequest;
use music_core::TrackId;

mod test_support;
use test_support::{click, harness, harness_with, right_click};

const ROW_CLEAR: &str = "晴天 - 周杰伦 - 4:29";
const ROW_MISSING: &str = "旧梦 - 未知艺术家 - 缺失，缺失";
const CLEAR_ID: &str = r"d:\music\01 晴天.mp3";

#[test]
fn right_click_offers_locate_next_to_the_existing_actions() {
    let mut harness = harness();
    harness.run();

    right_click(&mut harness, ROW_CLEAR);

    assert!(harness.query_by_label("改名").is_some());
    assert!(harness.query_by_label("识别歌曲").is_some());
    assert!(harness.query_by_label("定位音乐文件").is_some());
}

#[test]
fn locate_queues_one_reveal_request_for_the_real_path() {
    let mut harness = harness();
    harness.run();

    right_click(&mut harness, ROW_CLEAR);
    click(&mut harness, "定位音乐文件");

    let state = harness.state().state();
    assert_eq!(state.selected.as_ref(), Some(&TrackId(CLEAR_ID.to_owned())));
    assert_eq!(
        harness.state_mut().take_requests(),
        vec![UiRequest::RevealTrack {
            path: r"D:\Music\01 晴天.mp3".to_owned(),
        }]
    );
    assert!(harness.state_mut().take_commands().is_empty());
}

#[test]
fn missing_track_locate_only_toasts() {
    let mut harness = harness_with(egui::vec2(900.0, 800.0));
    harness.run();

    right_click(&mut harness, ROW_MISSING);
    click(&mut harness, "定位音乐文件");

    assert!(harness.state_mut().take_requests().is_empty());
    harness.run();
    assert!(harness
        .query_by_label("该文件已缺失：13 旧梦.mp3")
        .is_some());
}

#[test]
fn a_failed_reveal_surfaces_a_toast() {
    let mut harness = harness();
    harness.run();

    harness
        .state_mut()
        .reveal_failed(r"D:\Music\01 晴天.mp3", 2.0);
    harness.run();

    assert!(harness
        .query_by_label("无法打开文件夹：01 晴天.mp3")
        .is_some());
}
