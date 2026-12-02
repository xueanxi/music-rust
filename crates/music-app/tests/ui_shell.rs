//! kittest coverage for the T07 shell (`docs/testing.md` §5).
//!
//! No window is opened: `egui_kittest` drives the pure `App::ui` headlessly and
//! hands the state back through `Harness::state()`. No GPU, no snapshots.

use egui::{Event, Modifiers, PointerButton};
use egui_kittest::{kittest::Queryable, Harness};
use music_app::ui::theme;
use music_app::{App, AppBackend, FakeBackend, SortDir, SortKey, UiState};
use music_core::{Command, PlaybackEvent, TrackId, ViewKind};

const ROW_CLEAR: &str = "晴天 - 周杰伦 - 4:29";
const ROW_MISSING: &str = "旧梦 - 未知艺术家 - 缺失，缺失";

fn harness_with(app: App, size: egui::Vec2) -> Harness<'static, App> {
    Harness::builder()
        .with_size(size)
        .with_context_setup(|ctx| {
            // Same mmapped system font as production; without it kittest
            // panics on the first Chinese glyph.
            theme::setup_fonts(ctx);
            theme::apply_style(ctx);
        })
        .build_ui_state(|ui, app: &mut App| app.ui(ui), app)
}

fn harness() -> Harness<'static, App> {
    harness_with(
        App::new(Box::new(FakeBackend::sample()), UiState::default()),
        egui::vec2(900.0, 600.0),
    )
}

fn click(harness: &Harness<'_, App>, label: &str) {
    if let Some(node) = harness.get_all_by_label(label).next() {
        node.click();
    } else {
        panic!("no accessible node labelled {label:?}");
    }
}

/// A real double-click is two press/release pairs inside one frame. Kittest's
/// `Node::click` runs one frame *per event*, which stretches two clicks to
/// 0.75 s and falls outside egui's 0.3 s double-click window, so the events are
/// injected together instead.
fn double_click(harness: &mut Harness<'_, App>, label: &str) {
    let Some(node) = harness.get_all_by_label(label).next() else {
        panic!("no accessible node labelled {label:?}");
    };
    let pos = node.rect().center();
    let button = |pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::default(),
    };
    harness.input_mut().events.extend([
        Event::PointerMoved(pos),
        button(true),
        button(false),
        button(true),
        button(false),
    ]);
    harness.step();
}

fn present(harness: &Harness<'_, App>, label: &str) -> bool {
    harness.query_all_by_label(label).next().is_some()
}

#[test]
fn thirteen_rows_render_with_chinese_text() {
    let mut harness = harness_with(
        App::new(Box::new(FakeBackend::sample()), UiState::default()),
        egui::vec2(900.0, 800.0),
    );
    harness.run();

    assert!(present(&harness, "13 首"), "track counter missing");
    assert!(
        present(&harness, "歌曲列表"),
        "list accessibility name missing"
    );
    assert!(
        present(&harness, "文件大小"),
        "file-size column header missing"
    );
    assert!(
        present(&harness, "4.0 MB"),
        "first row's file size is not rendered"
    );
    for (index, (title, artist, seconds)) in [
        ("晴天", "周杰伦", 269u64),
        ("夜空中最亮的星", "逃跑计划", 252),
        ("稻香", "周杰伦", 223),
        ("富士山下", "陈奕迅", 259),
        ("起风了", "买辣椒也用券", 311),
        ("演员", "薛之谦", 261),
        ("成都", "赵雷", 328),
        ("光年之外", "邓紫棋", 235),
        ("平凡之路", "朴树", 302),
        ("海阔天空", "Beyond", 325),
        ("红豆", "王菲", 276),
        ("岁月神偷", "金玟岐", 285),
    ]
    .iter()
    .enumerate()
    {
        let label = format!("{title} - {artist} - {}:{:02}", seconds / 60, seconds % 60);
        assert!(present(&harness, &label), "row {index} missing: {label}");
    }
    assert!(
        present(&harness, ROW_MISSING),
        "missing row is not rendered"
    );
}

