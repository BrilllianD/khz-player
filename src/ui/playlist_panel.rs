//! Playlist editor: tabs, track list, ADD/REM/SEL/MISC/LIST menus.

use std::collections::HashSet;
use std::path::PathBuf;

use egui::{
    Align2, FontId, Rect, RichText, Sense, TextStyle, TextWrapMode, Ui, WidgetText, pos2, vec2,
};

use super::widgets;
use crate::app::{App, Confirm, PromptKind, ScrollMode};
use crate::audio::PlayerState;
use crate::config::PLAYLIST_TEXT_DEFAULT;
use crate::dialog::Purpose;
use crate::library::{Meta, Track, format_duration};
use crate::playlist::{ClickMods, Playlist, SortKey};

/// Sizes of a playlist row at one text size, all in points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct RowMetrics {
    pub font: f32,
    pub height: f32,
    /// Width of one digit of the number column.
    pub num_char: f32,
}

impl RowMetrics {
    pub(crate) fn new(size: f32) -> Self {
        Self {
            font: size,
            height: (size * 17.0 / 12.0).round(),
            num_char: size * 7.5 / 12.0,
        }
    }

    /// Width of the number column of a list of `n` rows.
    fn num_width(&self, n: usize) -> f32 {
        format!("{n}").len() as f32 * self.num_char + self.font
    }
}

/// Text, spacing and widget heights of `ui`, times `k`.
pub(crate) fn scale_style(ui: &mut Ui, k: f32) {
    let style = ui.style_mut();
    for font in style.text_styles.values_mut() {
        font.size *= k;
    }
    let s = &mut style.spacing;
    s.item_spacing *= k;
    s.button_padding *= k;
    s.interact_size.y *= k;
    s.icon_width *= k;
    s.icon_width_inner *= k;
    s.icon_spacing *= k;
}

/// Least height of the playlist section at a text size: PLAYLIST_MIN_H, or five rows, tabs and
/// two footer rows.
pub(crate) fn min_height(size: f32) -> f32 {
    let k = size / PLAYLIST_TEXT_DEFAULT;
    // 10: border and margin. 66: tabs 18, gap 3, footer 24 and a second footer row 21.
    let five_rows = 5.0 * RowMetrics::new(size).height;
    super::PLAYLIST_MIN_H.max((10.0 + 66.0 * k + five_rows).ceil())
}

/// A row is greyed when its file failed to play or the tag read found it gone.
/// No file system access: this runs for every visible row each frame.
fn row_muted(t: &Track, failed: &HashSet<PathBuf>) -> bool {
    failed.contains(&t.path) || t.meta == Meta::Missing
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let theme = app.theme.clone();
    let full = ui.max_rect().shrink(4.0);
    ui.scope_builder(egui::UiBuilder::new().max_rect(full), |ui| {
        let k = app.cfg.playlist_text_size / PLAYLIST_TEXT_DEFAULT;
        scale_style(ui, k);
        tabs(app, ui);
        let footer_h = 24.0 * k;
        let list_h = (ui.available_height() - footer_h).max(40.0);
        let list_rect = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), list_h));
        ui.painter().rect_filled(list_rect, 0.0, theme.bg_darker);
        ui.scope_builder(egui::UiBuilder::new().max_rect(list_rect), |ui| {
            rows(app, ui);
        });
        ui.advance_cursor_after_rect(list_rect);
        footer(app, ui);
    });
}

fn tabs(app: &mut App, ui: &mut Ui) {
    let theme = app.theme.clone();
    let mut switch = None;
    let mut action: Option<PromptKind> = None;
    let mut delete = None;
    let size = app.cfg.playlist_text_size;
    let k = size / PLAYLIST_TEXT_DEFAULT;
    let size_id = egui::Id::new("pl-tabs-size");
    let resized = ui
        .ctx()
        .data(|d| d.get_temp::<f32>(size_id))
        .is_some_and(|old| old != size);
    ui.ctx().data_mut(|d| d.insert_temp(size_id, size));
    egui::ScrollArea::horizontal()
        .id_salt("pl-tabs")
        .max_height(22.0 * k)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0 * k;
                for (i, p) in app.playlists.iter().enumerate() {
                    let playing = i == app.playing_list && app.state != PlayerState::Stopped;
                    let text = if playing {
                        RichText::new(format!("▸ {}", p.name))
                    } else {
                        RichText::new(&p.name)
                    };
                    let resp = widgets::steady_selectable(ui, i == app.active, text.monospace());
                    if resized && i == app.active {
                        resp.scroll_to_me(None);
                    }
                    if resp.clicked() {
                        switch = Some(i);
                    }
                    if resp.double_clicked() {
                        action = Some(PromptKind::RenamePlaylist(i));
                    }
                    resp.context_menu(|ui| {
                        if ui.button("Rename…").clicked() {
                            action = Some(PromptKind::RenamePlaylist(i));
                            ui.close();
                        }
                        if ui.button("Delete").clicked() {
                            delete = Some(i);
                            ui.close();
                        }
                    });
                }
                if ui
                    .button(RichText::new("+").monospace().color(theme.accent))
                    .on_hover_text("New playlist")
                    .clicked()
                {
                    action = Some(PromptKind::NewPlaylist);
                }
            });
        });
    if let Some(i) = switch {
        app.active = i;
        app.mark_cfg();
    }
    if let Some(i) = delete {
        app.request_confirm(Confirm::DeletePlaylist(i));
    }
    if let Some(kind) = action {
        let text = match &kind {
            PromptKind::RenamePlaylist(i) => app.playlists[*i].name.clone(),
            _ => String::new(),
        };
        app.open_prompt(kind, text);
    }
}

/// egui id root of one playlist's list state: the DB id once saved, else the index.
fn list_id(db_id: Option<i64>, index: usize) -> egui::Id {
    match db_id {
        Some(id) => egui::Id::new(("pl-db", id)),
        None => egui::Id::new(("pl-new", index)),
    }
}

/// Id of row `row` of the list `list`.
fn row_id(list: egui::Id, row: usize) -> egui::Id {
    list.with(("row", row))
}

