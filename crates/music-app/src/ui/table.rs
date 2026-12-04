//! Virtualized song table (`docs/ui.md` §1, §4, §5, §6).
//!
//! `egui_extras::TableBuilder` is virtualized at 0.37 (`body.rows` only lays
//! out the visible window), so no `ScrollArea::show_rows` fallback is needed.
//!
//! One trap from `research/egui.md` §4: `TableRow::response()` is only the
//! union of the cells' responses, so the cells themselves must sense clicks
//! (`TableBuilder::sense`) or the whole row can never be clicked.

use egui::{
    vec2, Align, Color32, Key, Label, Layout, Painter, Pos2, Response, RichText, Sense, Shape,
    Stroke, Ui, WidgetInfo,
};
use egui_extras::{Column, TableBuilder};
use music_core::TrackId;

use super::theme;
use crate::app::{SortDir, SortKey};

pub struct Row<'a> {
    pub id: &'a TrackId,
    /// Raw path; only used to derive the file name in status messages.
    pub path: &'a str,
    pub title: &'a str,
    /// Raw artist; the empty string renders as 「未知艺术家」.
    pub artist: &'a str,
    pub duration_ms: Option<u64>,
    /// File size in bytes; `None` renders `--`.
    pub size_bytes: Option<u64>,
    pub missing: bool,
    pub failed: bool,
    pub favorite: bool,
}