#[test]
fn click_selects_exactly_one_row() {
    let mut harness = harness();
    harness.run();

    click(&harness, ROW_CLEAR);
    harness.run();

    let selected = harness
        .state()
        .state()
        .selected
        .clone()
        .expect("a row should be selected");
    assert_eq!(selected, TrackId(r"d:\music\01 晴天.mp3".to_owned()));
}

#[test]
fn double_click_emits_set_queue_then_play() {
    let mut harness = harness();
    harness.run();

    double_click(&mut harness, ROW_CLEAR);
    harness.run();

    let commands = harness.state_mut().take_commands();
    assert_eq!(
        commands.len(),
        2,
        "expected SetQueue then Play: {commands:?}"
    );
    match &commands[0] {
        Command::SetQueue { items, start } => {
            assert_eq!(items.len(), 13);
            assert_eq!(
                items[*start],
                TrackId(r"d:\music\01 晴天.mp3".to_owned()),
                "queue must start at the double-clicked row"
            );
        }
        other => panic!("first command must be SetQueue, got {other:?}"),
    }
    assert!(matches!(commands[1], Command::Play));
}

#[test]
fn enter_on_a_focused_row_starts_playback() {
    let mut harness = harness();
    harness.run();

    click(&harness, ROW_CLEAR);
    harness.run();
    harness.key_press(egui::Key::Enter);
    harness.run();

    let commands = harness.state_mut().take_commands();
    assert!(
        matches!(commands.first(), Some(Command::SetQueue { .. })),
        "Enter on the focused row must build the queue: {commands:?}"
    );
    assert!(matches!(commands.get(1), Some(Command::Play)));
}

#[test]
fn space_toggles_only_when_search_has_no_focus() {
    let mut harness = harness();
    harness.run();

    harness.key_press(egui::Key::Space);
    harness.run();
    assert_eq!(harness.state_mut().take_commands(), vec![Command::Toggle]);

    // Focus the search box; Space must become text input, not transport.
    click(&harness, "搜索");
    harness.run();
    assert!(harness.state().state().editing_search);

    harness.key_press(egui::Key::Space);
    harness.run();
    assert!(
        harness.state_mut().take_commands().is_empty(),
        "Space in the search box must not emit Toggle"
    );
}

#[test]
fn arrow_keys_drive_volume_and_tracks() {
    let mut harness = harness();
    harness.run();
    let _ = harness.state_mut().take_commands();

    harness.key_press(egui::Key::ArrowUp);
    harness.run();
    assert_eq!(
        harness.state_mut().take_commands(),
        vec![Command::SetVolume(75)],
        "↑ raises the 70 volume by 5"
    );

    harness.key_press(egui::Key::ArrowDown);
    harness.run();
    assert_eq!(
        harness.state_mut().take_commands(),
        vec![Command::SetVolume(65)],
        "↓ lowers the 70 volume by 5"
    );

    harness.key_press(egui::Key::ArrowRight);
    harness.run();
    assert_eq!(harness.state_mut().take_commands(), vec![Command::Next]);

    harness.key_press(egui::Key::ArrowLeft);
    harness.run();
    assert_eq!(harness.state_mut().take_commands(), vec![Command::Prev]);
}

#[test]
fn arrow_volume_wins_over_the_focused_row() {
    let mut harness = harness();
    harness.run();

    click(&harness, ROW_CLEAR);
    harness.run();
    let selected = harness
        .state()
        .state()
        .selected
        .clone()
        .expect("a row should be selected");
    let _ = harness.state_mut().take_commands();

    // ui.md §5 gives ↑/↓ to the volume even while the list has focus; the old
    // row navigation must not move the selection at the same time.
    harness.key_press(egui::Key::ArrowDown);
    harness.run();
    assert_eq!(
        harness.state_mut().take_commands(),
        vec![Command::SetVolume(65)]
    );
    assert_eq!(
        harness.state().state().selected.as_ref(),
        Some(&selected),
        "↓ must not move the selected row"
    );
}