/// The row a context menu was opened on, and the file it held then.
#[derive(Debug, Clone, PartialEq)]
struct MenuTarget {
    row: usize,
    path: PathBuf,
}

/// `Some(target.row)` only while `tracks[target.row]` still has `target.path`.
fn menu_row(target: &MenuTarget, tracks: &[Track]) -> Option<usize> {
    tracks
        .get(target.row)
        .filter(|t| t.path == target.path)
        .map(|_| target.row)
}

/// Always empties `slot`; returns the request only when its row is `< n`.
fn take_scroll(slot: &mut Option<(usize, ScrollMode)>, n: usize) -> Option<(usize, ScrollMode)> {
    slot.take().filter(|&(row, _)| row < n)
}

fn rows(app: &mut App, ui: &mut Ui) {
    let theme = app.theme.clone();
    let m = RowMetrics::new(app.cfg.playlist_text_size);
    app.ui.playlist_page_rows = ((ui.available_height() / m.height).floor() as usize).max(1);
    let active = app.active;
    let is_playing_list = active == app.playing_list && app.now.is_some();
    let n = app.playlists[active].len();
    let list = list_id(app.playlists[active].id, active);
    let scroll = take_scroll(&mut app.ui.scroll_to, n);
    if n == 0 {
        let area = ui.max_rect();
        let k = m.font / PLAYLIST_TEXT_DEFAULT;
        let galley = ui.painter().layout(
            "Empty — drop files, press L, or add from the library (Alt+L)".to_owned(),
            FontId::monospace(11.0 * k),
            theme.text_dim,
            area.width() - 16.0,
        );
        let at = Align2::CENTER_CENTER.anchor_size(area.center(), galley.size());
        ui.painter().galley(at.min, galley, theme.text_dim);
        return;
    }
    let num_w = m.num_width(n);
    let font = FontId::monospace(m.font);
    let mut clicked: Option<(usize, egui::Modifiers)> = None;
    let mut play: Option<usize> = None;
    let mut remove_ctx = false;
    let mut queue_ctx = false;
    let mut info_ctx: Option<usize> = None;
    // Drag-reorder: set when a row drag starts, cleared on release.
    let drag_id = list.with("drag");
    let mut dragging = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(drag_id))
        .unwrap_or(false);
    // The release can happen where this panel never sees it (outside the
    // window, another tab, panel hidden); a flag with no button held, or with
    // a new press, is left over from such a drag.
    if dragging
        && ui.input(|i| {
            i.pointer.any_pressed() || !(i.pointer.any_down() || i.pointer.any_released())
        })
    {
        ui.ctx().data_mut(|d| d.remove::<bool>(drag_id));
        dragging = false;
    }
    let pointer = ui.input(|i| i.pointer.interact_pos());
    let mut drag_start: Option<usize> = None;
    let mut drop_gap: Option<usize> = None;

    let mut area = egui::ScrollArea::vertical()
        .id_salt(list.with("rows"))
        .auto_shrink([false, false]);
    // Scroll offset, height and row height of the list as last shown.
    let view_id = list.with("view");
    let shown = ui.ctx().data(|d| d.get_temp::<(f32, f32, f32)>(view_id));
    let mut view = shown.map(|(top, height, _)| (top, height));
    let mut offset = None;
    if let Some((top, height, old)) = shown
        && old != m.height
    {
        let pl = &app.playlists[active];
        let anchor = [pl.cursor, pl.current].into_iter().flatten().find(|&r| {
            r < n && scroll_target(r, (top, height), old, ScrollMode::Nearest).is_none()
        });
        let height = ui.available_height();
        let y = rescaled_offset((top, height), old, m.height, anchor, n);
        view = Some((y, height));
        offset = Some(y);
    }
    if let Some((row, mode)) = scroll {
        let view = view.unwrap_or((f32::NAN, ui.available_height()));
        offset = scroll_target(row, view, m.height, mode).or(offset);
    }
    if let Some(y) = offset {
        area = area.vertical_scroll_offset(y);
    }
    // show_rows takes its row stride from this ui's spacing, so zero it here,
    // not inside the closure, or rows drift from where egui puts them.
    ui.spacing_mut().item_spacing.y = 0.0;
    let out = area.show_rows(ui, m.height, n, |ui, range| {
        let pl = &app.playlists[active];
        for i in range {
            let t = &pl.tracks[i];
            let (_, rect) = ui.allocate_space(vec2(ui.available_width(), m.height));
            let resp = ui.interact(rect, row_id(list, i), Sense::click_and_drag());
            let selected = pl.selected.contains(&i);
            let current = is_playing_list && pl.current == Some(i);
            let p = ui.painter();
            if selected {
                p.rect_filled(rect, 0.0, theme.selection);
            } else if resp.hovered() {
                p.rect_filled(rect, 0.0, theme.bg_dark);
            }
            if pl.cursor == Some(i) {
                p.rect_stroke(
                    rect,
                    0.0,
                    egui::Stroke::new(1.0, theme.text_dim),
                    egui::StrokeKind::Inside,
                );
            }
            let color = if current {
                theme.text_bright
            } else if row_muted(t, &app.failed) {
                theme.muted
            } else {
                theme.text
            };
            let painter = p.with_clip_rect(rect);
            painter.text(
                pos2(rect.left() + num_w - m.font / 2.0, rect.center().y),
                Align2::RIGHT_CENTER,
                format!("{}.", i + 1),
                font.clone(),
                if current {
                    theme.accent
                } else {
                    theme.text_dim
                },
            );
            let dur = t.duration().map(format_duration).unwrap_or_default();
            let dur_rect = painter.text(
                pos2(rect.right() - 6.0, rect.center().y),
                Align2::RIGHT_CENTER,
                &dur,
                font.clone(),
                color,
            );
            let mut name_right = dur_rect.left();
            if let Some(k) = pl.queue_pos(i) {
                let q_rect = painter.text(
                    pos2(dur_rect.left() - 8.0, rect.center().y),
                    Align2::RIGHT_CENTER,
                    format!("[{}]", k + 1),
                    font.clone(),
                    theme.accent,
                );
                name_right = q_rect.left();
            }
            let name_clip = Rect::from_min_max(
                pos2(rect.left() + num_w, rect.top()),
                pos2(name_right - 8.0, rect.bottom()),
            );
            painter.with_clip_rect(name_clip).text(
                pos2(name_clip.left(), rect.center().y),
                Align2::LEFT_CENTER,
                t.display_name(),
                font.clone(),
                color,
            );
            if resp.drag_started() {
                drag_start = Some(i);
            }
            if dragging
                && let Some(pos) = pointer
                && let Some(gap) = drop_gap_at(pos, i, n, rect, ui.clip_rect())
            {
                let y = if gap == i { rect.top() } else { rect.bottom() };
                p.hline(rect.x_range(), y, egui::Stroke::new(2.0, theme.accent));
                drop_gap = Some(gap);
            }
            if resp.double_clicked() {
                play = Some(i);
            } else if resp.clicked() {
                clicked = Some((i, ui.input(|inp| inp.modifiers)));
            }
            if resp.secondary_clicked() && !selected {
                clicked = Some((i, egui::Modifiers::NONE));
            }
            if resp.secondary_clicked() {
                let target = MenuTarget {
                    row: i,
                    path: t.path.clone(),
                };
                ui.ctx()
                    .data_mut(|d| d.insert_temp(list.with("menu"), target));
            }
            resp.context_menu(|ui| {
                let target = ui
                    .ctx()
                    .data(|d| d.get_temp::<MenuTarget>(list.with("menu")));
                let Some(row) = target.and_then(|m| menu_row(&m, &pl.tracks)) else {
                    ui.close();
                    return;
                };
                if ui.button("Play").clicked() {
                    play = Some(row);
                    ui.close();
                }
                if ui.button("Queue / unqueue (Q)").clicked() {
                    queue_ctx = true;
                    ui.close();
                }
                if ui.button("File info (Alt+3)").clicked() {
                    info_ctx = Some(row);
                    ui.close();
                }
                if ui.button("Remove selected").clicked() {
                    remove_ctx = true;
                    ui.close();
                }
                ui.separator();
                ui.label(
                    RichText::new(pl.tracks[row].path.to_string_lossy())
                        .small()
                        .color(theme.text_dim),
                );
            });
        }
        // Scroll while dragging near the top or bottom edge.
        if dragging && let Some(pos) = pointer {
            let clip = ui.clip_rect();
            let edge = m.height.min(clip.height() / 2.0);
            if pos.y < clip.top() + edge {
                ui.scroll_with_delta(vec2(0.0, 6.0));
            } else if pos.y > clip.bottom() - edge {
                ui.scroll_with_delta(vec2(0.0, -6.0));
            }
        }
    });
    let view = (out.state.offset.y, out.inner_rect.height(), m.height);
    ui.ctx().data_mut(|d| d.insert_temp(view_id, view));

    if let Some(i) = drag_start {
        let pl = &mut app.playlists[active];
        if !pl.selected.contains(&i) {
            pl.selected.clear();
            pl.selected.insert(i);
            pl.anchor = Some(i);
            pl.cursor = Some(i);
        }
        ui.ctx().data_mut(|d| d.insert_temp(drag_id, true));
    }
    if dragging {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        // Keeps edge scrolling going while the pointer holds still.
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(16));
        if ui.input(|i| i.pointer.any_released()) {
            ui.ctx().data_mut(|d| d.remove::<bool>(drag_id));
            if let Some(gap) = drop_gap
                && app.playlists[active].move_selected(gap)
            {
                app.after_playlist_edit();
            }
        }
    }

    if let Some((i, m)) = clicked {
        app.playlists[active].click(
            i,
            ClickMods {
                ctrl: m.ctrl,
                shift: m.shift,
            },
        );
    }
    if let Some(i) = play {
        app.play_index(active, i);
    }
    if remove_ctx {
        app.remove_selected();
    }
    if queue_ctx {
        app.enqueue_selected();
    }
    if let Some(i) = info_ctx
        && let Some(t) = app.playlists[active].tracks.get(i).cloned()
    {
        app.open_info(t);
    }
}