impl Row<'_> {
    pub fn artist_text(&self) -> &str {
        if self.artist.is_empty() {
            "未知艺术家"
        } else {
            self.artist
        }
    }

    pub fn duration_text(&self) -> String {
        if self.missing {
            "缺失".to_owned()
        } else if self.failed {
            "--:--".to_owned()
        } else {
            self.duration_ms
                .map(format_duration)
                .unwrap_or_else(|| "--:--".to_owned())
        }
    }

    /// A missing file has no size; a row whose tag failed still does.
    pub fn size_text(&self) -> String {
        if self.missing {
            "缺失".to_owned()
        } else {
            self.size_bytes
                .map(format_size)
                .unwrap_or_else(|| "--".to_owned())
        }
    }

    /// Accessible row name (`docs/ui.md` §6).
    pub fn label(&self) -> String {
        let base = format!(
            "{} - {} - {}",
            self.title,
            self.artist_text(),
            self.duration_text()
        );
        if self.missing {
            format!("{base}，缺失")
        } else if self.failed {
            format!("{base}，无法播放")
        } else {
            base
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TableAction {
    Select(usize),
    Activate(usize),
    ToggleFavorite(usize),
    Delete(usize),
    /// Right-click: open the title/artist editor for this row.
    Edit(usize),
    /// Identify the row's audio and replace its title/artist tags.
    Identify(usize),
    /// Right-click: open the file's folder and select the file in Explorer.
    Reveal(usize),
}

#[derive(Default)]
pub struct TableOutput {
    pub action: Option<TableAction>,
    pub sort: Option<SortKey>,
    pub add_folder: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Empty {
    All,
    Favorites,
    History,
    Queue,
    Search,
}

impl Empty {
    fn text(self) -> &'static str {
        match self {
            Self::All => "还没有歌曲",
            Self::Favorites => "还没有收藏。点行首的 ♡ 收藏当前歌曲。",
            Self::History => "还没有播放记录。双击任意歌曲开始播放。",
            Self::Queue => "队列是空的。双击任意歌曲开始播放。",
            Self::Search => "没有匹配的歌曲",
        }
    }
}

/// Fixed column widths. The compact set keeps the 720-point minimum window
/// from clipping the duration and trash columns after the size column was
/// added; the artist column gives up the space first.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Widths {
    artist: f32,
    size: f32,
    title_min: f32,
}

impl Widths {
    fn for_available(available: f32) -> Self {
        if available < 640.0 {
            Self {
                artist: 130.0,
                size: 72.0,
                title_min: 140.0,
            }
        } else {
            Self {
                artist: 200.0,
                size: 76.0,
                title_min: 200.0,
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn show(
    ui: &mut Ui,
    rows: &[Row<'_>],
    selected: Option<&TrackId>,
    sort: SortKey,
    dir: SortDir,
    sortable: bool,
    empty: Empty,
    scroll_to: Option<usize>,
) -> TableOutput {
    let mut output = TableOutput::default();
    if rows.is_empty() {
        empty_state(ui, empty, &mut output);
        return output;
    }

    let widths = Widths::for_available(ui.available_width());

    // Exact 40-point pitch: `rows()` adds `item_spacing.y` itself.
    ui.spacing_mut().item_spacing.y = 0.0;

    let mut action = None;
    let mut focused_row = None;
    let mut sort_clicked = None;

    let mut table = TableBuilder::new(ui)
        .id_salt("song-table")
        .striped(false)
        .resizable(false)
        .sense(Sense::click())
        .cell_layout(Layout::left_to_right(Align::Center))
        .column(Column::exact(28.0))
        .column(Column::exact(40.0))
        .column(Column::remainder().at_least(widths.title_min).clip(true))
        .column(Column::exact(widths.artist).clip(true))
        .column(Column::exact(widths.size))
        .column(Column::exact(64.0))
        .column(Column::exact(32.0));
    if let Some(row) = scroll_to {
        table = table.scroll_to_row(row, Some(Align::Center));
    }

    table
        .header(theme::HEADER_H, |mut header| {
            header.col(|_ui| {});
            header.col(|ui| {
                right_label(ui, "#", theme::TEXT_WEAK);
            });
            header.col(|ui| {
                if !sortable {
                    plain_header(ui, "标题");
                } else if sort_header(ui, "标题", SortKey::Title, sort, dir) {
                    sort_clicked = Some(SortKey::Title);
                }
            });
            header.col(|ui| {
                if !sortable {
                    plain_header(ui, "艺术家");
                } else if sort_header(ui, "艺术家", SortKey::Artist, sort, dir) {
                    sort_clicked = Some(SortKey::Artist);
                }
            });
            header.col(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if !sortable {
                        plain_header(ui, "文件大小");
                    } else if sort_header(ui, "文件大小", SortKey::Size, sort, dir) {
                        sort_clicked = Some(SortKey::Size);
                    }
                });
            });
            header.col(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if !sortable {
                        plain_header(ui, "时长");
                    } else if sort_header(ui, "时长", SortKey::Duration, sort, dir) {
                        sort_clicked = Some(SortKey::Duration);
                    }
                });
            });
            header.col(|_ui| {});
        })
        .body(|body| {
            body.rows(theme::ROW_H, rows.len(), |mut table_row| {
                let index = table_row.index();
                let item = &rows[index];
                table_row.set_selected(selected == Some(item.id));

                // 0 — favourite heart at the start of the row (§5).
                table_row.col(|ui| {
                    if heart(ui, item.favorite).clicked() {
                        action = Some(TableAction::ToggleFavorite(index));
                    }
                });

                // 1 — row number.
                table_row.col(|ui| {
                    right_label(ui, &(index + 1).to_string(), theme::TEXT_WEAK);
                });

                // 2 — title. This cell carries the row's accessible name.
                let (_, title_cell) = table_row.col(|ui| {
                    let color = if item.missing {
                        theme::TEXT_MISSING
                    } else {
                        theme::TEXT_PRIMARY
                    };
                    ui.add(
                        Label::new(
                            RichText::new(item.title)
                                .size(theme::FONT_ROW_TITLE)
                                .color(color),
                        )
                        .truncate()
                        .selectable(false),
                    );
                });
                let name = item.label();
                if title_cell.has_focus() {
                    focused_row = Some(index);
                }
                title_cell
                    .widget_info(|| WidgetInfo::labeled(egui::Role::Button, true, name.clone()));

                // 3 — artist.
                table_row.col(|ui| {
                    ui.add(
                        Label::new(
                            RichText::new(item.artist_text())
                                .size(theme::FONT_BODY)
                                .color(if item.missing {
                                    theme::TEXT_MISSING
                                } else {
                                    theme::TEXT_SECONDARY
                                }),
                        )
                        .truncate()
                        .selectable(false),
                    );
                });

                // 4 — file size, right aligned and monospaced.
                table_row.col(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add(
                            Label::new(
                                RichText::new(item.size_text())
                                    .font(theme::numeric())
                                    .color(if item.missing {
                                        theme::TEXT_MISSING
                                    } else {
                                        theme::TEXT_WEAK
                                    }),
                            )
                            .selectable(false),
                        );
                    });
                });

                // 5 — duration, right aligned and monospaced.
                table_row.col(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add(
                            Label::new(
                                RichText::new(item.duration_text())
                                    .font(theme::numeric())
                                    .color(if item.missing {
                                        theme::TEXT_MISSING
                                    } else {
                                        theme::TEXT_WEAK
                                    }),
                            )
                            .selectable(false),
                        );
                    });
                });

                // 6 — delete from disk (confirmed by the dialog).
                table_row.col(|ui| {
                    if trash(ui, item.title).clicked() {
                        action = Some(TableAction::Delete(index));
                    }
                });

                let response = table_row.response();
                if response.has_focus() {
                    focused_row = Some(index);
                }
                if response.secondary_clicked() {
                    response.request_focus();
                }
                response.context_menu(|ui| {
                    if action.is_none() && ui.button("改名").clicked() {
                        action = Some(TableAction::Edit(index));
                        ui.close();
                    }
                    if action.is_none() && ui.button("识别歌曲").clicked() {
                        action = Some(TableAction::Identify(index));
                        ui.close();
                    }
                    if action.is_none() && ui.button("定位音乐文件").clicked() {
                        action = Some(TableAction::Reveal(index));
                        ui.close();
                    }
                });
                if action.is_none() && response.double_clicked() {
                    action = Some(TableAction::Activate(index));
                } else if action.is_none() && response.clicked() {
                    action = Some(TableAction::Select(index));
                    // Clicking the list moves keyboard focus into it, so the
                    // ↑/↓/Enter rules of ui.md §5 work immediately afterwards.
                    response.request_focus();
                }
            });
        });

    // Enter while a row (i.e. the list) has focus (§5). ↑/↓ are global volume
    // shortcuts and are consumed in `App::handle_global_keys` before the table
    // is drawn, so they no longer move the selection.
    if let Some(index) = focused_row {
        if ui.input(|input| input.key_pressed(Key::Enter)) {
            action = Some(TableAction::Activate(index));
        }
    }

    output.action = action;
    output.sort = sort_clicked;
    output
}