#[test]
fn arrows_do_not_steal_keys_from_the_search_box() {
    let mut harness = harness();
    harness.run();

    click(&harness, "搜索");
    harness.run();
    assert!(harness.state().state().editing_search);
    let _ = harness.state_mut().take_commands();

    for key in [
        egui::Key::ArrowUp,
        egui::Key::ArrowDown,
        egui::Key::ArrowLeft,
        egui::Key::ArrowRight,
    ] {
        harness.key_press(key);
        harness.run();
    }
    assert!(
        harness.state_mut().take_commands().is_empty(),
        "arrow keys in the search box must stay text editing"
    );
}

#[test]
fn arrow_volume_fires_once_on_a_focused_slider() {
    let mut harness = harness();
    harness.run();

    // Focusing the slider makes egui itself handle arrow keys; the global
    // shortcut consumes the press first, so the volume moves exactly one step.
    harness
        .get_all_by_label("音量")
        .next()
        .expect("volume slider")
        .focus();
    harness.run();
    let _ = harness.state_mut().take_commands();

    harness.key_press(egui::Key::ArrowUp);
    harness.run();
    assert_eq!(
        harness.state_mut().take_commands(),
        vec![Command::SetVolume(75)],
        "the focused slider must not add its own step"
    );
}

#[test]
fn repeat_and_shuffle_buttons_emit_their_commands() {
    let mut harness = harness();
    harness.run();

    // ui.md §6 names these controls by state, so the accessible label doubles
    // as the query handle: a missing label means the icon stopped reflecting
    // the player.
    click(&harness, "循环：关");
    harness.run();
    assert_eq!(
        harness.state_mut().take_commands(),
        vec![Command::SetRepeat(music_core::RepeatMode::All)],
        "the repeat button must cycle off → all"
    );

    click(&harness, "随机：关");
    harness.run();
    assert_eq!(
        harness.state_mut().take_commands(),
        vec![Command::SetShuffle(true)],
        "the shuffle button must toggle shuffle on"
    );
}

#[test]
fn sidebar_switches_views_and_clears_search() {
    let mut harness = harness();
    harness.run();

    click(&harness, "收藏");
    harness.run();
    assert_eq!(harness.state().state().view, ViewKind::Favorites);
    assert!(
        present(&harness, "还没有收藏。点行首的 ♡ 收藏当前歌曲。"),
        "favourites empty state must follow ui.md §4"
    );

    click(&harness, "播放队列");
    harness.run();
    assert_eq!(harness.state().state().view, ViewKind::Queue);
    assert_eq!(harness.state().state().search, "");
}

#[test]
fn folder_popover_opens_with_paths_and_actions() {
    let mut harness = harness();
    harness.run();

    click(&harness, "文件夹列表");
    harness.run();

    assert!(harness.state().state().folders_open);
    assert!(present(&harness, "已添加的文件夹"));
    assert!(present(&harness, "移除文件夹 D:\\Music"));
    assert!(present(&harness, "全部重扫"));
    assert!(present(&harness, "清理失效项"));
}

#[test]
fn remove_folder_dialog_opens_and_cancels() {
    let mut harness = harness();
    harness.run();

    click(&harness, "文件夹列表");
    harness.run();
    click(&harness, "移除文件夹 D:\\Music");
    harness.run();

    match &harness.state().state().dialog {
        Some(music_app::ui::dialogs::Dialog::RemoveFolder { path, count, .. }) => {
            assert_eq!(path, "D:\\Music");
            assert_eq!(*count, 13);
        }
        other => panic!("expected remove-folder dialog, got {other:?}"),
    }

    click(&harness, "取消");
    harness.run();
    assert!(harness.state().state().dialog.is_none());
    assert!(harness.state_mut().take_commands().is_empty());
}