/// Drop gap for pointer `pos` over row `i` of `n`; `None` outside `clip` (x, above its top or
/// below its bottom, so a row partly scrolled out takes no release on its hidden part).
/// The last row also owns the space down to the bottom of `clip`.
fn drop_gap_at(pos: egui::Pos2, i: usize, n: usize, row: Rect, clip: Rect) -> Option<usize> {
    if pos.x < clip.left() || pos.x > clip.right() || pos.y < clip.top() || pos.y > clip.bottom() {
        return None;
    }
    let (y, top, bottom, list_bottom) = (pos.y, row.top(), row.bottom(), clip.bottom());
    if y >= top && y < (top + bottom) / 2.0 {
        Some(i)
    } else if y >= (top + bottom) / 2.0 && y < bottom {
        Some(i + 1)
    } else if i + 1 == n && y >= bottom && y <= list_bottom {
        Some(n)
    } else {
        None
    }
}

/// Scroll offset that brings `row` into a list view of `(offset, height)`:
/// `Third` puts the row a third of the way down, `Nearest` at the nearest
/// edge. `None` when the row is already fully in view.
fn scroll_target(
    row: usize,
    (top, height): (f32, f32),
    row_h: f32,
    mode: ScrollMode,
) -> Option<f32> {
    let y = row as f32 * row_h;
    if y >= top && y + row_h <= top + height {
        return None;
    }
    match mode {
        ScrollMode::Third => Some((y - height / 3.0).max(0.0)),
        ScrollMode::Nearest if y < top => Some(y),
        ScrollMode::Nearest => Some((y + row_h - height).max(0.0)),
    }
}