fn empty_state(ui: &mut Ui, empty: Empty, output: &mut TableOutput) {
    let height = ui.available_height();
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), height),
        Layout::top_down(Align::Center),
        |ui| {
            ui.add_space((height / 4.0).max(24.0));
            ui.add(
                Label::new(
                    RichText::new(empty.text())
                        .size(theme::FONT_BODY)
                        .color(theme::TEXT_SECONDARY),
                )
                .wrap(),
            );
            if empty == Empty::All {
                ui.add_space(theme::GAP_M);
                if super::sidebar::accent_button(ui, "添加文件夹", theme::PRIMARY_BUTTON_W)
                    .clicked()
                {
                    output.add_folder = true;
                }
            }
        },
    );
}

/// A header cell for a view whose order is fixed: no arrow, no click target,
/// so the sort state cannot change from a list that ignores it (`docs/ui.md` §5.2).
fn plain_header(ui: &mut Ui, label: &str) {
    ui.add(
        Label::new(
            RichText::new(label)
                .size(theme::FONT_DETAIL)
                .color(theme::TEXT_WEAK),
        )
        .selectable(false),
    );
}

fn sort_header(ui: &mut Ui, label: &str, key: SortKey, active: SortKey, dir: SortDir) -> bool {
    let text = if key == active {
        format!("{label} {}", if dir == SortDir::Asc { "▲" } else { "▼" })
    } else {
        label.to_owned()
    };
    let color = if key == active {
        theme::ACCENT
    } else {
        theme::TEXT_WEAK
    };
    let response = ui.add(
        Label::new(RichText::new(text).size(theme::FONT_DETAIL).color(color))
            .sense(Sense::click())
            .selectable(false),
    );
    response.clicked()
}