#[test]
fn clean_missing_dialog_opens_and_cancels() {
    let mut harness = harness();
    harness.run();

    click(&harness, "文件夹列表");
    harness.run();
    click(&harness, "清理失效项");
    harness.run();

    match &harness.state().state().dialog {
        Some(music_app::ui::dialogs::Dialog::CleanMissing { count }) => assert_eq!(*count, 1),
        other => panic!("expected clean-missing dialog, got {other:?}"),
    }

    click(&harness, "取消");
    harness.run();
    assert!(harness.state().state().dialog.is_none());
    assert!(harness.state_mut().take_commands().is_empty());
}

#[test]
fn missing_row_is_visible_but_not_playable() {
    // The missing row sorts last, so give the table room for all 13 rows.
    let mut harness = harness_with(
        App::new(Box::new(FakeBackend::sample()), UiState::default()),
        egui::vec2(900.0, 800.0),
    );
    harness.run();

    assert!(
        present(&harness, ROW_MISSING),
        "missing row must stay visible"
    );
    assert!(present(&harness, "缺失"));

    double_click(&mut harness, ROW_MISSING);
    harness.run();
    // The toast panel is laid out before the click is handled, so it shows on
    // the next frame.
    harness.run();

    assert!(
        harness.state_mut().take_commands().is_empty(),
        "a missing row must not become the queue"
    );
    assert!(
        present(&harness, "该文件已缺失：13 旧梦.mp3"),
        "missing-row status message must follow ui.md §7"
    );
}

#[test]
fn sort_header_click_flips_sort_key_and_direction() {
    let mut harness = harness();
    harness.run();
    assert_eq!(harness.state().state().sort_key.as_str(), "title");

    click(&harness, "艺术家");
    harness.run();
    assert_eq!(harness.state().state().sort_key.as_str(), "artist");
    assert_eq!(harness.state().state().sort_dir.as_str(), "asc");

    click(&harness, "艺术家 ▲");
    harness.run();
    assert_eq!(harness.state().state().sort_key.as_str(), "artist");
    assert_eq!(harness.state().state().sort_dir.as_str(), "desc");

    click(&harness, "文件大小");
    harness.run();
    assert_eq!(harness.state().state().sort_key.as_str(), "size");
    assert_eq!(harness.state().state().sort_dir.as_str(), "asc");

    click(&harness, "文件大小 ▲");
    harness.run();
    assert_eq!(harness.state().state().sort_key.as_str(), "size");
    assert_eq!(harness.state().state().sort_dir.as_str(), "desc");
}

#[test]
fn first_frame_does_not_nudge_the_volume_slider() {
    // egui writes a slider's value back from the thumb's pixel position; with a
    // 96 px track that rounds 70 up to 72 and reports `changed()` on frame one.
    let mut harness = harness();
    harness.run();
    let commands = harness.state_mut().take_commands();
    assert!(
        !commands
            .iter()
            .any(|command| matches!(command, Command::SetVolume(_))),
        "no volume command without user input, got {commands:?}"
    );
}

fn pointer_button(pos: egui::Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::default(),
    }
}

#[test]
fn dragging_the_volume_slider_emits_the_new_value() {
    let mut harness = harness();
    harness.run();
    let _ = harness.state_mut().take_commands();

    let rect = harness
        .get_all_by_label("音量")
        .next()
        .expect("volume slider")
        .rect();
    let start = rect.center();
    let end = egui::pos2(rect.right() - 2.0, rect.center().y);
    harness
        .input_mut()
        .events
        .extend([Event::PointerMoved(start), pointer_button(start, true)]);
    harness.step();
    harness
        .input_mut()
        .events
        .extend([Event::PointerMoved(end), pointer_button(end, true)]);
    harness.step();
    harness.input_mut().events.push(pointer_button(end, false));
    harness.step();

    let volumes: Vec<u8> = harness
        .state_mut()
        .take_commands()
        .into_iter()
        .filter_map(|command| match command {
            Command::SetVolume(volume) => Some(volume),
            _ => None,
        })
        .collect();
    assert!(
        volumes.iter().any(|volume| *volume > 80),
        "dragging right should raise the volume, got {volumes:?}"
    );
}