/// Scroll offset after the row height changed from `from` to `to`, for a view of
/// `(offset, height)` over `n` rows. The centre of row `anchor` stays where it was, moved only
/// to show the whole row; without an anchor the top row stays on top.
fn rescaled_offset(
    (top, height): (f32, f32),
    from: f32,
    to: f32,
    anchor: Option<usize>,
    n: usize,
) -> f32 {
    let y = match anchor {
        Some(r) => {
            let r = r as f32;
            (top + (r + 0.5) * (to - from))
                .max((r + 1.0) * to - height)
                .min(r * to)
        }
        None => top / from * to,
    };
    // Not `clamp`: it panics when the list is shorter than the view.
    y.min(n as f32 * to - height).max(0.0)
}

/// What the footer shows when `avail` points are free.
#[derive(Debug, PartialEq)]
struct FooterFit {
    /// The info text; wider than `avail` only when it has to be elided.
    info: String,
    /// Whether the download label is painted.
    dl: bool,
    /// Everything, for the tooltip; `None` when nothing was shortened.
    full: Option<String>,
}

/// Fits the footer into `avail` points: the download label goes first, then the
/// selection, and last the totals are elided. `adding` and `sel` carry their own
/// separators and may be empty; `gap` separates the info text from the label.
fn footer_fit(
    adding: &str,
    sel: &str,
    totals: &str,
    dl: Option<&str>,
    avail: f32,
    gap: f32,
    width: impl Fn(&str) -> f32,
) -> FooterFit {
    let line = format!("{adding}{sel}{totals}");
    let full = match dl {
        Some(d) => format!("{d}  {line}"),
        None => line.clone(),
    };
    let line_w = width(&line);
    if let Some(d) = dl
        && line_w + gap + width(d) <= avail
    {
        return FooterFit {
            info: line,
            dl: true,
            full: None,
        };
    }
    if line_w <= avail {
        return FooterFit {
            info: line,
            dl: false,
            full: dl.map(|_| full),
        };
    }
    FooterFit {
        info: format!("{adding}{totals}"),
        dl: false,
        full: Some(full),
    }
}