fn right_label(ui: &mut Ui, text: &str, color: Color32) {
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        ui.add(
            Label::new(RichText::new(text).font(theme::numeric()).color(color)).selectable(false),
        );
    });
}

/// Painted heart: avoids depending on a symbol glyph while keeping the
/// accessible name `收藏` / `取消收藏` (§6).
fn heart(ui: &mut Ui, filled: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
    let color = if filled {
        theme::ACCENT
    } else if response.hovered() {
        theme::TEXT_SECONDARY
    } else {
        theme::TEXT_WEAK
    };
    paint_heart(ui.painter(), rect.center(), color, filled);
    let name = if filled { "取消收藏" } else { "收藏" };
    response.widget_info(|| WidgetInfo::labeled(egui::Role::Button, true, name));
    response
}

/// Painted trash can; the accessible name carries the track title so each
/// row's action is distinguishable to kittest/UIA.
fn trash(ui: &mut Ui, title: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(24.0, 24.0), Sense::click());
    let color = if response.hovered() {
        theme::DANGER
    } else {
        theme::TEXT_WEAK
    };
    let painter = ui.painter();
    let center = rect.center();
    let body = egui::Rect::from_min_max(center + vec2(-4.0, -3.0), center + vec2(4.0, 7.0));
    painter.rect_filled(body, 1.0, color);
    painter.line_segment(
        [center + vec2(-6.0, -4.5), center + vec2(6.0, -4.5)],
        Stroke::new(1.6, color),
    );
    painter.line_segment(
        [center + vec2(-2.0, -7.0), center + vec2(2.0, -7.0)],
        Stroke::new(1.6, color),
    );
    response.widget_info(|| WidgetInfo::labeled(egui::Role::Button, true, format!("删除 {title}")));
    response
}

fn paint_heart(painter: &Painter, center: Pos2, color: Color32, filled: bool) {
    let r = 5.0;
    let left = center + vec2(-r * 0.8, -r * 0.35);
    let right = center + vec2(r * 0.8, -r * 0.35);
    if filled {
        painter.circle_filled(left, r, color);
        painter.circle_filled(right, r, color);
        painter.add(Shape::convex_polygon(
            vec![
                left + vec2(-r * 0.85, 0.0),
                right + vec2(r * 0.85, 0.0),
                center + vec2(0.0, r * 2.0),
            ],
            color,
            Stroke::NONE,
        ));
    } else {
        painter.circle_stroke(left, r, Stroke::new(1.0, color));
        painter.circle_stroke(right, r, Stroke::new(1.0, color));
        painter.line_segment(
            [left + vec2(-r * 0.85, 0.0), center + vec2(0.0, r * 2.0)],
            Stroke::new(1.0, color),
        );
        painter.line_segment(
            [right + vec2(r * 0.85, 0.0), center + vec2(0.0, r * 2.0)],
            Stroke::new(1.0, color),
        );
    }
}