#[test]
fn locate_button_switches_to_the_queue_and_scrolls_to_the_current_track() {
    let mut harness = harness_with(
        App::new(
            Box::new(FakeBackend::with_unique_queue(100, 47)),
            UiState::default(),
        ),
        egui::vec2(900.0, 600.0),
    );
    harness.run();
    assert!(
        !present(&harness, "曲目047 - 测试 - 3:00"),
        "row 47 is below the virtualized viewport before locating"
    );

    let slider = harness
        .get_all_by_label("音量")
        .next()
        .expect("volume slider")
        .rect();
    let locate = harness
        .get_all_by_label("定位当前歌曲")
        .next()
        .expect("locate button")
        .rect();
    assert!(
        locate.left() >= slider.right() - 1.0,
        "locate must sit right of the volume slider: {slider:?} vs {locate:?}"
    );

    click(&harness, "定位当前歌曲");
    harness.run();
    harness.run();

    assert_eq!(harness.state().state().view, ViewKind::Queue);
    assert!(
        present(&harness, "曲目047 - 测试 - 3:00"),
        "the current queue row must be scrolled into view"
    );
    let current = harness
        .state()
        .backend()
        .queue()
        .current_id()
        .cloned()
        .expect("current track");
    assert_eq!(
        harness.state().state().selected.as_ref(),
        Some(&current),
        "the revealed row must be the one that is playing"
    );
}

#[test]
fn locate_without_a_current_track_keeps_the_view_and_toasts() {
    let mut harness = harness_with(
        App::new(Box::new(FakeBackend::empty()), UiState::default()),
        egui::vec2(900.0, 600.0),
    );
    harness.run();

    click(&harness, "定位当前歌曲");
    harness.run();
    harness.run();

    assert_eq!(harness.state().state().view, ViewKind::All);
    assert!(present(&harness, "当前没有正在播放的歌曲"));
}

#[test]
fn locate_to_a_track_that_left_the_library_starts_the_queue_from_the_top() {
    // Removing a folder (or cleaning missing entries) drops tracks from the
    // library but not from the player queue, so the queue view no longer has a
    // row for the track that is still playing.
    let mut backend = FakeBackend::with_unique_queue(100, 47);
    let id = backend
        .queue()
        .current_id()
        .cloned()
        .expect("a current track");
    backend.library_mut().remove_track(&id);

    let mut harness = harness_with(
        App::new(Box::new(backend), UiState::default()),
        egui::vec2(900.0, 600.0),
    );
    harness.run();

    click(&harness, "定位当前歌曲");
    harness.run();
    harness.run();

    assert_eq!(harness.state().state().view, ViewKind::Queue);
    assert!(
        harness.state().state().selected.is_none(),
        "a track with no row must not leave a phantom highlight"
    );
    assert!(
        present(&harness, "曲目000 - 测试 - 3:00"),
        "the queue must start from the top instead of an inherited offset"
    );
}

/// A backend that has just switched to `current`, as the playback thread
/// reports it through `TrackChanged`.
fn backend_after_track_change(count: usize, current: usize) -> FakeBackend {
    let mut backend = FakeBackend::with_unique_queue(count, current);
    let id = backend
        .queue()
        .current_id()
        .cloned()
        .expect("a current track");
    backend.push_event(PlaybackEvent::TrackChanged { id, index: current });
    backend
}

#[test]
fn track_change_scrolls_and_highlights_the_current_row() {
    let size = egui::vec2(900.0, 600.0);
    let queue_state = || UiState {
        view: ViewKind::Queue,
        ..UiState::default()
    };

    // Control: without a track change row 47 stays below the viewport.
    let mut control = harness_with(
        App::new(
            Box::new(FakeBackend::with_unique_queue(100, 47)),
            queue_state(),
        ),
        size,
    );
    control.run();
    assert!(
        !present(&control, "曲目047 - 测试 - 3:00"),
        "row 47 must start outside the virtualized viewport"
    );

    let backend = backend_after_track_change(100, 47);
    let current = backend
        .queue()
        .current_id()
        .cloned()
        .expect("a current track");
    let mut harness = harness_with(App::new(Box::new(backend), queue_state()), size);
    harness.run();
    harness.run();

    assert!(
        present(&harness, "曲目047 - 测试 - 3:00"),
        "the playing row must be scrolled into view"
    );
    assert_eq!(
        harness.state().state().selected.as_ref(),
        Some(&current),
        "the playing row must be highlighted like the locate target"
    );
    assert_eq!(
        harness.state().state().view,
        ViewKind::Queue,
        "following the current track must not switch the view"
    );
}