fn footer(app: &mut App, ui: &mut Ui) {
    let theme = app.theme.clone();
    let k = app.cfg.playlist_text_size / PLAYLIST_TEXT_DEFAULT;
    ui.add_space(3.0 * k);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0 * k;
        ui.menu_button("ADD", |ui| {
            let idle = !app.dialog_open();
            if ui
                .add_enabled(idle, egui::Button::new("Add files…"))
                .clicked()
            {
                app.open_dialog(Purpose::AddFiles);
                ui.close();
            }
            if ui
                .add_enabled(idle, egui::Button::new("Add folder…"))
                .clicked()
            {
                app.open_dialog(Purpose::AddFolder);
                ui.close();
            }
            if ui.button("Type a path…").clicked() {
                app.open_prompt(PromptKind::AddPath, "");
                ui.close();
            }
            if ui.button("Download URL… (Ctrl+L)").clicked() {
                app.open_prompt(PromptKind::Download, "");
                ui.close();
            }
            let has_rows = !app.downloads().is_empty();
            if ui
                .add_enabled(has_rows, egui::Button::new("Downloads…"))
                .clicked()
            {
                app.open_jobs();
                ui.close();
            }
            if ui.button("Whole library").clicked() {
                let all: Vec<usize> = (0..app.library.len()).collect();
                app.add_library_tracks(&all, false);
                ui.close();
            }
        });
        let mut remove_sel = false;
        let mut remove_missing = false;
        let mut clear = false;
        ui.menu_button("REM", |ui| {
            if ui.button("Remove selected (Del)").clicked() {
                remove_sel = true;
                ui.close();
            }
            if ui.button("Crop (keep selected)").clicked() {
                app.edit_playlist(app.active, Playlist::crop_selected);
                ui.close();
            }
            if ui.button("Remove missing files").clicked() {
                remove_missing = true;
                ui.close();
            }
            if ui.button("Remove duplicates").clicked() {
                app.edit_playlist(app.active, Playlist::remove_duplicates);
                ui.close();
            }
            if ui
                .button("Remove duplicate songs (tags)")
                .on_hover_text("Same artist and title, length within 2 s; keeps the first")
                .clicked()
            {
                app.edit_playlist(app.active, Playlist::remove_duplicate_songs);
                ui.close();
            }
            ui.separator();
            if ui.button("Clear playlist").clicked() {
                clear = true;
                ui.close();
            }
        });
        ui.menu_button("SEL", |ui| {
            let pl = &mut app.playlists[app.active];
            if ui.button("Select all (Ctrl+A)").clicked() {
                pl.select_all();
                ui.close();
            }
            if ui.button("Select none").clicked() {
                pl.select_none();
                ui.close();
            }
            if ui.button("Invert selection").clicked() {
                pl.invert_selection();
                ui.close();
            }
        });
        ui.menu_button("MISC", |ui| {
            if ui.button("Sort by title").clicked() {
                app.edit_playlist(app.active, |p| p.sort(SortKey::Title));
                ui.close();
            }
            if ui.button("Sort by artist").clicked() {
                app.edit_playlist(app.active, |p| p.sort(SortKey::Artist));
                ui.close();
            }
            if ui.button("Sort by album").clicked() {
                app.edit_playlist(app.active, |p| p.sort(SortKey::Album));
                ui.close();
            }
            if ui.button("Sort by path").clicked() {
                app.edit_playlist(app.active, |p| p.sort(SortKey::Path));
                ui.close();
            }
            ui.separator();
            if ui.button("Reverse").clicked() {
                app.edit_playlist(app.active, Playlist::reverse);
                ui.close();
            }
            if ui.button("Randomize").clicked() {
                app.edit_playlist(app.active, Playlist::randomize);
                ui.close();
            }
        });
        ui.menu_button("LIST", |ui| {
            let mut kind = None;
            if ui.button("New…").clicked() {
                kind = Some(PromptKind::NewPlaylist);
            }
            if ui.button("Rename…").clicked() {
                kind = Some(PromptKind::RenamePlaylist(app.active));
            }
            if ui.button("Import M3U…").clicked() {
                kind = Some(PromptKind::ImportM3u);
            }
            if ui.button("Export M3U…").clicked() {
                kind = Some(PromptKind::ExportM3u);
            }
            ui.separator();
            if ui.button("Delete playlist").clicked() {
                app.request_confirm(Confirm::DeletePlaylist(app.active));
                ui.close();
            }
            if let Some(kind) = kind {
                let music = app
                    .cfg
                    .library_roots
                    .first()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "~".into());
                let text = match &kind {
                    PromptKind::RenamePlaylist(i) => app.playlists[*i].name.clone(),
                    PromptKind::ExportM3u => {
                        format!("{music}/{}.m3u8", app.playlists[app.active].name)
                    }
                    PromptKind::ImportM3u => format!("{music}/"),
                    _ => String::new(),
                };
                app.open_prompt(kind, text);
                ui.close();
            }
        });
        if remove_sel {
            app.remove_selected();
        }
        if remove_missing {
            app.remove_missing_files(app.active);
        }
        if clear {
            app.request_confirm(Confirm::ClearPlaylist(app.active));
        }

        let dl = app.download_label();
        let mut open_jobs = false;
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            // The space right of the menus; taken before anything is added.
            let avail = ui.available_width();
            let width = |s: &str| {
                WidgetText::from(RichText::new(s).monospace())
                    .into_galley(
                        ui,
                        Some(TextWrapMode::Extend),
                        f32::INFINITY,
                        TextStyle::Monospace,
                    )
                    .size()
                    .x
            };
            // Not even an ellipsis fits: anything painted would cover a button.
            if avail < width("…") {
                return;
            }
            let pl = &app.playlists[app.active];
            let total = std::time::Duration::from_millis(pl.total_duration_ms());
            let sel = if pl.selected.is_empty() {
                String::new()
            } else {
                format!(
                    "{} sel {} / ",
                    pl.selected.len(),
                    format_duration(std::time::Duration::from_millis(pl.selected_duration_ms()))
                )
            };
            let adding = if app.adding() { "adding… " } else { "" };
            let totals = format!("{} tracks {}", pl.len(), format_duration(total));
            let gap = ui.spacing().item_spacing.x;
            let fit = footer_fit(adding, &sel, &totals, dl.as_deref(), avail, gap, width);
            let info = ui.add(
                egui::Label::new(RichText::new(fit.info).monospace().color(theme.text_dim))
                    .truncate()
                    // egui's tooltip would show only the shortened text.
                    .show_tooltip_when_elided(false),
            );
            if let Some(full) = fit.full {
                info.on_hover_text(full);
            }
            if let Some(s) = dl.filter(|_| fit.dl) {
                let l = ui.add(
                    egui::Label::new(RichText::new(s).monospace().color(theme.accent))
                        .sense(Sense::click()),
                );
                if l.on_hover_text("Downloads").clicked() {
                    open_jobs = true;
                }
            }
        });
        if open_jobs {
            app.open_jobs();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn row_muted_from_cached_state_only() {
        let t = |meta| Track {
            path: "/nonexistent/khz/x.mp3".into(),
            meta,
            ..Default::default()
        };
        let none = HashSet::new();
        assert!(row_muted(&t(Meta::Missing), &none));
        assert!(!row_muted(&t(Meta::Unread), &none));
        let failed: HashSet<PathBuf> = [PathBuf::from("/nonexistent/khz/x.mp3")].into();
        assert!(row_muted(&t(Meta::Unread), &failed));
    }

    #[test]
    fn drop_gap_at_rows_and_below_last() {
        // Row 2 of 3 spans 34..51, list clip ends at 100.
        let clip = Rect::from_min_max(pos2(10.0, 0.0), pos2(200.0, 100.0));
        let row = |top: f32| Rect::from_min_max(pos2(10.0, top), pos2(200.0, top + 17.0));
        let at = |x: f32, y: f32, i: usize, top: f32| drop_gap_at(pos2(x, y), i, 3, row(top), clip);
        assert_eq!(at(50.0, 36.0, 2, 34.0), Some(2));
        assert_eq!(at(50.0, 45.0, 2, 34.0), Some(3));
        assert_eq!(at(50.0, 80.0, 2, 34.0), Some(3));
        assert_eq!(at(50.0, 80.0, 1, 17.0), None);
        assert_eq!(at(50.0, 101.0, 2, 34.0), None);
        // Row 5 spans 90..107, partly below the clip bottom (100): its hidden part takes no drop.
        assert_eq!(at(50.0, 95.0, 5, 90.0), Some(5));
        assert_eq!(at(50.0, 103.0, 5, 90.0), None);
        // Pointer left of the list: not a drop target.
        assert_eq!(at(5.0, 36.0, 2, 34.0), None);
    }

    #[test]
    fn menu_row_hits_unchanged_row() {
        let t = |p: &str| Track {
            path: p.into(),
            ..Default::default()
        };
        let tracks = [t("/m/a.mp3"), t("/m/b.mp3")];
        let target = MenuTarget {
            row: 1,
            path: "/m/b.mp3".into(),
        };
        assert_eq!(menu_row(&target, &tracks), Some(1));
        // The row moved: the old index now holds another file.
        let moved = [t("/m/a.mp3"), t("/m/c.mp3"), t("/m/b.mp3")];
        assert_eq!(menu_row(&target, &moved), None);
        // The row is gone.
        assert_eq!(menu_row(&target, &tracks[..1]), None);
    }

    #[test]
    fn menu_target_does_not_follow_a_moved_row() {
        let t = |p: &str| Track {
            path: p.into(),
            ..Default::default()
        };
        let target = MenuTarget {
            row: 1,
            path: "/m/b.mp3".into(),
        };
        assert_eq!(
            menu_row(&target, &[t("/m/a.mp3"), t("/m/b.mp3"), t("/m/c.mp3")]),
            Some(1)
        );
        // Row 0 removed: b is row 0 now, row 1 is c.
        assert_eq!(menu_row(&target, &[t("/m/b.mp3"), t("/m/c.mp3")]), None);
        // Sorted: c is row 1.
        assert_eq!(
            menu_row(&target, &[t("/m/a.mp3"), t("/m/c.mp3"), t("/m/b.mp3")]),
            None
        );
        // Shrunk below the row.
        assert_eq!(menu_row(&target, &[t("/m/a.mp3")]), None);
        // Duplicate path: target {1, a}, row 0 removed leaves [a, b]; row 1 is b.
        let dup = MenuTarget {
            row: 1,
            path: "/m/a.mp3".into(),
        };
        assert_eq!(
            menu_row(&dup, &[t("/m/a.mp3"), t("/m/a.mp3"), t("/m/b.mp3")]),
            Some(1)
        );
        assert_eq!(menu_row(&dup, &[t("/m/a.mp3"), t("/m/b.mp3")]), None);
    }

    #[test]
    fn row_ids_follow_list_and_row_not_screen_position() {
        let l = list_id(Some(7), 0);
        assert_eq!(row_id(l, 5), row_id(l, 5));
        assert_ne!(row_id(l, 5), row_id(l, 6));
        assert_eq!(list_id(Some(7), 0), list_id(Some(7), 3));
        assert_ne!(list_id(Some(7), 0), list_id(Some(8), 0));
    }

    #[test]
    fn drop_outside_list_moves_nothing() {
        let clip = Rect::from_min_max(pos2(0.0, 17.0), pos2(200.0, 100.0));
        let row = |top: f32| Rect::from_min_max(pos2(0.0, top), pos2(200.0, top + 17.0));
        assert_eq!(drop_gap_at(pos2(250.0, 45.0), 2, 3, row(34.0), clip), None);
        assert_eq!(drop_gap_at(pos2(-5.0, 45.0), 2, 3, row(34.0), clip), None);
        // Row 0 scrolled above the clip.
        assert_eq!(drop_gap_at(pos2(100.0, 10.0), 0, 3, row(0.0), clip), None);
        assert_eq!(
            drop_gap_at(pos2(100.0, 45.0), 2, 3, row(34.0), clip),
            Some(3)
        );
    }

    #[test]
    fn take_scroll_drops_request_on_empty_list() {
        let mut slot = Some((3, ScrollMode::Third));
        assert_eq!(take_scroll(&mut slot, 0), None);
        assert_eq!(slot, None);
        let mut slot = Some((3, ScrollMode::Third));
        assert_eq!(take_scroll(&mut slot, 10), Some((3, ScrollMode::Third)));
        assert_eq!(slot, None);
        let mut slot = Some((10, ScrollMode::Nearest));
        assert_eq!(take_scroll(&mut slot, 10), None);
        assert_eq!(slot, None);
    }

    #[test]
    fn scroll_target_only_when_out_of_view() {
        for h in [17.0, 34.0] {
            // View shows rows 10..20.
            let view = (10.0 * h, 10.0 * h);
            let third = |row, view| scroll_target(row, view, h, ScrollMode::Third);
            assert_eq!(third(10, view), None);
            assert_eq!(third(19, view), None);
            // Below or above the view: row lands a third of the way down.
            assert_eq!(third(20, view), Some(20.0 * h - 10.0 * h / 3.0));
            assert_eq!(third(9, view), Some(9.0 * h - 10.0 * h / 3.0));
            // Partly hidden counts as out of view, at either edge.
            assert!(third(10, (10.0 * h + 1.0, 10.0 * h)).is_some());
            assert!(third(19, (10.0 * h, 10.0 * h - 1.0)).is_some());
            // Near the top the offset clamps to 0.
            assert_eq!(third(1, (500.0, 10.0 * h)), Some(0.0));
            // No view stored yet (NaN offset): always scroll.
            assert!(third(0, (f32::NAN, 10.0 * h)).is_some());
        }
    }

    #[test]
    fn scroll_target_nearest_aligns_edge() {
        for h in [17.0, 34.0] {
            let view = (10.0 * h, 10.0 * h);
            let nearest = |row, view| scroll_target(row, view, h, ScrollMode::Nearest);
            assert_eq!(nearest(10, view), None);
            assert_eq!(nearest(19, view), None);
            assert_eq!(nearest(20, view), Some(20.0 * h + h - 10.0 * h));
            assert_eq!(nearest(9, view), Some(9.0 * h));
            assert_eq!(nearest(0, (f32::NAN, 10.0 * h)), Some(0.0));
        }
    }

    #[test]
    fn row_metrics_follow_the_text_size() {
        for (size, height) in [(9.0, 13.0), (12.0, 17.0), (24.0, 34.0)] {
            assert_eq!(RowMetrics::new(size).height, height, "{size}");
        }
        assert_eq!(RowMetrics::new(12.0).num_width(999), 34.5);
        assert_eq!(RowMetrics::new(12.0).num_width(1000), 42.0);
        assert_eq!(RowMetrics::new(24.0).num_width(1000), 84.0);
    }

    #[test]
    fn rescaled_offset_keeps_the_row() {
        let at = |top, from, to, anchor| rescaled_offset((top, 170.0), from, to, anchor, 100);
        // 17 to 34: rows 10..20 are in view; first, middle, last.
        assert_eq!(at(170.0, 17.0, 34.0, Some(10)), 340.0);
        assert_eq!(at(170.0, 17.0, 34.0, Some(15)), 433.5);
        assert_eq!(at(170.0, 17.0, 34.0, Some(19)), 510.0);
        // 34 to 13: rows 10..15.
        assert_eq!(at(340.0, 34.0, 13.0, Some(10)), 119.5);
        assert_eq!(at(340.0, 34.0, 13.0, Some(12)), 77.5);
        assert_eq!(at(340.0, 34.0, 13.0, Some(14)), 35.5);
        // 17 to 13: rows 10..20.
        assert_eq!(at(170.0, 17.0, 13.0, Some(10)), 128.0);
        assert_eq!(at(170.0, 17.0, 13.0, Some(15)), 108.0);
        assert_eq!(at(170.0, 17.0, 13.0, Some(19)), 92.0);
        // There and back with a middle anchor.
        let there = at(170.0, 17.0, 34.0, Some(15));
        assert_eq!(at(there, 34.0, 17.0, Some(15)), 170.0);
        // No anchor: the top row stays on top.
        assert_eq!(at(170.0, 17.0, 34.0, None), 340.0);
        assert_eq!(at(340.0, 34.0, 13.0, None), 130.0);
        // At the end of the list no empty space is left below the last row.
        assert_eq!(at(1530.0, 17.0, 13.0, None), 1130.0);
        assert_eq!(at(1530.0, 17.0, 13.0, Some(99)), 1130.0);
        // 20 rows of 13 overflow the view by 90; 10 rows fit it.
        assert_eq!(rescaled_offset((170.0, 170.0), 17.0, 13.0, None, 20), 90.0);
        assert_eq!(rescaled_offset((170.0, 170.0), 17.0, 13.0, None, 10), 0.0);
    }

    #[test]
    fn footer_fit_drops_in_order() {
        let width = |s: &str| s.chars().count() as f32;
        let fit = |adding, sel, dl, avail: usize| {
            footer_fit(adding, sel, "9 tracks 1:00", dl, avail as f32, 3.0, width)
        };
        let shows = |info: &str, dl, full: Option<&str>| FooterFit {
            info: info.into(),
            dl,
            full: full.map(Into::into),
        };
        let sel = "2 sel 0:10 / ";
        let line = "2 sel 0:10 / 9 tracks 1:00";
        let n = line.len();
        let full = "DL 1  2 sel 0:10 / 9 tracks 1:00";
        let dl = Some("DL 1");
        // Everything, down to an exact fit of line, gap and label.
        assert_eq!(fit("", sel, dl, n + 7), shows(line, true, None));
        assert_eq!(fit("", sel, dl, n + 6), shows(line, false, Some(full)));
        // The label goes first; the selection stays while the line fits.
        assert_eq!(fit("", sel, dl, n), shows(line, false, Some(full)));
        // Then the selection; the label does not come back into its room.
        assert_eq!(
            fit("", sel, dl, n - 1),
            shows("9 tracks 1:00", false, Some(full))
        );
        // Totals alone, fitting or to be elided.
        for avail in [13, 12] {
            assert_eq!(
                fit("", sel, dl, avail),
                shows("9 tracks 1:00", false, Some(full))
            );
        }
        // No download.
        assert_eq!(fit("", sel, None, n), shows(line, false, None));
        assert_eq!(
            fit("", sel, None, n - 1),
            shows("9 tracks 1:00", false, Some(line))
        );
        // No selection.
        assert_eq!(fit("", "", dl, 20), shows("9 tracks 1:00", true, None));
        assert_eq!(
            fit("", "", dl, 19),
            shows("9 tracks 1:00", false, Some("DL 1  9 tracks 1:00"))
        );
        assert_eq!(fit("", "", None, 13), shows("9 tracks 1:00", false, None));
        assert_eq!(
            fit("", "", None, 12),
            shows("9 tracks 1:00", false, Some("9 tracks 1:00"))
        );
        // `adding` stays in front at every step.
        let line = "adding… 2 sel 0:10 / 9 tracks 1:00";
        let full = "DL 1  adding… 2 sel 0:10 / 9 tracks 1:00";
        let n = line.chars().count();
        assert_eq!(fit("adding… ", sel, dl, n + 7), shows(line, true, None));
        assert_eq!(
            fit("adding… ", sel, dl, n + 6),
            shows(line, false, Some(full))
        );
        assert_eq!(
            fit("adding… ", sel, dl, n - 1),
            shows("adding… 9 tracks 1:00", false, Some(full))
        );
    }

    /// `frames` frames of one playlist panel of `size` points; the last one's output.
    fn frames(app: &mut App, ctx: &egui::Context, size: egui::Vec2, n: usize) -> egui::FullOutput {
        let frame = |app: &mut App| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)),
                ..Default::default()
            };
            ctx.run_ui(input, |ui| show(app, ui))
        };
        for _ in 1..n {
            frame(app).drop_without_applying_deltas();
        }
        frame(app)
    }

    /// The painted texts of one playlist panel `width` points wide, with their rects, and
    /// the horizontal button padding at text size 12.
    fn painted(app: &mut App, width: f32) -> (Vec<(String, Rect)>, f32) {
        let ctx = egui::Context::default();
        app.theme.apply(&ctx);
        let out = frames(app, &ctx, vec2(width, 330.0), 3);
        let texts = crate::ui::painted_texts(&out);
        out.drop_without_applying_deltas();
        (texts, ctx.global_style().spacing.button_padding.x)
    }

    fn rect_of(texts: &[(String, Rect)], name: &str) -> Rect {
        texts
            .iter()
            .find(|(t, _)| t == name)
            .unwrap_or_else(|| panic!("{name} is not painted: {texts:?}"))
            .1
    }

    #[test]
    fn tabs_and_footer_follow_the_size() {
        let (mut app, _ports) = App::for_test(crate::config::Config::default(), None);
        app.playlists = vec![Playlist::new("Default")];
        app.active = 0;
        let ctx = egui::Context::default();
        app.theme.apply(&ctx);
        let before = ctx.global_style();
        let at = |app: &mut App, size| {
            app.update_cfg(|c| c.playlist_text_size = size);
            let out = frames(app, &ctx, vec2(560.0, 400.0), 3);
            let texts = crate::ui::painted_texts(&out);
            out.drop_without_applying_deltas();
            ["Default", "+", "ADD", "0 tracks 0:00"].map(|n| rect_of(&texts, n).height())
        };
        let small = at(&mut app, 12.0);
        let large = at(&mut app, 24.0);
        for (s, l) in small.iter().zip(large) {
            assert!((l - 2.0 * s).abs() <= 1.0, "{small:?} {large:?}");
        }
        assert!(ctx.global_style() == before, "the window's style changed");
        ctx.run_ui(Default::default(), |ui| {
            let was = ui.style().clone();
            scale_style(ui, 1.0);
            assert!(*ui.style() == was);
        })
        .drop_without_applying_deltas();
    }

    #[test]
    fn active_tab_stays_in_view() {
        let (mut app, _ports) = App::for_test(crate::config::Config::default(), None);
        app.playlists = (0..12)
            .map(|i| Playlist::new(format!("list {i:02}")))
            .collect();
        app.active = 5;
        let ctx = egui::Context::default();
        app.theme.apply(&ctx);
        let size = vec2(560.0, 400.0);
        let panel = Rect::from_min_size(egui::Pos2::ZERO, size).shrink(4.0);
        for text_size in [12.0, 24.0] {
            app.update_cfg(|c| c.playlist_text_size = text_size);
            let out = frames(&mut app, &ctx, size, 60);
            let tab = rect_of(&crate::ui::painted_texts(&out), "list 05");
            out.drop_without_applying_deltas();
            assert!(panel.contains_rect(tab), "size {text_size}: {tab:?}");
        }
    }

    #[test]
    fn empty_hint_fits() {
        let (mut app, _ports) = App::for_test(crate::config::Config::default(), None);
        app.playlists = vec![Playlist::new("Default")];
        app.active = 0;
        let ctx = egui::Context::default();
        app.theme.apply(&ctx);
        for size in [12.0, 24.0] {
            app.update_cfg(|c| c.playlist_text_size = size);
            let out = frames(&mut app, &ctx, vec2(560.0, 330.0), 3);
            let texts = crate::ui::painted_texts(&out);
            let fill = app.theme.bg_darker;
            let list = out
                .shapes
                .iter()
                .filter_map(|c| match &c.shape {
                    egui::Shape::Rect(r) if r.fill == fill => Some(r.rect),
                    _ => None,
                })
                .max_by(|a, b| a.area().total_cmp(&b.area()))
                .expect("the list background is painted");
            out.drop_without_applying_deltas();
            let hint = texts
                .iter()
                .find(|(t, _)| t.starts_with("Empty"))
                .expect("the hint is painted")
                .1;
            assert!(
                list.contains_rect(hint),
                "size {size}: {hint:?} in {list:?}"
            );
            if size == 12.0 {
                assert!(hint.height() < 16.0, "more than one line: {hint:?}");
                assert!(
                    (hint.center() - list.center()).length() <= 2.0,
                    "{hint:?} in {list:?}"
                );
            }
        }
    }

    #[test]
    fn five_rows_at_minimum_height() {
        assert_eq!(min_height(9.0), 200.0);
        assert_eq!(min_height(12.0), 200.0);
        assert_eq!(min_height(24.0), 312.0);
        let (mut app, _ports) = App::for_test(crate::config::Config::default(), None);
        app.playlists = vec![Playlist::new("Default")];
        app.active = 0;
        app.playlists[0].tracks = (0..30)
            .map(|i| Track {
                path: format!("/nonexistent/khz/{i}.mp3").into(),
                ..Default::default()
            })
            .collect();
        let ctx = egui::Context::default();
        app.theme.apply(&ctx);
        for size in 9..=24 {
            let size = size as f32;
            app.update_cfg(|c| c.playlist_text_size = size);
            // Less the border of the panel around it.
            let height = min_height(size) - 2.0;
            let out = frames(&mut app, &ctx, vec2(560.0, height), 3);
            let texts = crate::ui::painted_texts(&out);
            out.drop_without_applying_deltas();
            let view_id = list_id(app.playlists[0].id, 0).with("view");
            let (_, list_h, row_h) = ctx
                .data(|d| d.get_temp::<(f32, f32, f32)>(view_id))
                .expect("the list was shown");
            assert!(list_h >= 5.0 * row_h, "size {size}: {list_h} < 5 x {row_h}");
            for n in 1..=5 {
                rect_of(&texts, &format!("{n}."));
            }
        }
    }

    #[test]
    fn footer_text_stays_right_of_the_menus() {
        const MENUS: [&str; 5] = ["ADD", "REM", "SEL", "MISC", "LIST"];
        let mut cfg = crate::config::Config::default();
        cfg.download.folder = Some(crate::config::test_dir("footer-dl"));
        let (mut app, _ports) = App::for_test(cfg, None);
        let pl = &mut app.playlists[app.active];
        pl.tracks = (0..1000)
            .map(|i| Track {
                path: format!("/nonexistent/khz/{i}.mp3").into(),
                duration_ms: Some(3_600_000),
                ..Default::default()
            })
            .collect();
        pl.select_all();
        app.start_download("https://e/x", false);
        assert_eq!(app.download_label().as_deref(), Some("DL 1"));
        let sizes = [9.0, 12.0, 18.0, 24.0];
        let widths = [560.0, 400.0, 300.0, 200.0, 120.0];
        for (size, width) in sizes.into_iter().flat_map(|s| widths.map(|w| (s, w))) {
            app.update_cfg(|c| c.playlist_text_size = size);
            let (texts, pad) = painted(&mut app, width);
            let pad = pad * size / PLAYLIST_TEXT_DEFAULT;
            let find = |name: &str| texts.iter().find(|(t, _)| t == name).map(|(_, r)| *r);
            let row_y = find("ADD").expect("ADD is painted").center().y;
            // A LIST button outside the window leaves no room for any footer text.
            let limit = find("LIST").map_or(f32::INFINITY, |r| r.right() + pad);
            let row: Vec<_> = texts
                .iter()
                .filter(|(t, r)| (r.center().y - row_y).abs() <= 6.0 && !MENUS.contains(&&**t))
                .collect();
            for (t, r) in &row {
                assert!(
                    r.left() >= limit && r.right() <= width,
                    "size {size}, width {width}: {t:?} at {r:?} leaves {limit}..{width}"
                );
            }
            if width == 560.0 {
                for menu in MENUS {
                    let r = find(menu).expect(menu);
                    assert!(r.right() <= width, "size {size}: {menu} at {r:?}");
                }
                assert!(row.iter().any(|(t, _)| t.contains("tracks")), "{row:?}");
            }
        }
    }
}