/// `269_000` -> `4:29`; hours use `h:mm:ss`.
pub fn format_duration(ms: u64) -> String {
    let total = ms / 1000;
    let (hours, minutes, seconds) = (total / 3600, (total % 3600) / 60, total % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// `4_404_019` -> `4.2 MB`; binary units (1 KB = 1024 B), one decimal above B.
pub fn format_size(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = 1024 * KB;
    const GB: u64 = 1024 * MB;
    if bytes < KB {
        format!("{bytes} B")
    } else if bytes < MB {
        format!("{:.1} KB", bytes as f64 / KB as f64)
    } else if bytes < GB {
        format!("{:.1} MB", bytes as f64 / MB as f64)
    } else {
        format!("{:.1} GB", bytes as f64 / GB as f64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(title: &str, artist: &str, ms: Option<u64>) -> Row<'static> {
        Row {
            id: Box::leak(Box::new(TrackId("x".into()))),
            path: r"C:\Music\x.mp3",
            title: Box::leak(title.to_owned().into_boxed_str()),
            artist: Box::leak(artist.to_owned().into_boxed_str()),
            duration_ms: ms,
            size_bytes: Some(4_404_019),
            missing: false,
            failed: false,
            favorite: false,
        }
    }

    /// Rows for `count` tracks; the sequence of titles is stable across calls.
    fn rows_for<'a>(ids: &'a [TrackId], titles: &'a [String]) -> Vec<Row<'a>> {
        ids.iter()
            .zip(titles)
            .map(|(id, title)| Row {
                id,
                path: "C:\\Music\\x.mp3",
                title,
                artist: "测试",
                duration_ms: Some(180_000),
                size_bytes: None,
                missing: false,
                failed: false,
                favorite: false,
            })
            .collect()
    }

    /// One frame of the table; returns where `曲目047` was painted, if at all.
    fn paint_frame(
        ctx: &egui::Context,
        rows: &[Row<'_>],
        scroll_to: Option<usize>,
        time: f64,
    ) -> Option<f32> {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 600.0),
                )),
                time: Some(time),
                ..Default::default()
            },
            |ui| {
                show(
                    ui,
                    rows,
                    None,
                    SortKey::Title,
                    SortDir::Asc,
                    true,
                    Empty::All,
                    scroll_to,
                );
            },
        );
        output.textures_delta.clear();
        output.shapes.iter().find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == "曲目047" => {
                let rect = egui::Rect::from_min_size(text.pos, text.galley.size());
                Some(rect.center().y)
            }
            _ => None,
        })
    }

    /// `314` = the middle of the body (28-point header, 600-point table).
    const CENTRE_Y: f32 = 314.0;

    #[test]
    fn scroll_to_centres_the_target_row_in_the_painted_output() {
        let ctx = egui::Context::default();
        theme::setup_fonts(&ctx);
        theme::apply_style(&ctx);
        let ids: Vec<TrackId> = (0..100).map(|i| TrackId(format!("track-{i}"))).collect();
        let titles: Vec<String> = (0..100).map(|i| format!("曲目{i:03}")).collect();
        let rows = rows_for(&ids, &titles);

        let mut target_y = None;
        for frame in 0..120 {
            let scroll_to = (frame == 1).then_some(47);
            target_y = paint_frame(&ctx, &rows, scroll_to, frame as f64 / 60.0);
        }

        let target_y = target_y.expect("target row must be painted after locating");
        assert!(
            (target_y - CENTRE_Y).abs() <= 1.0,
            "located row must be centred: painted y={target_y}, expected y={CENTRE_Y}"
        );
    }

    /// The real failure: locate is pressed while a *short* view (favourites,
    /// history, a filtered search) is showing, so the table's scroll bounds are
    /// near zero. The view then switches to the queue and asks for a deep row.
    #[test]
    fn scroll_to_centres_the_target_row_after_a_short_view() {
        let ctx = egui::Context::default();
        theme::setup_fonts(&ctx);
        theme::apply_style(&ctx);
        let ids: Vec<TrackId> = (0..100).map(|i| TrackId(format!("track-{i}"))).collect();
        let titles: Vec<String> = (0..100).map(|i| format!("曲目{i:03}")).collect();
        let all = rows_for(&ids, &titles);
        let short = rows_for(&ids[..4], &titles[..4]);

        // Four rows: the content is shorter than the viewport, so the scroll
        // bounds stay at zero.
        for frame in 0..5 {
            assert_eq!(
                paint_frame(&ctx, &short, None, frame as f64 / 60.0),
                None,
                "曲目047 is not in the short view"
            );
        }

        // Locate: the queue replaces the short view and row 47 must be centred.
        let mut target_y = None;
        for frame in 5..120 {
            let scroll_to = (frame == 5).then_some(47);
            target_y = paint_frame(&ctx, &all, scroll_to, frame as f64 / 60.0);
        }

        let target_y = target_y.expect("target row must be painted after locating");
        assert!(
            (target_y - CENTRE_Y).abs() <= 1.0,
            "coming from a short view, the located row must still be centred: \
             painted y={target_y}, expected y={CENTRE_Y}"
        );
    }

    #[test]
    fn durations_are_mm_ss() {
        assert_eq!(format_duration(0), "0:00");
        assert_eq!(format_duration(269_000), "4:29");
        assert_eq!(format_duration(3_599_000), "59:59");
        assert_eq!(format_duration(3_600_000), "1:00:00");
        assert_eq!(format_duration(5_105_000), "1:25:05");
    }

    #[test]
    fn sizes_use_binary_units_with_one_decimal() {
        assert_eq!(format_size(0), "0 B");
        assert_eq!(format_size(1_023), "1023 B");
        assert_eq!(format_size(1_024), "1.0 KB");
        assert_eq!(format_size(20_480), "20.0 KB");
        assert_eq!(format_size(1_048_576), "1.0 MB");
        assert_eq!(format_size(4_404_019), "4.2 MB");
        assert_eq!(format_size(1_073_741_824), "1.0 GB");
    }

    #[test]
    fn size_text_handles_missing_unknown_and_failed_rows() {
        assert_eq!(row("晴天", "周杰伦", Some(269_000)).size_text(), "4.2 MB");
        let unknown = Row {
            size_bytes: None,
            ..row("晴天", "周杰伦", Some(269_000))
        };
        assert_eq!(unknown.size_text(), "--");
        let missing = Row {
            missing: true,
            size_bytes: None,
            ..row("旧梦", "", None)
        };
        assert_eq!(missing.size_text(), "缺失");
        let failed = Row {
            failed: true,
            ..row("坏文件", "某人", Some(123_000))
        };
        assert_eq!(
            failed.size_text(),
            "4.2 MB",
            "a bad tag leaves the file (and its size) in place"
        );
    }

    #[test]
    fn column_widths_leave_room_for_the_minimum_window() {
        let compact = Widths::for_available(528.0);
        let compact_fixed =
            28.0 + 40.0 + compact.artist + compact.size + 64.0 + 32.0 + compact.title_min;
        assert!(
            compact_fixed <= 528.0,
            "compact columns need {compact_fixed} points but the 720-wide window gives 528"
        );

        let wide = Widths::for_available(708.0);
        let wide_fixed = 28.0 + 40.0 + wide.artist + wide.size + 64.0 + 32.0 + wide.title_min;
        assert!(
            wide_fixed <= 708.0,
            "default columns need {wide_fixed} points but the 900-wide window gives 708"
        );
        assert!(
            wide.artist > compact.artist,
            "artist only shrinks when narrow"
        );
    }

    #[test]
    fn row_labels_follow_ui_md() {
        let normal = row("晴天", "周杰伦", Some(269_000));
        assert_eq!(normal.label(), "晴天 - 周杰伦 - 4:29");
        let unknown = row("旧梦", "", None);
        assert_eq!(unknown.label(), "旧梦 - 未知艺术家 - --:--");
        let missing = Row {
            missing: true,
            ..row("旧梦", "周杰伦", Some(269_000))
        };
        assert_eq!(missing.label(), "旧梦 - 周杰伦 - 缺失，缺失");
    }

    #[test]
    fn failed_rows_show_dashes() {
        let failed = Row {
            failed: true,
            ..row("坏文件", "某人", Some(123_000))
        };
        assert_eq!(failed.duration_text(), "--:--");
    }

    #[test]
    fn empty_state_texts_match_ui_md() {
        assert_eq!(Empty::All.text(), "还没有歌曲");
        assert_eq!(
            Empty::Favorites.text(),
            "还没有收藏。点行首的 ♡ 收藏当前歌曲。"
        );
        assert_eq!(Empty::Queue.text(), "队列是空的。双击任意歌曲开始播放。");
        assert_eq!(Empty::Search.text(), "没有匹配的歌曲");
    }
}