#[test]
fn track_change_follows_in_the_all_songs_view() {
    let mut harness = harness_with(
        App::new(
            Box::new(backend_after_track_change(100, 47)),
            UiState::default(),
        ),
        egui::vec2(900.0, 600.0),
    );
    harness.run();
    harness.run();

    assert_eq!(harness.state().state().view, ViewKind::All);
    assert!(present(&harness, "曲目047 - 测试 - 3:00"));
}

#[test]
fn track_change_keeps_the_view_search_and_selection() {
    let backend = backend_after_track_change(100, 47);
    let selected = backend
        .library()
        .tracks
        .keys()
        .next()
        .cloned()
        .expect("a track to select");
    let mut harness = harness_with(
        App::new(
            Box::new(backend),
            UiState {
                view: ViewKind::Queue,
                search: "曲目000".to_owned(),
                search_applied: "曲目000".to_owned(),
                selected: Some(selected.clone()),
                ..UiState::default()
            },
        ),
        egui::vec2(900.0, 600.0),
    );
    harness.run();
    harness.run();

    let state = harness.state().state();
    assert_eq!(state.view, ViewKind::Queue);
    assert_eq!(state.search, "曲目000");
    assert_eq!(state.search_applied, "曲目000");
    assert_eq!(state.selected.as_ref(), Some(&selected));
    assert!(
        !present(&harness, "曲目047 - 测试 - 3:00"),
        "the search filter still hides the current row"
    );
    assert!(
        state.toast.is_none(),
        "following the current track must be silent"
    );
}

#[test]
fn trash_button_asks_before_deleting() {
    let mut harness = harness();
    harness.run();

    click(&harness, "删除 晴天");
    harness.run();
    match &harness.state().state().dialog {
        Some(music_app::ui::dialogs::Dialog::DeleteTrack { title, .. }) => {
            assert_eq!(title, "晴天");
        }
        other => panic!("expected delete-track dialog, got {other:?}"),
    }
    assert!(
        harness.state_mut().take_commands().is_empty(),
        "opening the dialog must not delete anything"
    );

    click(&harness, "取消");
    harness.run();
    assert!(harness.state().state().dialog.is_none());

    click(&harness, "删除 晴天");
    harness.run();
    click(&harness, "删除");
    harness.run();
    let commands = harness.state_mut().take_commands();
    assert!(
        matches!(commands.as_slice(), [Command::DeleteTrack { .. }]),
        "confirming must emit exactly one DeleteTrack, got {commands:?}"
    );
}

#[test]
fn trash_button_is_present_in_all_three_views() {
    let mut harness = harness_with(
        App::new(
            Box::new(FakeBackend::sample().with_favorite("晴天")),
            UiState::default(),
        ),
        egui::vec2(900.0, 600.0),
    );
    harness.run();
    assert!(present(&harness, "删除 晴天"), "all-songs view");

    click(&harness, "收藏");
    harness.run();
    assert_eq!(harness.state().state().view, ViewKind::Favorites);
    assert!(present(&harness, "删除 晴天"), "favorites view");

    click(&harness, "播放队列");
    harness.run();
    assert_eq!(harness.state().state().view, ViewKind::Queue);
    assert!(present(&harness, "删除 晴天"), "queue view");
}

// ---------------------------------------------------------------------------
// T15 — 最近播放 (P22)
// ---------------------------------------------------------------------------

fn track_label(title: &str, artist: &str, duration: &str) -> String {
    format!("{title} - {artist} - {duration}")
}

fn history_state() -> UiState {
    UiState {
        view: ViewKind::History,
        ..UiState::default()
    }
}

#[test]
fn sidebar_puts_history_between_favorites_and_the_queue() {
    let mut harness = harness();
    harness.run();

    let top = |harness: &Harness<'_, App>, label: &str| {
        harness
            .get_all_by_label(label)
            .map(|node| node.rect().top())
            .fold(f32::INFINITY, f32::min)
    };
    let all = top(&harness, "全部歌曲");
    let favorites = top(&harness, "收藏");
    let history = top(&harness, "最近播放");
    let queue = top(&harness, "播放队列");
    assert!(
        all < favorites && favorites < history && history < queue,
        "sidebar order must be all < favorites < history < queue, got {all}/{favorites}/{history}/{queue}"
    );
}

#[test]
fn history_view_lists_the_most_recently_played_first() {
    let backend = FakeBackend::sample().with_history(vec![
        TrackId(r"d:\music\03 稻香.mp3".to_owned()),
        TrackId(r"d:\music\01 晴天.mp3".to_owned()),
    ]);
    let mut harness = harness_with(
        App::new(Box::new(backend), history_state()),
        egui::vec2(900.0, 600.0),
    );
    harness.run();

    assert!(present(&harness, "2 首"), "history row count missing");
    let row_top = |harness: &Harness<'_, App>, label: &str| {
        harness
            .get_all_by_label(label)
            .next()
            .unwrap_or_else(|| panic!("no row labelled {label}"))
            .rect()
            .top()
    };
    let newest = row_top(&harness, &track_label("稻香", "周杰伦", "3:43"));
    let older = row_top(&harness, &track_label("晴天", "周杰伦", "4:29"));
    assert!(
        newest < older,
        "the most recent track must be the first row"
    );
}

#[test]
fn history_header_does_not_offer_sorting() {
    let backend = FakeBackend::sample().with_history(vec![
        TrackId(r"d:\music\03 稻香.mp3".to_owned()),
        TrackId(r"d:\music\01 晴天.mp3".to_owned()),
    ]);
    let mut harness = harness_with(
        App::new(
            Box::new(backend),
            UiState {
                sort_key: SortKey::Artist,
                sort_dir: SortDir::Desc,
                ..history_state()
            },
        ),
        egui::vec2(900.0, 600.0),
    );
    harness.run();

    assert!(
        !present(&harness, "标题 ▲") && !present(&harness, "标题 ▼"),
        "a fixed-order view must not paint a sort arrow"
    );
    // A plain header is not a click target: clicking it keeps the saved sort.
    if let Some(node) = harness.get_all_by_label("标题").next() {
        node.click();
    }
    harness.run();
    assert_eq!(harness.state().state().sort_key, SortKey::Artist);
    assert_eq!(harness.state().state().sort_dir, SortDir::Desc);
}

#[test]
fn double_click_in_history_queues_the_view_from_that_row() {
    let ids = vec![
        TrackId(r"d:\music\03 稻香.mp3".to_owned()),
        TrackId(r"d:\music\01 晴天.mp3".to_owned()),
        TrackId(r"d:\music\02 夜空中最亮的星.mp3".to_owned()),
    ];
    let backend = FakeBackend::sample().with_history(ids.clone());
    let mut harness = harness_with(
        App::new(Box::new(backend), history_state()),
        egui::vec2(900.0, 600.0),
    );
    harness.run();

    double_click(&mut harness, &track_label("晴天", "周杰伦", "4:29"));
    harness.run();

    let commands = harness.state_mut().take_commands();
    match commands.first() {
        Some(Command::SetQueue { items, start }) => {
            assert_eq!(items, &ids, "history order must become the queue order");
            assert_eq!(*start, 1, "playback must start at the double-clicked row");
        }
        other => panic!("expected SetQueue first, got {other:?}: {commands:?}"),
    }
    assert!(matches!(commands.get(1), Some(Command::Play)));
}
