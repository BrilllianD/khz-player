//! Playlist editor: tabs, track list, ADD/REM/SEL/MISC/LIST menus.

use std::collections::HashSet;
use std::path::PathBuf;

use egui::{
    Align, Align2, Color32, FontId, Layout, Rect, Response, RichText, Sense, TextStyle,
    TextWrapMode, Ui, Vec2, WidgetText, pos2, vec2,
};

use super::dialog_frame::scale_style;
use super::row_motion::{self, Fade, View};
use super::widgets;
use crate::app::{App, Confirm, PromptKind, ScrollMode};
use crate::audio::PlayerState;
use crate::config::PLAYLIST_TEXT_DEFAULT;
use crate::dialog::Purpose;
use crate::library::{Meta, Track, format_duration};
use crate::playlist::{ClickMods, Playlist, SortKey};
use crate::shortcuts::{Action, hint, key_of};
use crate::theme::{RowState, Theme};
use crate::ui::key_menu::{entry, menu_button};

/// Repaint delay while something in the list moves.
const FRAME: std::time::Duration = std::time::Duration::from_millis(16);
/// How much larger the cursor row is painted after a key moved the cursor.
const LENS_SCALE: f32 = 1.25;
/// Seconds the row stays that large after the last move.
const LENS_HOLD: f64 = 0.4;
/// Points per second a list scrolls while a dragged row is held at its edge.
const EDGE_SPEED: f32 = 170.0;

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
        // One more character than the digits: the dot.
        (format!("{n}").len() + 1) as f32 * self.num_char + self.font
    }

    /// Width of the bar at the left edge of the current row.
    fn bar_width(&self) -> f32 {
        self.font * 0.25
    }

    /// Side of the square the current row's play mark fills.
    fn mark_side(&self) -> f32 {
        self.font * 0.55
    }
}

/// The mark of the current row in `rect`: a triangle playing, two bars paused, a square stopped.
/// Painted shapes, not glyphs, whose width would depend on the font.
fn play_mark(p: &egui::Painter, rect: Rect, state: PlayerState, color: Color32) {
    match state {
        PlayerState::Playing => {
            let points = vec![rect.left_top(), rect.right_center(), rect.left_bottom()];
            p.add(egui::Shape::convex_polygon(
                points,
                color,
                egui::Stroke::NONE,
            ));
        }
        PlayerState::Paused => {
            let bar = vec2(rect.width() / 3.0, rect.height());
            p.rect_filled(Rect::from_min_size(rect.min, bar), 0.0, color);
            let right = pos2(rect.right() - bar.x, rect.top());
            p.rect_filled(Rect::from_min_size(right, bar), 0.0, color);
        }
        PlayerState::Stopped => {
            p.rect_filled(rect, 0.0, color);
        }
    }
}

/// Content of a menu opened from the playlist: scaled, and scrolling when higher than the window.
pub(crate) fn scaled_menu<R>(ui: &mut Ui, k: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    scale_style(ui, k);
    if k <= 1.0 {
        return add(ui);
    }
    // The menu's frame takes 4 points on each side.
    let room = ui.ctx().content_rect().size() - Vec2::splat(8.0);
    // Without the minimum the area keeps the height the popup had in its first frame.
    let mut area = egui::ScrollArea::vertical()
        .max_height(room.y)
        .min_scrolled_height(room.y);
    // A menu is measured once, as it opens.
    if ui.is_sizing_pass() {
        // Only now: a menu's layout is justified, so on a later frame its entries would
        // stretch to the whole width.
        ui.set_max_width(room.x);
        // The area remembers its offset from the last opening.
        area = area.vertical_scroll_offset(0.0);
    }
    area.show(ui, add).inner
}

/// `on_hover_text` with the text scaled.
fn scaled_hover(resp: Response, k: f32, text: impl Into<WidgetText>) -> Response {
    let text = text.into();
    resp.on_hover_ui(|ui| {
        scale_style(ui, k);
        let room = ui.ctx().content_rect().width() - 8.0;
        ui.set_max_width(ui.spacing().tooltip_width.min(room));
        ui.add(egui::Label::new(text));
    })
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

/// The footer's menus, left to right.
const MENUS: [&str; 5] = ["ADD", "REM", "SEL", "MISC", "LIST"];
/// What each of `MENUS` holds, shown when the pointer rests on its button.
const MENU_HINTS: [&str; 5] = [
    "Add files, a folder, a download or the whole library",
    "Remove tracks: selected, missing, duplicate or all",
    "Select all or none, or invert the selection",
    "Sort, reverse, randomize",
    "Playlists: new, rename, import, export, delete",
];
/// Gap between the footer's items at text size 12.
const FOOTER_GAP: f32 = 3.0;
/// Gap between the totals and the download label at text size 12.
const DL_GAP: f32 = 10.0;

/// Width of `s` on one line in `style`.
fn text_width(ui: &Ui, s: &str, style: TextStyle) -> f32 {
    let text = match style {
        TextStyle::Monospace => RichText::new(s).monospace(),
        _ => RichText::new(s),
    };
    WidgetText::from(text)
        .into_galley(ui, Some(TextWrapMode::Extend), f32::INFINITY, style)
        .size()
        .x
}

/// What the menus take from the footer's first row, each with the gap after it.
fn menus_width(ui: &Ui, gap: f32) -> f32 {
    // A button's frame takes its padding in whole points.
    let pad = 2.0 * ui.spacing().button_padding.x.round();
    MENUS
        .iter()
        .map(|name| text_width(ui, name, TextStyle::Button) + pad + gap)
        .sum()
}

/// Widest footer line `pl` can show: every track selected, the totals, and the download label
/// `dl` with its gap. The selection, the "adding…" note and the progress are not looked at.
fn footer_need(ui: &Ui, pl: &Playlist, k: f32, dl: Option<&str>) -> f32 {
    let width = |s: &str| text_width(ui, s, TextStyle::Monospace);
    let (n, total) = (pl.len(), pl.total_duration_ms());
    let total = format_duration(std::time::Duration::from_millis(total));
    let tracks = widgets::tracks(n);
    let line = if n == 0 {
        format!("{tracks} {total}")
    } else {
        format!("{n} sel {total} / {tracks} {total}")
    };
    let dl = dl.map_or(0.0, |d| DL_GAP * k + width(d).max(width("DL 100% +99")));
    width(&line) + dl
}

/// Rows of the footer: 2 above size 12 when `need`, the widest line this list can show, is wider
/// than `room`, the space right of the menus.
fn footer_rows(k: f32, need: f32, room: f32) -> usize {
    if k > 1.0 && need > room { 2 } else { 1 }
}

/// What a click on one row is, once modifiers and the time of the last Ctrl or Shift
/// click are taken into account.
pub(super) enum RowClick {
    Single(ClickMods),
    Double,
}

/// Decides single or double click for one row. A click with Ctrl or Shift is a single
/// click, and its time is kept so that a fast plain click after it is plain too; egui
/// counts a double click by time and distance alone.
pub(super) fn row_click(resp: &Response) -> Option<RowClick> {
    if !resp.clicked() {
        return None;
    }
    let (end_mods, time, released_modified, released_mods) = resp.ctx.input(|i| {
        let mut released_modified = false;
        let mut released_mods = None;
        for e in &i.events {
            if let egui::Event::PointerButton {
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers,
                ..
            } = e
            {
                released_modified |= modifiers.ctrl || modifiers.shift;
                released_mods = Some(*modifiers);
            }
        }
        (i.modifiers, i.time, released_modified, released_mods)
    });
    let modified = end_mods.ctrl || end_mods.shift || released_modified;
    let mods = released_mods.unwrap_or(end_mods);
    let id = egui::Id::new("row-modified-click");
    if modified {
        resp.ctx.data_mut(|d| d.insert_temp(id, time));
    }
    let delay = resp.ctx.options(|o| o.input_options.max_double_click_delay);
    let recent = resp
        .ctx
        .data(|d| d.get_temp::<f64>(id))
        .is_some_and(|t| time - t < delay);
    if resp.double_clicked() && !modified && !recent {
        Some(RowClick::Double)
    } else {
        Some(RowClick::Single(ClickMods {
            ctrl: mods.ctrl,
            shift: mods.shift,
        }))
    }
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let theme = app.theme.clone();
    let full = ui.max_rect().shrink2(vec2(8.0, 4.0));
    ui.scope_builder(egui::UiBuilder::new().max_rect(full), |ui| {
        let k = app.cfg.playlist_text_size / PLAYLIST_TEXT_DEFAULT;
        scale_style(ui, k);
        tabs(app, ui);
        let dl = app.download_label();
        let need = footer_need(ui, &app.playlists[app.active], k, dl.as_deref());
        let room = ui.available_width() - menus_width(ui, FOOTER_GAP * k);
        let mut rows_of_footer = footer_rows(k, need, room);
        // A gap of 3 and a row of 18.
        let second_h = 21.0 * k;
        // In a window lower than the text needs, a second row would push the footer out.
        if ui.available_height() - (24.0 * k + second_h) < 40.0 {
            rows_of_footer = 1;
        }
        let footer_h = 24.0 * k + if rows_of_footer == 2 { second_h } else { 0.0 };
        let list_h = (ui.available_height() - footer_h).max(40.0);
        let list_rect = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), list_h));
        ui.painter().rect_filled(list_rect, 0.0, theme.bg_darker);
        ui.scope_builder(egui::UiBuilder::new().max_rect(list_rect), |ui| {
            rows(app, ui);
        });
        ui.advance_cursor_after_rect(list_rect);
        footer(app, ui, rows_of_footer);
    });
}

fn tabs(app: &mut App, ui: &mut Ui) {
    let theme = app.theme.clone();
    let mut switch = None;
    let mut action: Option<PromptKind> = None;
    let mut delete = None;
    let mut jump = false;
    let search = crate::ui::icons(app.nerd_font).search;
    let size = app.cfg.playlist_text_size;
    let k = size / PLAYLIST_TEXT_DEFAULT;
    let size_id = egui::Id::new("pl-tabs-size");
    // The size and the list the tabs last scrolled to: a new size or another list
    // brings the active tab into view.
    let follow_to = (size, list_id(&app.playlists[app.active]));
    let follow = ui.ctx().data(|d| d.get_temp::<(f32, egui::Id)>(size_id)) != Some(follow_to);
    ui.ctx().data_mut(|d| d.insert_temp(size_id, follow_to));
    // The button is laid out first, so the tabs scroll in what is left of it.
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0 * k;
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let button = ui.button(RichText::new(search).monospace());
            jump = scaled_hover(button, k, hint("Jump to file", Action::Jump)).clicked();
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                egui::ScrollArea::horizontal()
                    .id_salt("pl-tabs")
                    .max_height(22.0 * k)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 2.0 * k;
                            for (i, p) in app.playlists.iter().enumerate() {
                                let playing =
                                    i == app.playing_list && app.state != PlayerState::Stopped;
                                let text = if playing {
                                    RichText::new(format!("▸ {}", p.name))
                                } else {
                                    RichText::new(&p.name)
                                };
                                let resp = widgets::steady_selectable(
                                    ui,
                                    i == app.active,
                                    text.monospace(),
                                );
                                if follow && i == app.active {
                                    resp.scroll_to_me(None);
                                }
                                if resp.clicked() {
                                    switch = Some(i);
                                }
                                if resp.double_clicked() {
                                    action = Some(PromptKind::RenamePlaylist(i));
                                }
                                resp.context_menu(|ui| {
                                    scaled_menu(ui, k, |ui| {
                                        if ui.button("Rename…").clicked() {
                                            action = Some(PromptKind::RenamePlaylist(i));
                                            ui.close();
                                        }
                                        if ui.button("Delete").clicked() {
                                            delete = Some(i);
                                            ui.close();
                                        }
                                    });
                                });
                            }
                            // Not `RichText::color`, which would also paint the hovered "+" in the
                            // accent.
                            ui.visuals_mut().widgets.inactive.fg_stroke.color =
                                Theme::readable(theme.accent, theme.panel, Theme::MARK_CONTRAST);
                            let new = ui.button(RichText::new("+").monospace());
                            if scaled_hover(new, k, "New playlist").clicked() {
                                action = Some(PromptKind::NewPlaylist);
                            }
                        });
                    });
            });
        });
    });
    if let Some(i) = switch {
        app.active = i;
        app.mark_cfg();
    }
    if let Some(i) = delete {
        app.request_confirm(Confirm::DeletePlaylist(i));
    }
    if jump {
        app.open_jump();
    }
    if let Some(kind) = action {
        let text = match &kind {
            PromptKind::RenamePlaylist(i) => app.playlists[*i].name.clone(),
            _ => String::new(),
        };
        app.open_prompt(kind, text);
    }
}

/// egui id root of one playlist's list state, from the key that names that list on screen.
fn list_id(pl: &Playlist) -> egui::Id {
    egui::Id::new(("pl-view", pl.view_key))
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

/// What one painted row shows.
struct RowView<'a> {
    /// The number before the name, from 1.
    number: usize,
    track: &'a Track,
    state: RowState,
    cursor: bool,
    /// The file is missing or failed.
    muted: bool,
    /// Place in the queue, from 0.
    queue: Option<usize>,
    /// The row has the keyboard.
    focused: bool,
}

/// Paints one row into `rect`; `num_w` is the width of the number column. True when the title
/// was cut.
fn paint_row(
    p: &egui::Painter,
    rect: Rect,
    theme: &Theme,
    m: RowMetrics,
    num_w: f32,
    player: PlayerState,
    row: &RowView,
) -> bool {
    let font = FontId::monospace(m.font);
    let current = row.state.current;
    let ground = widgets::row_ground(p, rect, theme.bg_darker, theme, row.state);
    let mark = |color| Theme::readable(color, ground, Theme::MARK_CONTRAST);
    if current {
        let bar = vec2(m.bar_width(), m.height);
        let bar = Rect::from_min_size(rect.min, bar);
        p.rect_filled(bar, 0.0, mark(theme.accent));
    }
    if row.cursor {
        p.rect_stroke(
            rect,
            0.0,
            egui::Stroke::new(1.0, mark(theme.text_dim)),
            egui::StrokeKind::Inside,
        );
    }
    // A missing or failed file is greyed even when it is the current one.
    let (color, floor) = if row.muted {
        (theme.muted, Theme::MARK_CONTRAST)
    } else if current {
        (theme.text_bright, Theme::TEXT_CONTRAST)
    } else {
        (theme.text, Theme::TEXT_CONTRAST)
    };
    let color = Theme::readable(color, ground, floor);
    let painter = p.with_clip_rect(rect);
    // Where the number ends; the current row has its mark there instead.
    let num_end = pos2(rect.left() + num_w - m.font / 2.0, rect.center().y);
    if current {
        let side = m.mark_side();
        let center = num_end - vec2(side / 2.0, 0.0);
        let square = Rect::from_center_size(center, Vec2::splat(side));
        play_mark(&painter, square, player, mark(theme.accent));
    } else {
        painter.text(
            num_end,
            Align2::RIGHT_CENTER,
            format!("{}.", row.number),
            font.clone(),
            mark(theme.text_dim),
        );
    }
    let dur = row
        .track
        .duration()
        .map(format_duration)
        .unwrap_or_default();
    let dur_rect = painter.text(
        pos2(rect.right() - 6.0, rect.center().y),
        Align2::RIGHT_CENTER,
        &dur,
        font.clone(),
        color,
    );
    let mut name_right = dur_rect.left();
    if let Some(k) = row.queue {
        let q_rect = painter.text(
            pos2(dur_rect.left() - 8.0, rect.center().y),
            Align2::RIGHT_CENTER,
            format!("[{}]", k + 1),
            font.clone(),
            mark(theme.accent),
        );
        name_right = q_rect.left();
    }
    let name_clip = Rect::from_min_max(
        pos2(rect.left() + num_w, rect.top()),
        pos2(name_right - 8.0, rect.bottom()),
    );
    let cut = widgets::elided(
        &painter.with_clip_rect(name_clip),
        pos2(name_clip.left(), rect.center().y),
        name_clip.width(),
        &row.track.display_name(),
        font,
        color,
    );
    if row.focused {
        widgets::focus_ring(&painter, rect, &[ground], theme);
    }
    cut
}

/// Paints the ghosts of `fade` into the list content that starts at height `origin`.
#[expect(clippy::too_many_arguments)]
fn paint_ghosts(
    p: &egui::Painter,
    (x, origin): (egui::Rangef, f32),
    (fade, left): (&Fade, f32),
    theme: &Theme,
    m: RowMetrics,
    num_w: f32,
    player: PlayerState,
    failed: &HashSet<PathBuf>,
) {
    for (ghost, y, height) in fade.ghosts(left) {
        let y = origin + y;
        let rect = Rect::from_x_y_ranges(x, y..=y + m.height);
        // The text keeps its size; the closing row cuts it off.
        let mut p = p.with_clip_rect(Rect::from_x_y_ranges(x, y..=y + height));
        p.multiply_opacity(left);
        let row = RowView {
            number: ghost.old + 1,
            track: &ghost.track,
            state: RowState {
                selected: true,
                hovered: false,
                current: false,
                odd: ghost.old % 2 == 1,
            },
            cursor: false,
            muted: row_muted(&ghost.track, failed),
            queue: ghost.queue,
            focused: false,
        };
        paint_row(&p, rect, theme, m, num_w, player, &row);
    }
}

fn rows(app: &mut App, ui: &mut Ui) {
    let theme = app.theme.clone();
    let m = RowMetrics::new(app.cfg.playlist_text_size);
    let k = m.font / PLAYLIST_TEXT_DEFAULT;
    app.ui.playlist_page_rows = ((ui.available_height() / m.height).floor() as usize).max(1);
    let active = app.active;
    let is_playing_list = active == app.playing_list && app.now.is_some();
    let n = app.playlists[active].len();
    let list = list_id(&app.playlists[active]);
    // The row whose menu the keyboard asked for. It is found here and not at the key press,
    // so every key of the frame has moved the cursor.
    let keyed = if app.ui.playlist_focus && app.ui.key_menu.take_ask() {
        app.playlists[active].target_row()
    } else {
        None
    };
    if let Some(row) = keyed {
        app.ui.scroll_to = Some((row, ScrollMode::Nearest));
    }
    let scroll = take_scroll(&mut app.ui.scroll_to, n);
    // Scroll offset, height and row height of the list as last shown.
    let view_id = list.with("view");
    let shown = ui.ctx().data(|d| d.get_temp::<(f32, f32, f32)>(view_id));
    // The rows of the list as last shown.
    let count_id = list.with("count");
    let was = ui.ctx().data(|d| d.get_temp::<usize>(count_id));
    ui.ctx().data_mut(|d| d.insert_temp(count_id, n));
    let now = ui.input(|i| i.time);
    let due = std::mem::take(&mut app.ui.row_motion.due);
    // Taken out of `app` while painting; put back before the actions, which may end it.
    let mut fade = app.ui.row_motion.fade.take();
    let mut starting = false;
    if !app.cfg.row_effects {
        fade = None;
    } else if due
        && let Some((top, height, row_h)) = shown
        && let Some(removed) = app.last_removed(active)
        // Another edit before this frame leaves rows that were never painted.
        && was == Some(n + removed.rows.len())
    {
        let before = View {
            list,
            top,
            height,
            row_h,
        };
        fade = Fade::new(now, before, ui.available_height(), n, &removed.rows);
        if let Some(f) = &mut fade {
            f.set_queue(|old| removed.queue_place(old));
        }
        starting = fade.is_some();
    }
    let left = fade.as_ref().and_then(|f| {
        let top = if starting || n == 0 {
            f.top()
        } else {
            shown.map_or(0.0, |(top, ..)| top)
        };
        let view = View {
            list,
            top,
            height: ui.available_height(),
            row_h: m.height,
        };
        f.left(now, view)
    });
    if left.is_none() {
        fade = None;
    }
    // The magnified cursor row, kept as `(row, rows, start, pass)`; `lens` is its row and
    // the font size it has now.
    let lens_id = list.with("lens");
    let pass = ui.ctx().cumulative_pass_nr();
    let held = match app.ui.cursor_moved.take() {
        Some(row) => Some((row, n, now)),
        // A list that was not painted in the last pass has lost its lens.
        None => ui
            .ctx()
            .data(|d| d.get_temp::<(usize, usize, f64, u64)>(lens_id))
            .filter(|&(.., last)| last + 1 == pass)
            .map(|(row, rows, start, _)| (row, rows, start)),
    };
    let cursor = app.playlists[active].cursor;
    let pressed = ui.input(|i| i.pointer.any_pressed());
    let lens = held
        .filter(|&(row, rows, _)| {
            app.cfg.row_effects && rows == n && cursor == Some(row) && !pressed
        })
        .and_then(|(row, _, start)| {
            let age = now - start;
            let grown = (LENS_SCALE - 1.0) * row_motion::left(age - LENS_HOLD);
            let size = (m.font * (1.0 + grown)).round();
            (size > m.font.round()).then_some((row, start, age, size))
        });
    match lens {
        Some((row, start, age, _)) => {
            ui.ctx()
                .data_mut(|d| d.insert_temp(lens_id, (row, n, start, pass)));
            // One wake-up ends the pause; only the return is animated.
            let wait = if age < LENS_HOLD {
                std::time::Duration::from_secs_f64(LENS_HOLD - age)
            } else {
                FRAME
            };
            ui.ctx().request_repaint_after(wait);
        }
        None => ui
            .ctx()
            .data_mut(|d| d.remove::<(usize, usize, f64, u64)>(lens_id)),
    }
    let lens = lens.map(|(row, .., size)| (row, size));
    // Ghosts keep the column of the list they left, so their numbers stay whole and in place.
    let removed = app.last_removed(active).map_or(0, |r| r.rows.len());
    let ghost_num_w = m.num_width(n + removed);
    if n == 0 {
        // An empty list: when it is filled again it opens at its top.
        ui.ctx()
            .data_mut(|d| d.insert_temp(list.with("emptied"), true));
        let area = ui.max_rect();
        if let Some(motion) = fade.as_ref().zip(left) {
            paint_ghosts(
                &ui.painter().with_clip_rect(area),
                (area.x_range(), area.top()),
                motion,
                &theme,
                m,
                ghost_num_w,
                app.state,
                &app.failed,
            );
            ui.ctx().request_repaint_after(FRAME);
            app.ui.row_motion.fade = fade;
            return;
        }
        let galley = ui.painter().layout(
            format!(
                "Empty — drop files, press {}, or add from the {}. Keys: {}",
                key_of(Action::AddFiles),
                hint("library", Action::ToggleLibrary),
                key_of(Action::About)
            ),
            FontId::monospace(11.0 * k),
            theme.text_dim,
            area.width() - 16.0,
        );
        let at = Align2::CENTER_CENTER.anchor_size(area.center(), galley.size());
        // A list in a low window is lower than the wrapped hint.
        ui.painter()
            .with_clip_rect(area)
            .galley(at.min, galley, theme.text_dim);
        return;
    }
    let num_w = m.num_width(n);
    let mut clicked: Option<(usize, ClickMods)> = None;
    let mut play: Option<usize> = None;
    let mut remove_ctx = false;
    let mut queue_ctx = false;
    let mut info_ctx: Option<usize> = None;
    let mut copy_ctx: Option<usize> = None;
    let mut folder_ctx: Option<usize> = None;
    // Drag-reorder: set when a row drag starts, cleared on release.
    let drag_id = list.with("drag");
    let mut dragging = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(drag_id))
        .unwrap_or(false);
    // The release can happen where this panel never sees it (outside the
    // window, another tab, panel hidden); a flag with no button held, or with
    // a new press, is left over from such a drag. Escape cancels the drag.
    if dragging
        && ui.input(|i| {
            i.pointer.any_pressed()
                || !(i.pointer.primary_down() || i.pointer.primary_released())
                || i.key_pressed(egui::Key::Escape)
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
        .auto_shrink([false, false])
        // egui's default of 64 points would run the rows over the footer of a low window.
        .min_scrolled_height(0.0);
    let mut view = shown.map(|(top, height, _)| (top, height));
    let mut offset = None;
    // After a text size change the window may take its new height frames later (X11). Until
    // it has, keep `(row, pass)`: the row to show again when the list height changes.
    let keep_id = list.with("keep");
    let mut keep = ui
        .ctx()
        .data(|d| d.get_temp::<(usize, u64)>(keep_id))
        .filter(|&(row, last)| row < n && last + 1 == pass)
        .map(|(row, _)| row);
    let mut rescaled = false;
    if let Some((top, shown_height, old)) = shown {
        let height = ui.available_height();
        let y = if old != m.height {
            rescaled = true;
            let pl = &app.playlists[active];
            keep = keep.or_else(|| {
                [pl.cursor, pl.current].into_iter().flatten().find(|&r| {
                    let seen = (top, shown_height);
                    r < n && scroll_target(r, seen, old, ScrollMode::Nearest).is_none()
                })
            });
            Some(rescaled_offset((top, height), old, m.height, keep, n))
        } else {
            keep.filter(|_| (height - shown_height).abs() > 0.5)
                .and_then(|row| scroll_target(row, (top, height), m.height, ScrollMode::Nearest))
        };
        if let Some(y) = y {
            view = Some((y, height));
            offset = Some(y);
        }
    }
    let emptied = ui
        .ctx()
        .data_mut(|d| d.remove_temp::<bool>(list.with("emptied")))
        .unwrap_or(false);
    if emptied && shown.is_some_and(|(top, ..)| top > 0.0) {
        view = Some((0.0, ui.available_height()));
        offset = Some(0.0);
        keep = None;
    }
    if let Some((row, mode)) = scroll {
        let view = view.unwrap_or((f32::NAN, ui.available_height()));
        offset = scroll_target(row, view, m.height, mode).or(offset);
        // A newer request takes the place of the kept row.
        if rescaled || keep.is_some() {
            keep = Some(row);
        }
    }
    if let Some(f) = &fade {
        if offset.is_some() {
            // A scroll or a rescale shows other rows than the effect was made for.
            fade = None;
        } else if starting && shown.is_some_and(|(top, ..)| top != f.top()) {
            // egui would clamp the offset to the shorter list only after painting.
            offset = Some(f.top());
        }
    }
    if fade.is_some() {
        ui.ctx().request_repaint_after(FRAME);
    }
    let motion = fade.as_ref().zip(left);
    // The offset the list starts this frame with: any other one at its end is the user's.
    let start = offset.or(shown.map(|(top, ..)| top));
    if let Some(y) = offset {
        area = area.vertical_scroll_offset(y);
    }
    // show_rows takes its row stride from this ui's spacing, so zero it here,
    // not inside the closure, or rows drift from where egui puts them.
    ui.spacing_mut().item_spacing.y = 0.0;
    let out = area.show_rows(ui, m.height, n, |ui, range| {
        let pl = &app.playlists[active];
        // The content starts this far above the first row laid out.
        let origin = ui.max_rect().top() - range.start as f32 * m.height;
        let x = ui.max_rect().x_range();
        let mut hovered: Option<usize> = None;
        let mut focused: Option<usize> = None;
        // The hovered row's response, and whether its title was cut.
        let mut tip: Option<egui::Response> = None;
        let mut cut = false;
        let mut drop_line: Option<f32> = None;
        // Layout and hit tests, on the resting rows.
        for i in range.clone() {
            let t = &pl.tracks[i];
            let (_, rect) = ui.allocate_space(vec2(ui.available_width(), m.height));
            let resp = ui.interact(rect, row_id(list, i), Sense::click_and_drag());
            let selected = pl.selected.contains(&i);
            if resp.hovered() {
                hovered = Some(i);
            }
            if resp.has_focus() {
                focused = Some(i);
            }
            if resp.drag_started_by(egui::PointerButton::Primary) {
                drag_start = Some(i);
            }
            if dragging
                && let Some(pos) = pointer
                && let Some(gap) = drop_gap_at(pos, i, n, rect, ui.clip_rect())
            {
                drop_line = Some(if gap == i { rect.top() } else { rect.bottom() });
                drop_gap = Some(gap);
            }
            match row_click(&resp) {
                Some(RowClick::Double) => play = Some(i),
                Some(RowClick::Single(m)) => clicked = Some((i, m)),
                None => {}
            }
            // Shift+F10 on this row acts as a right click on it.
            let secondary = resp.secondary_clicked() || keyed == Some(i);
            if secondary && !selected {
                clicked = Some((i, ClickMods::default()));
            }
            if secondary {
                let target = MenuTarget {
                    row: i,
                    path: t.path.clone(),
                };
                ui.ctx()
                    .data_mut(|d| d.insert_temp(list.with("menu"), target));
            }
            app.ui
                .key_menu
                .show(&resp, rect, keyed == Some(i), |ui, ids| {
                    scaled_menu(ui, k, |ui| {
                        let target = ui
                            .ctx()
                            .data(|d| d.get_temp::<MenuTarget>(list.with("menu")));
                        let Some(row) = target.and_then(|m| menu_row(&m, &pl.tracks)) else {
                            ui.close();
                            return;
                        };
                        // "Queue" and "Remove selected" act on the selection, which can move
                        // elsewhere under an open menu. The opening click or key selects the
                        // row only after all rows are drawn.
                        if !secondary && !pl.selected.contains(&row) {
                            ui.close();
                            return;
                        }
                        if entry(ui, ids, "Play", Some(Action::PlaySelected)) {
                            play = Some(row);
                            ui.close();
                        }
                        let key = Some(Action::EnqueueSelected);
                        if entry(ui, ids, "Queue / unqueue", key) {
                            queue_ctx = true;
                            ui.close();
                        }
                        if entry(ui, ids, "File info", Some(Action::FileInfo)) {
                            info_ctx = Some(row);
                            ui.close();
                        }
                        if entry(ui, ids, "Copy path", None) {
                            copy_ctx = Some(row);
                            ui.close();
                        }
                        if entry(ui, ids, "Open folder", None) {
                            folder_ctx = Some(row);
                            ui.close();
                        }
                        let key = Some(Action::RemoveSelected);
                        if entry(ui, ids, "Remove selected", key) {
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
                });
            if hovered == Some(i) {
                tip = Some(resp);
            }
        }
        // The painting, from the places the rows are shown at.
        let mut painter = ui.painter().clone();
        let mut shown_rows = range;
        if let Some((f, left)) = motion {
            paint_ghosts(
                &painter,
                (x, origin),
                (f, left),
                &theme,
                m,
                ghost_num_w,
                app.state,
                &app.failed,
            );
            painter.multiply_opacity(f.opacity(left));
            shown_rows = f.rows(left);
        }
        // Where the row to magnify was painted, and what it showed.
        let mut magnified = None;
        for i in shown_rows {
            let t = &pl.tracks[i];
            let shift = motion.map_or(0.0, |(f, left)| f.shift(i, left));
            let y = origin + i as f32 * m.height + shift;
            let rect = Rect::from_x_y_ranges(x, y..=y + m.height);
            if !rect.intersects(ui.clip_rect()) {
                continue;
            }
            let row = RowView {
                number: i + 1,
                track: t,
                state: RowState {
                    selected: pl.selected.contains(&i),
                    hovered: hovered == Some(i),
                    current: is_playing_list && pl.current == Some(i),
                    odd: i % 2 == 1,
                },
                cursor: pl.cursor == Some(i),
                muted: row_muted(t, &app.failed),
                queue: pl.queue_pos(i),
                focused: focused == Some(i),
            };
            let cut_row = paint_row(&painter, rect, &theme, m, num_w, app.state, &row);
            if hovered == Some(i) {
                cut = cut_row;
            }
            if let Some((_, size)) = lens.filter(|&(at, _)| at == i) {
                magnified = Some((rect, row, size));
            }
        }
        if let Some((i, resp)) = hovered.zip(tip) {
            let path = &pl.tracks[i].path;
            // Asked for every hovered row, so the row the pointer last reached is known.
            if widgets::row_tip(&resp, (list, i, path)) && cut {
                let title = pl.tracks[i].display_name();
                scaled_hover(resp, k, widgets::one_line(&title).into_owned());
            }
        }
        // Over its neighbours, and only painted: hits stay with the resting rows.
        if let Some((rect, row, size)) = magnified {
            let large = RowMetrics::new(size);
            let clip = ui.clip_rect();
            let seen = rect.bottom() > clip.top() && rect.top() < clip.bottom();
            if seen && clip.height() >= large.height {
                let top = (rect.center().y - large.height / 2.0)
                    .min(clip.bottom() - large.height)
                    .max(clip.top());
                let rect = Rect::from_x_y_ranges(x, top..=top + large.height);
                // The row fills are translucent: the neighbours would show through.
                ui.painter().rect_filled(rect, 0.0, theme.bg_darker);
                let num_w = large.num_width(n);
                paint_row(&painter, rect, &theme, large, num_w, app.state, &row);
            }
        }
        // Last, or a row fill would cover it.
        if let Some(y) = drop_line {
            ui.painter()
                .hline(x, y, egui::Stroke::new(2.0, theme.accent));
        }
        // Scroll while dragging near the top or bottom edge.
        if dragging && let Some(pos) = pointer {
            let clip = ui.clip_rect();
            let edge = m.height.min(clip.height() / 2.0);
            let step = EDGE_SPEED * ui.input(|i| i.unstable_dt).min(0.1);
            if pos.y < clip.top() + edge {
                ui.scroll_with_delta_animation(
                    vec2(0.0, step),
                    egui::style::ScrollAnimation::none(),
                );
            } else if pos.y > clip.bottom() - edge {
                ui.scroll_with_delta_animation(
                    vec2(0.0, -step),
                    egui::style::ScrollAnimation::none(),
                );
            }
        }
    });
    let view = (out.state.offset.y, out.inner_rect.height(), m.height);
    ui.ctx().data_mut(|d| d.insert_temp(view_id, view));
    let unmoved = start.is_some_and(|y| (view.0 - y).abs() <= 0.5);
    match keep {
        Some(row) if unmoved && app.window_settling() => {
            ui.ctx().data_mut(|d| d.insert_temp(keep_id, (row, pass)));
        }
        _ => ui.ctx().data_mut(|d| d.remove::<(usize, u64)>(keep_id)),
    }
    app.ui.row_motion.fade = fade;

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
        ui.ctx().request_repaint_after(FRAME);
        if ui.input(|i| i.pointer.primary_released()) {
            ui.ctx().data_mut(|d| d.remove::<bool>(drag_id));
            if let Some(gap) = drop_gap
                && app.playlists[active].move_selected(gap)
            {
                app.after_playlist_edit();
            }
        }
    }

    if let Some((i, m)) = clicked {
        app.playlists[active].click(i, m);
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
    let path = |i: usize| Some(app.playlists[active].tracks.get(i)?.path.clone());
    let (copy, folder) = (copy_ctx.and_then(path), folder_ctx.and_then(path));
    if let Some(p) = copy {
        app.copy_path(ui.ctx(), &p);
    }
    if let Some(p) = folder {
        app.open_folder(&p);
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

/// The download label, which opens the Downloads window; true when clicked.
fn download_link(ui: &mut Ui, k: f32, color: egui::Color32, text: &str) -> bool {
    let label = egui::Label::new(RichText::new(text).monospace().color(color));
    let resp = ui.add(label.sense(Sense::click()));
    scaled_hover(resp, k, "Downloads").clicked()
}

/// Paints the totals, the selection and the download label `dl` in what is left of a right to
/// left `ui`, as far as they fit; true when the label was clicked.
fn footer_info(app: &App, ui: &mut Ui, dl: Option<&str>) -> bool {
    let theme = &app.theme;
    let k = app.cfg.playlist_text_size / PLAYLIST_TEXT_DEFAULT;
    // Taken before anything is added.
    let avail = ui.available_width();
    let width = |s: &str| text_width(ui, s, TextStyle::Monospace);
    // Not even an ellipsis fits: anything painted would cover a button.
    if avail < width("…") {
        return false;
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
    let totals = format!("{} {}", widgets::tracks(pl.len()), format_duration(total));
    let gap = DL_GAP * k;
    let fit = footer_fit(adding, &sel, &totals, dl, avail, gap, width);
    let info = ui.add(
        egui::Label::new(RichText::new(fit.info).monospace().color(theme.text_dim))
            .truncate()
            // egui's tooltip would show only the shortened text.
            .show_tooltip_when_elided(false),
    );
    if let Some(full) = fit.full {
        scaled_hover(info, k, full);
    }
    dl.filter(|_| fit.dl).is_some_and(|s| {
        // On top of the item spacing, which is there already.
        ui.add_space(gap - ui.spacing().item_spacing.x);
        download_link(ui, k, theme.accent, s)
    })
}

/// The menus and the info line. With two `rows` the info line is on the second one, and the
/// download label at the right of the first when it fits there.
fn footer(app: &mut App, ui: &mut Ui, rows: usize) {
    let theme = app.theme.clone();
    let k = app.cfg.playlist_text_size / PLAYLIST_TEXT_DEFAULT;
    ui.add_space(FOOTER_GAP * k);
    if rows == 2 {
        // The gap between the rows is added below, once.
        ui.spacing_mut().item_spacing.y = 0.0;
    }
    let dl = app.download_label();
    let mut open_jobs = false;
    // Menus wider than a narrow panel stretch `ui`; the second row keeps this width.
    let full_width = ui.available_width();
    // Whether the first of two rows painted the label.
    let mut dl_above = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = FOOTER_GAP * k;
        let menu = ui.menu_button(MENUS[0], |ui| {
            scaled_menu(ui, k, |ui| {
                let idle = !app.dialog_open();
                if ui
                    .add_enabled(idle, menu_button(ui, "Add files…", Some(Action::AddFiles)))
                    .clicked()
                {
                    app.open_dialog(Purpose::AddFiles);
                    ui.close();
                }
                if ui
                    .add_enabled(idle, menu_button(ui, "Add folder…", None))
                    .clicked()
                {
                    app.open_dialog(Purpose::AddFolder);
                    ui.close();
                }
                if ui.add(menu_button(ui, "Type a path…", None)).clicked() {
                    app.open_prompt(PromptKind::AddPath, "");
                    ui.close();
                }
                if ui
                    .add(menu_button(ui, "Download URL…", Some(Action::DownloadUrl)))
                    .clicked()
                {
                    app.open_prompt(PromptKind::Download, "");
                    ui.close();
                }
                let has_rows = !app.downloads().is_empty();
                if ui
                    .add_enabled(has_rows, menu_button(ui, "Downloads…", None))
                    .clicked()
                {
                    app.open_jobs();
                    ui.close();
                }
                if ui.add(menu_button(ui, "Whole library", None)).clicked() {
                    let all: Vec<usize> = (0..app.library.len()).collect();
                    app.add_library_tracks(&all, false);
                    ui.close();
                }
            });
        });
        scaled_hover(menu.response, k, MENU_HINTS[0]);
        let mut remove_sel = false;
        let mut remove_missing = false;
        let mut clear = false;
        let menu = ui.menu_button(MENUS[1], |ui| {
            scaled_menu(ui, k, |ui| {
                if ui
                    .add(menu_button(
                        ui,
                        "Remove selected",
                        Some(Action::RemoveSelected),
                    ))
                    .clicked()
                {
                    remove_sel = true;
                    ui.close();
                }
                let crop = !app.playlists[app.active].selected.is_empty();
                if ui
                    .add_enabled(crop, menu_button(ui, "Crop (keep selected)", None))
                    .clicked()
                {
                    app.remove_rows(app.active, Playlist::crop_selected);
                    ui.close();
                }
                if ui
                    .add(menu_button(ui, "Remove missing files", None))
                    .clicked()
                {
                    remove_missing = true;
                    ui.close();
                }
                if ui.add(menu_button(ui, "Remove duplicates", None)).clicked() {
                    app.remove_rows(app.active, Playlist::remove_duplicates);
                    ui.close();
                }
                let songs = ui.add(menu_button(ui, "Remove duplicate songs (tags)", None));
                let hint = "Same artist and title, length within 2 s; keeps the first";
                if scaled_hover(songs, k, hint).clicked() {
                    app.remove_rows(app.active, Playlist::remove_duplicate_songs);
                    ui.close();
                }
                ui.separator();
                if ui.add(menu_button(ui, "Clear playlist", None)).clicked() {
                    clear = true;
                    ui.close();
                }
            });
        });
        scaled_hover(menu.response, k, MENU_HINTS[1]);
        let menu = ui.menu_button(MENUS[2], |ui| {
            scaled_menu(ui, k, |ui| {
                let pl = &mut app.playlists[app.active];
                if ui
                    .add(menu_button(ui, "Select all", Some(Action::SelectAll)))
                    .clicked()
                {
                    pl.select_all();
                    ui.close();
                }
                if ui.add(menu_button(ui, "Select none", None)).clicked() {
                    pl.select_none();
                    ui.close();
                }
                if ui.add(menu_button(ui, "Invert selection", None)).clicked() {
                    pl.invert_selection();
                    ui.close();
                }
            });
        });
        scaled_hover(menu.response, k, MENU_HINTS[2]);
        let menu = ui.menu_button(MENUS[3], |ui| {
            scaled_menu(ui, k, |ui| {
                if ui.add(menu_button(ui, "Sort by title", None)).clicked() {
                    app.edit_playlist(app.active, |p| p.sort(SortKey::Title));
                    ui.close();
                }
                if ui.add(menu_button(ui, "Sort by artist", None)).clicked() {
                    app.edit_playlist(app.active, |p| p.sort(SortKey::Artist));
                    ui.close();
                }
                if ui.add(menu_button(ui, "Sort by album", None)).clicked() {
                    app.edit_playlist(app.active, |p| p.sort(SortKey::Album));
                    ui.close();
                }
                if ui.add(menu_button(ui, "Sort by path", None)).clicked() {
                    app.edit_playlist(app.active, |p| p.sort(SortKey::Path));
                    ui.close();
                }
                ui.separator();
                if ui.add(menu_button(ui, "Reverse", None)).clicked() {
                    app.edit_playlist(app.active, Playlist::reverse);
                    ui.close();
                }
                if ui.add(menu_button(ui, "Randomize", None)).clicked() {
                    app.edit_playlist(app.active, Playlist::randomize);
                    ui.close();
                }
            });
        });
        scaled_hover(menu.response, k, MENU_HINTS[3]);
        let menu = ui.menu_button(MENUS[4], |ui| {
            scaled_menu(ui, k, |ui| {
                let mut kind = None;
                if ui.add(menu_button(ui, "New…", None)).clicked() {
                    kind = Some(PromptKind::NewPlaylist);
                }
                if ui.add(menu_button(ui, "Rename…", None)).clicked() {
                    kind = Some(PromptKind::RenamePlaylist(app.active));
                }
                if ui.add(menu_button(ui, "Import M3U…", None)).clicked() {
                    kind = Some(PromptKind::ImportM3u);
                }
                if ui.add(menu_button(ui, "Export M3U…", None)).clicked() {
                    kind = Some(PromptKind::ExportM3u);
                }
                ui.separator();
                if ui.add(menu_button(ui, "Delete playlist", None)).clicked() {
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
        });
        scaled_hover(menu.response, k, MENU_HINTS[4]);
        if remove_sel {
            app.remove_selected();
        }
        if remove_missing {
            app.remove_missing_files(app.active);
        }
        if clear {
            app.request_confirm(Confirm::ClearPlaylist(app.active));
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if rows == 1 {
                open_jobs = footer_info(app, ui, dl.as_deref());
            } else if let Some(d) = dl.as_deref()
                && text_width(ui, d, TextStyle::Monospace) <= ui.available_width()
            {
                dl_above = true;
                open_jobs = download_link(ui, k, theme.accent, d);
            }
        });
    });
    if rows == 2 {
        ui.add_space(FOOTER_GAP * k);
        let size = vec2(full_width, 18.0 * k);
        let layout = egui::Layout::right_to_left(egui::Align::Center);
        ui.allocate_ui_with_layout(size, layout, |ui| {
            ui.spacing_mut().item_spacing.x = FOOTER_GAP * k;
            open_jobs |= footer_info(app, ui, dl.as_deref().filter(|_| !dl_above));
        });
    }
    if open_jobs {
        app.open_jobs();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::playlist::Move;
    use crate::shortcuts::Action;
    use egui::Popup;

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
        let mut pl = Playlist::new("A");
        let l = list_id(&pl);
        assert_eq!(row_id(l, 5), row_id(l, 5));
        assert_ne!(row_id(l, 5), row_id(l, 6));
        pl.id = Some(7);
        assert_eq!(list_id(&pl), l);
        assert_ne!(list_id(&Playlist::new("A")), l);
        assert_ne!(list_id(&Playlist::new("A")), list_id(&Playlist::new("A")));
    }

    #[test]
    fn the_first_save_keeps_the_scroll() {
        let mut rig = Rig::new(200, 12.0, 1.0);
        rig.scroll(150, ScrollMode::Third);
        let was = rig.offset();
        assert!(was > 0.0);
        rig.app.playlists[0].id = Some(1);
        rig.frame(Vec::new());
        assert_eq!(rig.offset(), was);
        rig.app.playlists[0] = Playlist::new("Default");
        rig.app.playlists[0].tracks = numbered(200);
        rig.frame(Vec::new());
        assert_eq!(rig.offset(), 0.0);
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
        assert_eq!(RowMetrics::new(12.0).num_width(999), 42.0);
        assert_eq!(RowMetrics::new(12.0).num_width(1000), 49.5);
        assert_eq!(RowMetrics::new(24.0).num_width(1000), 99.0);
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
        let panel = Rect::from_min_size(egui::Pos2::ZERO, size).shrink2(vec2(8.0, 4.0));
        for text_size in [12.0, 24.0] {
            app.update_cfg(|c| c.playlist_text_size = text_size);
            let out = frames(&mut app, &ctx, size, 60);
            let tab = rect_of(&crate::ui::painted_texts(&out), "list 05");
            out.drop_without_applying_deltas();
            assert!(panel.contains_rect(tab), "size {text_size}: {tab:?}");
        }
    }

    #[test]
    fn the_active_tab_is_in_view_after_a_switch() {
        let mut rig = Rig::new(0, 12.0, 1.0);
        rig.app.playlists = (0..12)
            .map(|i| Playlist::new(format!("list {i:02}")))
            .collect();
        rig.app.active = 11;
        let check = |rig: &mut Rig| {
            rig.settle();
            let name = format!("list {:02}", rig.app.active);
            let (line, clip, _) = lines_of(rig, &name)
                .next()
                .unwrap_or_else(|| panic!("{name}: the active tab is not painted"));
            assert!(
                clip.expand(0.5).contains_rect(line),
                "{name}: {line:?} outside {clip:?}"
            );
        };
        check(&mut rig);
        let ctx = rig.ctx.clone();
        for _ in 0..12 {
            rig.app.dispatch(&ctx, Action::NextPlaylist);
            check(&mut rig);
        }
        for _ in 0..12 {
            rig.app.dispatch(&ctx, Action::PrevPlaylist);
            check(&mut rig);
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
                .find(|(t, _)| {
                    t == "Empty — drop files, press L, or add from the library (Alt+L). Keys: F1"
                })
                .unwrap_or_else(|| panic!("the hint is painted: {texts:?}"))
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
        app.playlists[0].tracks = (0..1000)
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
            let view_id = list_id(&app.playlists[0]).with("view");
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
            // Above size 12 the info line may be on a second row, below the menus.
            let below: Vec<_> = texts
                .iter()
                .filter(|(_, r)| r.center().y > row_y + 6.0)
                .collect();
            assert!(size > 12.0 || below.is_empty(), "size {size}: {below:?}");
            for (t, r) in &below {
                assert!(
                    r.left() >= 0.0 && r.right() <= width,
                    "size {size}, width {width}: {t:?} at {r:?}"
                );
            }
            if width == 560.0 {
                for menu in MENUS {
                    let r = find(menu).expect(menu);
                    assert!(r.right() <= width, "size {size}: {menu} at {r:?}");
                }
                assert!(
                    row.iter().chain(&below).any(|(t, _)| t.contains("tracks")),
                    "{row:?} {below:?}"
                );
            }
        }
    }

    const SIZES: [f32; 3] = [9.0, 12.0, 24.0];
    const ZOOMS: [f32; 2] = [1.0, 1.25];

    /// Height of a row at a text size, written out: not taken from `RowMetrics`.
    fn band(size: f32) -> f32 {
        match size as u32 {
            9 => 13.0,
            12 => 17.0,
            16 => 23.0,
            24 => 34.0,
            _ => panic!("no literal row height for {size}"),
        }
    }

    /// `n` tracks with unique titles and no artist.
    fn numbered(n: usize) -> Vec<Track> {
        (0..n)
            .map(|i| Track {
                path: format!("/nonexistent/khz/{i}.mp3").into(),
                title: Some(format!("t{i:05}")),
                ..Default::default()
            })
            .collect()
    }

    /// The row a painted name of `numbered` belongs to.
    fn row_of(text: &str) -> Option<usize> {
        text.strip_prefix('t')
            .filter(|d| d.len() == 5)
            .and_then(|d| d.parse().ok())
    }

    /// Every text of `out` that shows inside its clip rect, with the box of its line: unlike the
    /// glyph rects of `painted_texts`, its centre is where the text was anchored.
    fn line_boxes(out: &egui::FullOutput) -> Vec<(String, Rect)> {
        out.shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::Shape::Text(t) => {
                    let line = t.galley.rect.translate(t.pos.to_vec2());
                    c.clip_rect
                        .intersects(line)
                        .then(|| (t.galley.text().to_owned(), line))
                }
                _ => None,
            })
            .collect()
    }

    /// One playlist panel of 560 x 400 points, kept over frames and driven by events.
    struct Rig {
        app: App,
        ctx: egui::Context,
        time: f64,
        /// Glyph rects of the texts of the last frame.
        ink: Vec<(String, Rect)>,
        /// Width and height of the panel.
        width: f32,
        panel: f32,
        /// Shapes of the last frame.
        shapes: Vec<egui::epaint::ClippedShape>,
        /// Window commands of every frame so far.
        commands: Vec<egui::ViewportCommand>,
        /// When the last frame asked to be painted again.
        delay: std::time::Duration,
        /// Seconds from one frame to the next.
        step: f64,
        /// The pointer button pressed by `drag_from` and released by `release`.
        held: egui::PointerButton,
    }

    impl Rig {
        fn new(rows: usize, size: f32, zoom: f32) -> Self {
            let (mut app, _ports) = App::for_test(crate::config::Config::default(), None);
            app.playlists = vec![Playlist::new("Default")];
            app.active = 0;
            app.playlists[0].tracks = numbered(rows);
            app.update_cfg(|c| c.playlist_text_size = size);
            let ctx = egui::Context::default();
            app.theme.apply(&ctx);
            ctx.set_zoom_factor(zoom);
            let mut rig = Self {
                app,
                ctx,
                time: 0.0,
                ink: Vec::new(),
                width: 560.0,
                panel: 400.0,
                shapes: Vec::new(),
                commands: Vec::new(),
                delay: std::time::Duration::MAX,
                step: 1.0 / 60.0,
                held: egui::PointerButton::Primary,
            };
            rig.settle();
            rig
        }

        fn frame(&mut self, events: Vec<egui::Event>) -> Vec<(String, Rect)> {
            self.time += self.step;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(self.width, self.panel),
                )),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let app = &mut self.app;
            let out = self.ctx.run_ui(input, |ui| show(app, ui));
            let texts = line_boxes(&out);
            self.ink = crate::ui::painted_texts(&out);
            self.shapes = out.shapes.clone();
            self.delay = out.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
            let sent = out.viewport_output.values().flat_map(|v| &v.commands);
            self.commands.extend(sent.cloned());
            out.drop_without_applying_deltas();
            texts
        }

        /// Frames until scrolling has come to rest; the last one's texts.
        fn settle(&mut self) -> Vec<(String, Rect)> {
            for _ in 0..59 {
                self.frame(Vec::new());
            }
            self.frame(Vec::new())
        }

        fn size(&self) -> f32 {
            self.app.cfg.playlist_text_size
        }

        /// Stored `(offset, height, row height)` of the active list.
        fn view(&self) -> (f32, f32, f32) {
            let i = self.app.active;
            let id = list_id(&self.app.playlists[i]).with("view");
            self.ctx
                .data(|d| d.get_temp(id))
                .expect("the list was shown")
        }

        fn offset(&self) -> f32 {
            self.view().0
        }

        /// Top and bottom of the list, in a panel high enough for every footer row: at size 24
        /// these 200 tracks take two rows.
        fn list(&self) -> (f32, f32) {
            let footer = match self.size() {
                24.0 => 90.0,
                size => 24.0 * size / 12.0,
            };
            let bottom = self.panel - 4.0 - footer;
            (bottom - self.view().1, bottom)
        }

        /// The painted list background: `list` is off where the footer no longer fits.
        fn background(&self) -> Rect {
            let fill = self.app.theme.bg_darker;
            self.shapes
                .iter()
                .find_map(|c| match &c.shape {
                    egui::Shape::Rect(r) if r.fill == fill => Some(r.rect),
                    _ => None,
                })
                .expect("the list background")
        }

        /// Painted rows as `(row, top, bottom)`, the band taken around the name.
        fn bands(&mut self) -> Vec<(usize, f32, f32)> {
            let half = band(self.size()) / 2.0;
            self.frame(Vec::new())
                .iter()
                .filter_map(|(t, r)| {
                    row_of(t).map(|i| (i, r.center().y - half, r.center().y + half))
                })
                .collect()
        }

        /// The painted rows that lie wholly inside the list.
        fn whole(&mut self) -> Vec<(usize, f32, f32)> {
            let (top, bottom) = self.list();
            let mut rows = self.bands();
            rows.retain(|&(_, t, b)| t >= top - 1.0 && b <= bottom + 1.0);
            rows
        }

        /// First and last row the app counts as fully in view: a row hidden by a fraction of a
        /// point is not, though `whole` lets it pass.
        fn full_range(&self) -> (usize, usize) {
            let (offset, height, _) = self.view();
            let h = band(self.size());
            let first = (offset / h).ceil() as usize;
            (first, ((offset + height) / h).floor() as usize - 1)
        }

        /// Top and bottom of row `row`, which has to lie inside the list.
        #[track_caller]
        fn inside(&mut self, row: usize) -> (f32, f32) {
            let list = self.list();
            let rows = self.whole();
            let found = rows.iter().find(|r| r.0 == row);
            let &(_, top, bottom) = found.unwrap_or_else(|| {
                panic!(
                    "size {}: row {row} is not inside {list:?}: {rows:?}",
                    self.size()
                )
            });
            (top, bottom)
        }

        fn click_at(&mut self, y: f32) {
            // Or two clicks read as a double click.
            self.time += 1.0;
            let pos = pos2(200.0, y);
            self.frame(vec![egui::Event::PointerMoved(pos)]);
            self.frame(vec![button(pos, true)]);
            self.frame(vec![button(pos, false)]);
        }

        /// A click at `y` with modifiers `m`, with no extra time before it, so two calls
        /// in a row are a fast pair.
        fn click_mods(&mut self, y: f32, m: egui::Modifiers) {
            let pos = pos2(200.0, y);
            let primary = egui::PointerButton::Primary;
            self.frame(vec![
                egui::Event::ModifiersChanged(m),
                egui::Event::PointerMoved(pos),
            ]);
            self.frame(vec![
                egui::Event::ModifiersChanged(m),
                pointer(primary, pos, true, m),
            ]);
            self.frame(vec![
                egui::Event::ModifiersChanged(m),
                pointer(primary, pos, false, m),
            ]);
        }

        #[track_caller]
        fn click_selects(&mut self, y: f32, row: usize) {
            self.app.playlists[self.app.active].cursor = None;
            self.click_at(y);
            assert_eq!(
                self.app.playlists[self.app.active].cursor,
                Some(row),
                "size {}: click at {y}",
                self.size()
            );
        }

        /// Turns the wheel over the list until the offset has grown by about `by`.
        fn wheel(&mut self, by: f32) {
            let pos = pos2(200.0, self.list().1 - 40.0);
            self.frame(vec![egui::Event::PointerMoved(pos)]);
            self.frame(vec![egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, -by),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            }]);
            self.settle();
        }

        fn scroll(&mut self, row: usize, mode: ScrollMode) {
            self.app.ui.scroll_to = Some((row, mode));
            self.settle();
        }

        fn resize_text(&mut self, size: f32) {
            let ctx = self.ctx.clone();
            self.app.set_playlist_text_size(&ctx, size);
            self.settle();
        }

        /// Presses on row `from` and, with the button held, moves to `to`.
        fn drag(&mut self, from: usize, to: f32) {
            let (top, bottom) = self.inside(from);
            self.drag_from((top + bottom) / 2.0, to);
        }

        /// The same from height `y`, for a list too low for `inside`.
        fn drag_from(&mut self, y: f32, to: f32) {
            let start = pos2(200.0, y);
            self.time += 1.0;
            self.frame(vec![egui::Event::PointerMoved(start)]);
            self.frame(vec![pointer(self.held, start, true, egui::Modifiers::NONE)]);
            self.frame(vec![egui::Event::PointerMoved(start + vec2(12.0, 0.0))]);
            self.frame(vec![egui::Event::PointerMoved(pos2(212.0, to))]);
            self.frame(Vec::new());
        }

        fn release(&mut self, y: f32) {
            self.frame(vec![pointer(
                self.held,
                pos2(212.0, y),
                false,
                egui::Modifiers::NONE,
            )]);
            self.settle();
        }

        /// Selects `rows` of the active list and removes them, as Del does.
        fn remove(&mut self, rows: impl IntoIterator<Item = usize>) {
            let i = self.app.active;
            self.app.playlists[i].selected = rows.into_iter().collect();
            let ctx = self.ctx.clone();
            self.app.dispatch(&ctx, Action::RemoveSelected);
        }

        fn order(&self) -> Vec<usize> {
            let tracks = &self.app.playlists[self.app.active].tracks;
            tracks
                .iter()
                .map(|t| row_of(t.title.as_deref().unwrap()).unwrap())
                .collect()
        }
    }

    /// The row-wide fills lying on the band around `y`, the list background left out.
    fn row_fills(rig: &Rig, y: f32) -> Vec<egui::Color32> {
        let list = rig.background();
        rig.shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::Shape::Rect(r)
                    if r.fill != egui::Color32::TRANSPARENT
                        && r.rect != list
                        && r.rect.width() > 0.8 * list.width()
                        && (r.rect.center().y - y).abs() < 1.0
                        && (r.rect.height() - band(rig.size())).abs() < 1.0 =>
                {
                    Some(r.fill)
                }
                _ => None,
            })
            .collect()
    }

    /// The colour of the text `text` on the band around `y`.
    #[track_caller]
    fn text_color(rig: &Rig, text: &str, y: f32) -> egui::Color32 {
        rig.shapes
            .iter()
            .find_map(|c| match &c.shape {
                egui::Shape::Text(t)
                    if t.galley.text() == text
                        && (t.galley.rect.translate(t.pos.to_vec2()).center().y - y).abs()
                            < 2.0 =>
                {
                    Some(painted_color(t))
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("no text {text} at {y}"))
    }

    fn painted_color(t: &egui::epaint::TextShape) -> egui::Color32 {
        let color = t.galley.job.sections[0].format.color;
        if color == egui::Color32::PLACEHOLDER {
            t.fallback_color
        } else {
            color
        }
    }

    /// What one row shows, read from the painted shapes.
    struct RowLook {
        /// The list background blended with the fill on the row.
        ground: egui::Color32,
        texts: Vec<(String, egui::Color32)>,
        /// Colours of the bar and of the parts of the play mark.
        marks: Vec<egui::Color32>,
        outline: Option<egui::Color32>,
    }

    impl RowLook {
        #[track_caller]
        fn color(&self, text: &str) -> egui::Color32 {
            let found = self.texts.iter().find(|t| t.0 == text);
            found
                .unwrap_or_else(|| panic!("no text {text}: {:?}", self.texts))
                .1
        }
    }

    /// The row on the band around `y`.
    fn read_row(rig: &Rig, y: f32) -> RowLook {
        let list = rig.background();
        let base = rig
            .shapes
            .iter()
            .find_map(|c| match &c.shape {
                egui::Shape::Rect(r) if r.rect == list => Some(r.fill),
                _ => None,
            })
            .expect("the list background");
        let fills = row_fills(rig, y);
        assert!(fills.len() <= 1, "one fill per row: {fills:?}");
        let on_row = |center: egui::Pos2| list.contains(center) && (center.y - y).abs() < 2.0;
        let texts = rig.shapes.iter().filter_map(|c| match &c.shape {
            egui::Shape::Text(t) => on_row(t.galley.rect.translate(t.pos.to_vec2()).center())
                .then(|| (t.galley.text().to_owned(), painted_color(t))),
            _ => None,
        });
        let outline = rig.shapes.iter().find_map(|c| match &c.shape {
            egui::Shape::Rect(r) if r.stroke.width > 0.0 && on_row(r.rect.center()) => {
                Some(r.stroke.color)
            }
            _ => None,
        });
        RowLook {
            ground: fills.iter().fold(base, |ground, &fill| ground.blend(fill)),
            texts: texts.collect(),
            marks: marks(rig, y).into_iter().map(|m| m.2).collect(),
            outline,
        }
    }

    /// Euclidean distance of two opaque colours in 8-bit sRGB.
    fn distance(a: egui::Color32, b: egui::Color32) -> f32 {
        [(a.r(), b.r()), (a.g(), b.g()), (a.b(), b.b())]
            .into_iter()
            .map(|(x, y)| (f32::from(x) - f32::from(y)).powi(2))
            .sum::<f32>()
            .sqrt()
    }

    #[test]
    fn every_row_state_is_readable_and_distinct() {
        use crate::theme::contrast;
        // Name, row, hovered, selected, failed. Row 2 is the current track.
        const STATES: [(&str, usize, bool, bool, bool); 12] = [
            ("plain", 0, false, false, false),
            ("odd", 1, false, false, false),
            ("hovered", 0, true, false, false),
            ("hovered odd", 1, true, false, false),
            ("current", 2, false, false, false),
            ("current hovered", 2, true, false, false),
            ("selected", 0, false, true, false),
            ("selected hovered", 0, true, true, false),
            ("selected current", 2, false, true, false),
            ("failed", 0, false, false, true),
            ("failed selected", 0, false, true, true),
            ("failed current", 2, false, false, true),
        ];
        for size in [12.0, 24.0] {
            let mut rig = Rig::new(3, size, 1.0);
            for track in &mut rig.app.playlists[0].tracks {
                track.duration_ms = Some(180_000);
            }
            for row in 0..3 {
                rig.app.playlists[0].enqueue(row);
            }
            now_playing(&mut rig, 2, PlayerState::Playing);
            // One panel for all palettes: the theme is switched while it runs.
            for theme in Theme::test_palettes() {
                rig.app.theme = theme;
                rig.app.theme.apply(&rig.ctx);
                rig.settle();
                let mut looks = std::collections::HashMap::new();
                for (state, row, hovered, selected, failed) in STATES {
                    for cursor in [false, true] {
                        let case = format!(
                            "{}, size {size}, {state}, cursor {cursor}",
                            rig.app.theme.name
                        );
                        let path = rig.app.playlists[0].tracks[row].path.clone();
                        let pl = &mut rig.app.playlists[0];
                        pl.selected.clear();
                        if selected {
                            pl.selected.insert(row);
                        }
                        pl.cursor = cursor.then_some(row);
                        rig.app.failed.clear();
                        if failed {
                            rig.app.failed.insert(path);
                        }
                        rig.frame(vec![egui::Event::PointerGone]);
                        let (top, bottom) = rig.inside(row);
                        let y = (top + bottom) / 2.0;
                        if hovered {
                            hover(&mut rig, y);
                        }
                        rig.frame(Vec::new());
                        let look = read_row(&rig, y);
                        let reads = |color: egui::Color32, floor: f32, what: &str| {
                            let ratio = contrast(look.ground.blend(color), look.ground);
                            assert!(ratio >= floor, "{case}: {what} {ratio} < {floor}");
                        };
                        let current = row == 2;
                        let name = format!("t{row:05}");
                        let number = format!("{}.", row + 1);
                        let queued = format!("[{}]", row + 1);
                        let floor = if failed {
                            Theme::MARK_CONTRAST
                        } else {
                            Theme::TEXT_CONTRAST
                        };
                        reads(look.color(&name), floor, "name");
                        reads(look.color("3:00"), Theme::MARK_CONTRAST, "duration");
                        reads(look.color(&queued), Theme::MARK_CONTRAST, "queue tag");
                        if current {
                            assert_eq!(look.texts.len(), 3, "{case}: {:?}", look.texts);
                            assert!(look.marks.len() > 1, "{case}: no bar or mark");
                        } else {
                            reads(look.color(&number), Theme::MARK_CONTRAST, "number");
                            assert_eq!(look.texts.len(), 4, "{case}: {:?}", look.texts);
                            assert!(look.marks.is_empty(), "{case}: marked");
                        }
                        for &mark in &look.marks {
                            reads(mark, Theme::MARK_CONTRAST, "bar or mark");
                        }
                        assert_eq!(look.outline.is_some(), cursor, "{case}: outline");
                        if let Some(outline) = look.outline {
                            reads(outline, Theme::MARK_CONTRAST, "outline");
                        }
                        looks.insert(state, look);
                    }
                }

                let palette = format!("{}, size {size}", rig.app.theme.name);
                for (a, b, min) in [
                    ("odd", "plain", 10.0),
                    ("hovered", "plain", 24.0),
                    ("current", "plain", 36.0),
                    ("hovered", "odd", 14.0),
                    ("hovered", "current", 14.0),
                    ("selected", "plain", 18.0),
                    ("selected", "odd", 18.0),
                    ("selected", "hovered", 18.0),
                    ("selected", "current", 18.0),
                ] {
                    let d = distance(looks[a].ground, looks[b].ground);
                    assert!(d >= min, "{palette}: {a}/{b} {d} < {min}");
                }
                // The states that share a fill; the marks and the name tell them apart.
                for (a, b) in [
                    ("hovered odd", "hovered"),
                    ("current hovered", "hovered"),
                    ("selected hovered", "selected"),
                    ("selected current", "selected"),
                    ("failed", "plain"),
                    ("failed selected", "selected"),
                    ("failed current", "current"),
                ] {
                    assert_eq!(looks[a].ground, looks[b].ground, "{palette}: {a}/{b}");
                }
                for (greyed, normal, row) in [
                    ("failed", "plain", "t00000"),
                    ("failed selected", "selected", "t00000"),
                    ("failed current", "current", "t00002"),
                ] {
                    let ratio = contrast(looks[greyed].color(row), looks[normal].color(row));
                    assert!(ratio >= 1.25, "{palette}: {greyed}/{normal} name {ratio}");
                }
                if rig.app.theme.is_builtin() {
                    let (plain, theme) = (&looks["plain"], &rig.app.theme);
                    assert_eq!(plain.color("t00000"), theme.text);
                    assert_eq!(plain.color("1."), theme.text_dim);
                    assert_eq!(plain.color("3:00"), theme.text);
                }
            }
        }
    }

    /// Fills of the whole rows in view, checked against the stripe of each row's index.
    #[track_caller]
    fn assert_striped(rig: &mut Rig) {
        let rows = rig.whole();
        assert!(rows.len() > 3, "{rows:?}");
        for (i, top, bottom) in rows {
            let expected: Vec<_> = (i % 2 == 1)
                .then_some(rig.app.theme.row_alt)
                .into_iter()
                .collect();
            let found = row_fills(rig, (top + bottom) / 2.0);
            assert_eq!(found, expected, "size {}: row {i}", rig.size());
        }
    }

    fn hover(rig: &mut Rig, y: f32) {
        rig.frame(vec![egui::Event::PointerMoved(pos2(200.0, y))]);
        rig.frame(Vec::new());
    }

    #[test]
    fn stripes_and_hover_follow_the_row() {
        for size in [9.0, 12.0, 24.0] {
            let mut rig = Rig::new(200, size, 1.0);
            assert_striped(&mut rig);

            rig.wheel(band(size) + 1.0);
            rig.frame(vec![egui::Event::PointerGone]);
            assert!(rig.offset() >= band(size), "size {size}: {}", rig.offset());
            assert_striped(&mut rig);

            for row in [2, 3] {
                let (top, bottom) = rig.inside(row);
                hover(&mut rig, (top + bottom) / 2.0);
                for (i, top, bottom) in rig.whole() {
                    let theme = &rig.app.theme;
                    let expected = if i == row {
                        vec![theme.row_hover]
                    } else {
                        (i % 2 == 1).then_some(theme.row_alt).into_iter().collect()
                    };
                    let found = row_fills(&rig, (top + bottom) / 2.0);
                    assert_eq!(found, expected, "size {size}: hover {row}, row {i}");
                }
            }
            rig.frame(vec![egui::Event::PointerGone]);
            assert_striped(&mut rig);
        }
    }

    #[test]
    fn row_texts_are_readable_on_the_stripe_and_the_hover() {
        use crate::theme::contrast;
        let mut rig = Rig::new(200, 12.0, 1.0);
        let [_, _, rose_pine] = Theme::test_palettes();
        rig.app.theme = rose_pine;
        rig.app.theme.apply(&rig.ctx);
        rig.settle();
        let (top, bottom) = rig.inside(2);
        hover(&mut rig, (top + bottom) / 2.0);
        // Plain, striped, hovered.
        for row in [0, 1, 2] {
            let (top, bottom) = rig.inside(row);
            let y = (top + bottom) / 2.0;
            let base = rig.app.theme.bg_darker;
            let ground = row_fills(&rig, y)
                .iter()
                .fold(base, |ground, &fill| ground.blend(fill));
            let number = text_color(&rig, &format!("{}.", row + 1), y);
            let name = text_color(&rig, &format!("t{row:05}"), y);
            let (number, name) = (contrast(number, ground), contrast(name, ground));
            assert!(number >= Theme::MARK_CONTRAST, "row {row}: {number}");
            assert!(name >= Theme::TEXT_CONTRAST, "row {row}: {name}");
        }
    }

    #[test]
    fn focused_row_ring_is_readable_and_cut_with_the_row() {
        use crate::theme::contrast;
        let mut rig = Rig::new(200, 12.0, 1.0);
        let h = band(12.0);
        let row = 2;
        for theme in Theme::test_palettes() {
            rig.app.theme = theme.clone();
            rig.app.theme.apply(&rig.ctx);
            rig.settle();
            let id = row_id(list_id(&rig.app.playlists[0]), row);
            rig.ctx.memory_mut(|m| m.request_focus(id));
            let (top, bottom) = rig.inside(row);
            let y = (top + bottom) / 2.0;
            let base = rig.app.theme.bg_darker;
            let ground = row_fills(&rig, y)
                .iter()
                .fold(base, |ground, &fill| ground.blend(fill));
            let color = rig
                .shapes
                .iter()
                .find_map(|c| match &c.shape {
                    egui::Shape::Rect(r)
                        if r.stroke.width == 2.0 && (r.rect.height() - h).abs() < 0.01 =>
                    {
                        Some(r.stroke.color)
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("{}: no ring on row {row}", rig.app.theme.name));
            let ratio = contrast(color, ground);
            assert!(
                ratio >= Theme::MARK_CONTRAST,
                "{}: row {row} ring {color:?} on {ground:?} is {ratio}",
                rig.app.theme.name
            );
        }
        rig.frame(vec![egui::Event::PointerGone]);
        rig.wheel(10.4 * h);
        let list = rig.background();
        let offset = rig.offset();
        let first = (offset / h).floor() as usize;
        let part = offset / h - first as f32;
        assert!(part > 0.1 && part < 0.9, "offset {offset}");
        let id = row_id(list_id(&rig.app.playlists[0]), first);
        rig.ctx.memory_mut(|m| m.request_focus(id));
        rig.frame(Vec::new());
        let (ring_rect, clip) = rig
            .shapes
            .iter()
            .find_map(|c| match &c.shape {
                egui::Shape::Rect(r)
                    if r.stroke.width == 2.0 && (r.rect.height() - h).abs() < 0.01 =>
                {
                    Some((r.rect, c.clip_rect))
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("no ring on half-scrolled row {first}"));
        assert!(
            ring_rect.top() < list.top() && ring_rect.bottom() > list.top(),
            "row not half cut at the top: {ring_rect:?} in {list:?}"
        );
        let expected = ring_rect.intersect(list);
        assert!(
            expected.height() < h && expected.height() > 0.0,
            "row not half cut: {expected:?}"
        );
        assert_eq!(clip, expected, "half-scrolled row {first}");
    }

    #[test]
    fn empty_list_has_no_stripe() {
        let mut rig = Rig::new(0, 12.0, 1.0);
        let list = rig.background();
        hover(&mut rig, list.top() + 25.0);
        let fills = rig.shapes.iter().filter(|c| match &c.shape {
            egui::Shape::Rect(r) => {
                r.fill != egui::Color32::TRANSPARENT && r.rect != list && list.contains_rect(r.rect)
            }
            _ => false,
        });
        assert_eq!(fills.count(), 0);
    }

    /// Makes row `row` of the first list the current track of the playing list.
    fn now_playing(rig: &mut Rig, row: usize, state: PlayerState) {
        let track = rig.app.playlists[0].tracks[row].clone();
        rig.app.playlists[0].current = Some(row);
        rig.app.playing_list = 0;
        rig.app.now = Some(crate::audio::TrackInfo {
            path: track.path.clone(),
            sample_rate: Some(44_000),
            channels: Some(2),
            duration: track.duration(),
            kbps: None,
            codec: String::new(),
        });
        rig.app.now_track = Some(track);
        rig.app.state = state;
    }

    /// The filled shapes narrower than the list whose centre is on the band around `y`, as
    /// `(index in the frame, bounds, colour)`: the bar and the parts of the play mark.
    fn marks(rig: &Rig, y: f32) -> Vec<(usize, Rect, egui::Color32)> {
        let list = rig.background();
        let half = band(rig.size()) / 2.0;
        rig.shapes
            .iter()
            .enumerate()
            .filter_map(|(at, c)| {
                let (bounds, fill) = match &c.shape {
                    egui::Shape::Rect(r) => (r.rect, r.fill),
                    egui::Shape::Path(p) => (Rect::from_points(&p.points), p.fill),
                    _ => return None,
                };
                (fill != egui::Color32::TRANSPARENT
                    && bounds.width() < 0.5 * list.width()
                    && list.contains(bounds.center())
                    && (bounds.center().y - y).abs() < half)
                    .then_some((at, bounds, fill))
            })
            .collect()
    }

    /// Checks the bar and the mark of `state` on row 2, and returns where the bar is in the frame.
    #[track_caller]
    fn assert_marked(rig: &mut Rig, state: PlayerState) -> usize {
        let (top, bottom) = rig.inside(2);
        let y = (top + bottom) / 2.0;
        let found = marks(rig, y);
        let left = rig.background().left();
        let size = rig.size();
        assert!(!found.is_empty(), "{state:?}: no bar or mark");
        let (_, bar, color) = found[0];
        assert!(near(bar.left(), left), "{state:?}: {bar:?}");
        assert_eq!(bar.width(), size * 0.25, "{state:?}");
        assert_eq!(bar.height(), band(size), "{state:?}");
        let mark = &found[1..];
        assert!(mark.iter().all(|m| m.2 == color), "{state:?}: {mark:?}");
        let side = size * 0.55;
        let paths = rig.shapes.iter().filter_map(|c| match &c.shape {
            egui::Shape::Path(p) if p.fill == color => Some(p.points.clone()),
            _ => None,
        });
        let paths: Vec<_> = paths.collect();
        match state {
            PlayerState::Playing => {
                assert_eq!(mark.len(), 1, "{mark:?}");
                let r = mark[0].1;
                let triangle = vec![r.left_top(), r.right_center(), r.left_bottom()];
                assert_eq!(paths, vec![triangle]);
            }
            PlayerState::Paused => {
                assert_eq!(mark.len(), 2, "{mark:?}");
                assert!(paths.is_empty());
                for m in mark {
                    assert!((m.1.width() - side / 3.0).abs() < 0.01, "{mark:?}");
                    assert!((m.1.height() - side).abs() < 0.01, "{mark:?}");
                }
                let span = mark[1].1.right() - mark[0].1.left();
                assert!((span - side).abs() < 0.01, "{mark:?}");
            }
            PlayerState::Stopped => {
                assert_eq!(mark.len(), 1, "{mark:?}");
                assert!(paths.is_empty());
                assert!((mark[0].1.width() - side).abs() < 0.01, "{mark:?}");
                assert!((mark[0].1.height() - side).abs() < 0.01, "{mark:?}");
            }
        }
        let texts = rig.frame(Vec::new());
        assert!(texts.iter().all(|t| t.0 != "3."), "{state:?}: number shown");
        found[0].0
    }

    #[test]
    fn current_row_is_marked_in_every_state() {
        const STATES: [PlayerState; 3] = [
            PlayerState::Playing,
            PlayerState::Paused,
            PlayerState::Stopped,
        ];
        let mut rig = Rig::new(5, 12.0, 1.0);
        // The same file twice: only the current row is marked.
        rig.app.playlists[0].tracks[4].path = rig.app.playlists[0].tracks[2].path.clone();
        now_playing(&mut rig, 2, PlayerState::Stopped);
        rig.settle();
        let (top, bottom) = rig.inside(2);
        let y = (top + bottom) / 2.0;

        for state in STATES {
            rig.app.state = state;
            rig.frame(Vec::new());
            assert_marked(&mut rig, state);
            assert_eq!(row_fills(&rig, y), vec![rig.app.theme.row_current]);
            for row in [0, 1, 3, 4] {
                let (top, bottom) = rig.inside(row);
                assert_eq!(marks(&rig, (top + bottom) / 2.0), [], "row {row}");
            }

            rig.app.playlists[0].selected.insert(2);
            rig.frame(Vec::new());
            assert_marked(&mut rig, state);
            assert_eq!(row_fills(&rig, y), vec![rig.app.theme.selection]);
            rig.app.playlists[0].selected.clear();

            hover(&mut rig, y);
            assert_marked(&mut rig, state);
            assert_eq!(row_fills(&rig, y), vec![rig.app.theme.row_hover]);
            rig.frame(vec![egui::Event::PointerGone]);

            rig.app.playlists[0].cursor = Some(2);
            rig.frame(Vec::new());
            // The outline is over the bar, which shares its left edge.
            let bar = assert_marked(&mut rig, state);
            let outline = rig.shapes.iter().position(|c| match &c.shape {
                egui::Shape::Rect(r) => r.stroke.width > 0.0 && (r.rect.center().y - y).abs() < 1.0,
                _ => false,
            });
            assert!(outline.expect("the cursor outline") > bar);
            rig.app.playlists[0].cursor = None;
        }

        // A missing file and a failed one are greyed and stay marked.
        for missing in [true, false] {
            let path = rig.app.playlists[0].tracks[2].path.clone();
            if missing {
                rig.app.playlists[0].tracks[2].meta = Meta::Missing;
            } else {
                rig.app.playlists[0].tracks[2].meta = Meta::Unread;
                rig.app.failed.insert(path);
            }
            rig.frame(Vec::new());
            assert_marked(&mut rig, PlayerState::Stopped);
            let theme = &rig.app.theme;
            let ground = theme.bg_darker.blend(theme.row_current);
            let greyed = Theme::readable(theme.muted, ground, Theme::MARK_CONTRAST);
            assert_eq!(text_color(&rig, "t00002", y), greyed, "missing: {missing}");
        }
        rig.app.failed.clear();

        // Another list is shown than the playing one.
        let mut other = Playlist::new("Other");
        other.tracks = numbered(5);
        other.current = Some(2);
        rig.app.playlists.push(other);
        rig.app.active = 1;
        rig.settle();
        for (row, top, bottom) in rig.whole() {
            let y = (top + bottom) / 2.0;
            assert_eq!(marks(&rig, y), [], "other list, row {row}");
            assert!(!row_fills(&rig, y).contains(&rig.app.theme.row_current));
        }

        // Nothing loaded.
        rig.app.active = 0;
        rig.app.now = None;
        rig.settle();
        let (top, bottom) = rig.inside(2);
        let y = (top + bottom) / 2.0;
        assert_eq!(marks(&rig, y), []);
        assert_eq!(row_fills(&rig, y), []);
        assert!(rig.frame(Vec::new()).iter().any(|t| t.0 == "3."));
    }

    #[test]
    fn mark_fits_the_number_column() {
        for (size, bar_width) in [(9.0, 2.25), (12.0, 3.0), (24.0, 6.0)] {
            for n in [1, 200, 12345] {
                let mut rig = Rig::new(n, size, 1.0);
                now_playing(&mut rig, n - 1, PlayerState::Playing);
                rig.scroll(n - 1, ScrollMode::Nearest);
                for state in [
                    PlayerState::Playing,
                    PlayerState::Paused,
                    PlayerState::Stopped,
                ] {
                    rig.app.state = state;
                    let texts = rig.frame(Vec::new());
                    let (top, bottom) = rig.inside(n - 1);
                    let case = format!("size {size}, {n} tracks, {state:?}");
                    let name = format!("t{:05}", n - 1);
                    let name = texts.iter().find(|t| t.0 == name).expect("the name").1;
                    let found = marks(&rig, (top + bottom) / 2.0);
                    assert!(found.len() > 1, "{case}: {found:?}");
                    let bar = found[0].1;
                    let mark = found[1..]
                        .iter()
                        .fold(Rect::NOTHING, |all, m| all.union(m.1));
                    assert_eq!(bar.width(), bar_width, "{case}");
                    assert!(bar.right() < mark.left(), "{case}: {bar:?} {mark:?}");
                    assert!(mark.right() < name.left(), "{case}: {mark:?} {name:?}");
                    assert!(mark.top() >= top && mark.bottom() <= bottom, "{case}");
                }
            }
        }
    }

    /// Line boxes of the text `text` in the last frame of `rig`.
    fn boxes(rig: &Rig, text: &str) -> Vec<Rect> {
        rig.shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::Shape::Text(t) if t.galley.text() == text => {
                    Some(t.galley.rect.translate(t.pos.to_vec2()))
                }
                _ => None,
            })
            .collect()
    }

    /// Checks the `copies` paintings of the number and the title of the last row of `n`: the
    /// number is whole, clear of the cursor outline at `left` and of the title. Their boxes.
    #[track_caller]
    fn whole_number(rig: &Rig, n: usize, left: f32, copies: usize, case: &str) -> (Rect, Rect) {
        let numbers = boxes(rig, &format!("{n}."));
        let titles = boxes(rig, &format!("t{:05}", n - 1));
        assert_eq!((numbers.len(), titles.len()), (copies, copies), "{case}");
        for (number, title) in numbers.iter().zip(&titles) {
            assert!(
                number.left() >= left + 1.0,
                "{case}: number at {}, row at {left}",
                number.left()
            );
            assert!(
                number.right() < title.left(),
                "{case}: {number:?} {title:?}"
            );
        }
        (numbers[0], titles[0])
    }

    /// Scrolls to the last row of `n` and lets every effect and the lens run out, in a few
    /// frames a second apart: `settle` would take 60 for each case.
    fn rest_at_end(rig: &mut Rig, n: usize) {
        for i in 0..6 {
            // Not on the first frame: after an undo the footer may still take its second row,
            // which makes the list lower.
            if i == 2 {
                rig.app.ui.scroll_to = Some((n - 1, ScrollMode::Nearest));
            }
            rig.time += 1.0;
            rig.frame(Vec::new());
        }
    }

    #[test]
    fn the_row_number_is_whole() {
        // egui's own fonts, then the monospace one 10 % wider.
        for scale in [1.0, 1.1] {
            for (zoom, n) in [0.75, 1.0, 2.0]
                .into_iter()
                .flat_map(|z| [9, 99, 999, 1000].map(|n| (z, n)))
            {
                let mut rig = Rig::new(n, 12.0, zoom);
                let mut fonts = egui::FontDefinitions::default();
                let mono = fonts.families[&egui::FontFamily::Monospace][0].clone();
                let data = fonts.font_data.get_mut(&mono).expect("the monospace font");
                std::sync::Arc::make_mut(data).tweak.scale = scale;
                rig.ctx.set_fonts(fonts);
                rig.settle();
                for size in 9..=24 {
                    let case = format!("font x{scale}, zoom {zoom}, {n} rows, size {size}");
                    // The size changes while the last row is in view.
                    rig.app.playlists[0].cursor = Some(n - 1);
                    rest_at_end(&mut rig, n);
                    rig.app.update_cfg(|c| c.playlist_text_size = size as f32);
                    // The first frame at the new size already has the new column.
                    rig.frame(Vec::new());
                    let row = RowMetrics::new(size as f32).height;
                    let outline = |rig: &Rig| {
                        let found = rig.shapes.iter().find_map(|c| match &c.shape {
                            egui::Shape::Rect(r)
                                if r.stroke_kind == egui::StrokeKind::Inside
                                    && r.stroke.width == 1.0
                                    && r.rect.height() == row =>
                            {
                                Some(r.rect.left())
                            }
                            _ => None,
                        });
                        found.expect("the cursor outline")
                    };
                    let first = whole_number(&rig, n, outline(&rig), 1, &case);
                    rest_at_end(&mut rig, n);
                    let left = outline(&rig);
                    let (number, title) = whole_number(&rig, n, left, 1, &case);
                    assert!(near(first.1.left(), title.left()), "{case}: {first:?}");

                    // The lens, over the row at rest.
                    rig.app.playlists[0].cursor = Some(n - 2);
                    press_key(&mut rig, Move::By(1));
                    rig.frame(Vec::new());
                    whole_number(&rig, n, left, 2, &format!("{case}, lens"));

                    // The ghost of the last row, then of every row of an emptied list.
                    for all in [false, true] {
                        rest_at_end(&mut rig, n);
                        if all {
                            rig.app.playlists[0].select_all();
                        } else {
                            rig.app.playlists[0].selected = [n - 1].into_iter().collect();
                        }
                        let ctx = rig.ctx.clone();
                        rig.app.dispatch(&ctx, Action::RemoveSelected);
                        rig.frame(Vec::new());
                        let case = format!("{case}, ghost, emptied {all}");
                        let ghost = whole_number(&rig, n, left, 1, &case);
                        assert!(near(ghost.0.left(), number.left()), "{case}: {ghost:?}");
                        assert!(near(ghost.1.left(), title.left()), "{case}: {ghost:?}");
                        rig.app.dispatch(&ctx, Action::UndoRemove);
                    }
                }
            }
        }
    }

    fn pointer(
        button: egui::PointerButton,
        pos: egui::Pos2,
        pressed: bool,
        modifiers: egui::Modifiers,
    ) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers,
        }
    }

    fn button(pos: egui::Pos2, pressed: bool) -> egui::Event {
        pointer(
            egui::PointerButton::Primary,
            pos,
            pressed,
            egui::Modifiers::NONE,
        )
    }

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() <= 1.0
    }

    #[test]
    fn harness_finds_the_list_top() {
        let mut rig = Rig::new(200, 12.0, 1.0);
        let top = rig.list().0;
        let first = rig.bands()[0];
        assert_eq!(first.0, 0);
        assert!(near(first.1, top), "{first:?}, list top {top}");
    }

    #[test]
    fn rows_and_clicks_agree() {
        for (size, zoom) in SIZES.into_iter().flat_map(|s| ZOOMS.map(|z| (s, z))) {
            let h = band(size);
            let mut rig = Rig::new(200, size, zoom);
            for scrolled in [false, true] {
                if scrolled {
                    rig.wheel(10.4 * h);
                    let part = (rig.offset() / h).fract();
                    assert!(part > 0.1 && part < 0.9, "offset {}", rig.offset());
                }
                let (top, offset) = (rig.list().0, rig.offset());
                let painted = rig.bands();
                assert!(painted.len() > 5, "{painted:?}");
                for &(i, t, _) in &painted {
                    assert!(
                        near(t, top + i as f32 * h - offset),
                        "size {size}, zoom {zoom}: row {i} at {t}, list top {top}, offset {offset}"
                    );
                }
                let whole = rig.whole();
                for (row, t, b) in [whole[0], whole[whole.len() / 2], whole[whole.len() - 1]] {
                    rig.click_selects(t + 2.0, row);
                    rig.click_selects(b - 2.0, row);
                }
            }
        }
    }

    #[test]
    fn scroll_and_page_show_the_row() {
        for (size, zoom) in SIZES.into_iter().flat_map(|s| ZOOMS.map(|z| (s, z))) {
            let h = band(size);
            let mut rig = Rig::new(200, size, zoom);
            for mode in [ScrollMode::Nearest, ScrollMode::Third] {
                for row in [150, 3, 199, 0] {
                    rig.scroll(row, mode);
                    rig.inside(row);
                }
            }
            assert_eq!(rig.offset(), 0.0);
            let (top, bottom) = rig.inside(0);
            rig.click_selects((top + bottom) / 2.0, 0);
            let whole = rig.whole().len();
            let (top, bottom) = rig.list();
            assert_eq!(whole, ((bottom - top) / h).floor() as usize);
            assert_eq!(rig.app.ui.playlist_page_rows, whole, "size {size}");
            let ctx = rig.ctx.clone();
            rig.app.dispatch(&ctx, Action::Cursor(Move::Page(1), false));
            // A page step keeps one row of the old page in view.
            assert_eq!(rig.app.playlists[0].cursor, Some(whole - 1), "size {size}");
            rig.settle();
            rig.inside(whole - 1);
        }
    }

    #[test]
    fn a_refilled_list_opens_at_its_top() {
        let refilled = || {
            let mut rig = Rig::new(200, 12.0, 1.0);
            rig.scroll(150, ScrollMode::Third);
            assert!(rig.offset() > 0.0);
            rig.app.clear_playlist(0);
            rig
        };
        // The removal effect has run to its end.
        let mut rig = refilled();
        rig.settle();
        rig.app.playlists[0].tracks = numbered(200);
        rig.frame(Vec::new());
        assert_eq!(rig.offset(), 0.0);
        rig.inside(0);

        // Still running: the empty list is only the ghosts of the old rows.
        let mut rig = refilled();
        rig.frame(Vec::new());
        rig.app.playlists[0].tracks = numbered(200);
        rig.frame(Vec::new());
        assert_eq!(rig.offset(), 0.0);
        rig.inside(0);

        // A scroll request set with the tracks wins.
        let mut rig = refilled();
        rig.settle();
        rig.app.playlists[0].tracks = numbered(200);
        rig.app.ui.scroll_to = Some((150, ScrollMode::Nearest));
        rig.frame(Vec::new());
        rig.inside(150);
    }

    #[test]
    fn drops_land_in_the_gap_under_the_pointer() {
        for (size, zoom) in SIZES.into_iter().flat_map(|s| ZOOMS.map(|z| (s, z))) {
            let h = band(size);
            let mut rig = Rig::new(8, size, zoom);
            // Source, target, share of the target's height, order after the drop.
            for (from, to, part, want) in [
                (1, 3, 0.25, [0, 2, 1, 3, 4, 5, 6, 7]),
                (1, 3, 0.75, [0, 2, 3, 1, 4, 5, 6, 7]),
                (4, 2, 0.25, [0, 1, 4, 2, 3, 5, 6, 7]),
                (4, 2, 0.75, [0, 1, 2, 4, 3, 5, 6, 7]),
            ] {
                rig.app.playlists[0].tracks = numbered(8);
                rig.app.playlists[0].select_none();
                rig.settle();
                let y = rig.inside(to).0 + part * h;
                rig.drag(from, y);
                rig.release(y);
                assert_eq!(rig.order(), want, "size {size}, zoom {zoom}");
            }
            // Below the last row of a short list.
            rig.app.playlists[0].tracks = numbered(3);
            rig.app.playlists[0].select_none();
            rig.settle();
            let y = rig.list().1 - h - 4.0;
            assert!(y > rig.inside(2).1, "not below the last row");
            rig.drag(0, y);
            rig.release(y);
            assert_eq!(rig.order(), [1, 2, 0], "size {size}, zoom {zoom}");

            // A drop in a list scrolled by a fraction of a row.
            rig.app.playlists[0].tracks = numbered(200);
            rig.app.playlists[0].select_none();
            rig.settle();
            rig.wheel(10.4 * h);
            let whole = rig.whole();
            let (from, to) = (whole[1].0, whole[3]);
            let y = to.1 + 0.75 * h;
            rig.drag(from, y);
            rig.release(y);
            assert_eq!(
                rig.order()[from..=to.0],
                [from + 1, to.0, from],
                "size {size}, zoom {zoom}"
            );

            // Held near the bottom, the list scrolls only within one row of the edge.
            for (above, scrolls) in [(h - 3.0, true), (h + 3.0, false)] {
                let mut rig = Rig::new(200, size, zoom);
                let y = rig.list().1 - above;
                rig.drag(1, y);
                let before = rig.offset();
                for _ in 0..10 {
                    rig.frame(Vec::new());
                }
                assert_eq!(
                    rig.offset() > before,
                    scrolls,
                    "size {size}, zoom {zoom}, {above} above the bottom: {before} to {}",
                    rig.offset()
                );
                rig.release(y);
            }
        }
    }

    #[test]
    fn size_change_keeps_the_row() {
        const CHANGES: [(f32, f32); 3] = [(12.0, 24.0), (24.0, 9.0), (9.0, 12.0)];
        for ((from, to), zoom) in CHANGES.into_iter().flat_map(|c| ZOOMS.map(|z| (c, z))) {
            let at = format!("{from} to {to}, zoom {zoom}");
            // A rig scrolled into the middle of the list.
            let scrolled = || {
                let mut rig = Rig::new(200, from, zoom);
                rig.wheel(40.4 * band(from));
                rig
            };
            // Cursor on the first, middle and last whole row.
            for which in 0..3 {
                let mut rig = scrolled();
                let (first, last) = rig.full_range();
                let row = [first, (first + last) / 2, last][which];
                let (t, b) = rig.inside(row);
                rig.click_selects((t + b) / 2.0, row);
                let from_top = (t + b) / 2.0 - rig.list().0;
                rig.resize_text(to);
                let (t, b) = rig.inside(row);
                if which == 1 {
                    // The row stays where it was.
                    let now = (t + b) / 2.0 - rig.list().0;
                    assert!(near(now, from_top), "{at}: {from_top} became {now}");
                }
                let whole = rig.whole();
                let other = whole.iter().find(|r| r.0 != row).unwrap();
                rig.click_selects((other.1 + other.2) / 2.0, other.0);
            }

            // Cursor and current track out of view: the top row stays on top.
            let mut rig = scrolled();
            rig.app.playlists[0].cursor = Some(150);
            rig.app.playlists[0].current = Some(160);
            let top_row = rig.offset() / band(from);
            rig.resize_text(to);
            let now = rig.offset() / band(to);
            assert!((now - top_row).abs() < 0.1, "{at}: {top_row} became {now}");

            // Cursor out of view: the current track keeps its row in view.
            let mut rig = scrolled();
            let last = rig.full_range().1;
            rig.app.playlists[0].cursor = Some(150);
            rig.app.playlists[0].current = Some(last);
            rig.resize_text(to);
            rig.inside(last);

            // The same change while another list is shown.
            let mut rig = scrolled();
            let row = rig.full_range().1;
            let (t, b) = rig.inside(row);
            rig.click_selects((t + b) / 2.0, row);
            let mut second = Playlist::new("Second");
            second.tracks = numbered(200);
            rig.app.playlists.push(second);
            rig.app.active = 1;
            rig.settle();
            rig.resize_text(to);
            rig.app.active = 0;
            rig.settle();
            rig.inside(row);
        }

        for zoom in ZOOMS {
            // At the end of the list no space is left below the last row.
            for from in [12.0, 24.0] {
                let mut rig = Rig::new(200, from, zoom);
                rig.scroll(199, ScrollMode::Nearest);
                rig.resize_text(9.0);
                let bottom = rig.inside(199).1;
                assert!(near(bottom, rig.list().1), "{from}, zoom {zoom}: {bottom}");
            }
        }
    }

    #[test]
    fn scroll_request_wins_over_a_size_change() {
        for zoom in ZOOMS {
            // Cursor in the middle of the view, then 12 to 24 with a request in the same frame.
            let run = |request: Option<(isize, ScrollMode)>| {
                let mut rig = Rig::new(200, 12.0, zoom);
                rig.wheel(40.4 * band(12.0));
                let whole = rig.whole();
                let (cursor, t, b) = whole[whole.len() / 2];
                rig.click_selects((t + b) / 2.0, cursor);
                let row = request.map(|(d, mode)| {
                    let row = cursor.saturating_add_signed(d);
                    rig.app.ui.scroll_to = Some((row, mode));
                    row
                });
                rig.resize_text(24.0);
                (rig, row)
            };
            let kept = run(None).0.offset();

            // In view under the converted offset: nothing moves. Judged against the old
            // offset, the row would look far below the view.
            let (rig, _) = run(Some((1, ScrollMode::Nearest)));
            assert_eq!(rig.offset(), kept, "zoom {zoom}");

            // Below the view: its row ends at the list bottom.
            let (mut rig, row) = run(Some((30, ScrollMode::Nearest)));
            let bottom = rig.inside(row.unwrap()).1;
            assert!(near(bottom, rig.list().1), "zoom {zoom}: {bottom}");

            // Above the view: its row starts at the list top.
            let (mut rig, row) = run(Some((-30, ScrollMode::Nearest)));
            let top = rig.inside(row.unwrap()).0;
            assert!(near(top, rig.list().0), "zoom {zoom}: {top}");

            // A third of the way down.
            let (mut rig, row) = run(Some((30, ScrollMode::Third)));
            let (list_top, list_bottom) = rig.list();
            let top = rig.inside(row.unwrap()).0;
            assert!(
                near(top, list_top + (list_bottom - list_top) / 3.0),
                "zoom {zoom}: {top} in {list_top}..{list_bottom}"
            );
        }
    }

    #[test]
    fn rows_stay_inside_a_low_list() {
        for (panel, zoom) in [144.0, 120.0]
            .into_iter()
            .flat_map(|p| ZOOMS.map(|z| (p, z)))
        {
            let at = format!("panel {panel}, zoom {zoom}");
            let mut rig = Rig::new(200, 24.0, zoom);
            rig.panel = panel;
            rig.settle();
            let list = rig.background();
            // Painted: nothing of a row shows below the list.
            let mut rows = 0;
            for c in &rig.shapes {
                if let egui::Shape::Text(t) = &c.shape
                    && row_of(t.galley.text()).is_some()
                {
                    let shown = c
                        .clip_rect
                        .intersect(t.galley.rect.translate(t.pos.to_vec2()));
                    if shown.is_positive() {
                        rows += 1;
                        assert!(
                            shown.bottom() <= list.bottom() + 0.5,
                            "{at}: {shown:?} under {list:?}"
                        );
                    }
                }
            }
            assert!(rows > 0, "{at}: no row painted");
            // Hit: a click near the top edge of a footer button selects no row.
            let add = rect_of(&rig.ink, "ADD");
            rig.app.playlists[0].cursor = None;
            // The button is 36 points high at size 24, its text centred in it.
            let edge = add.center().y - 17.0;
            assert!(edge > list.bottom(), "{at}: {add:?}, {list:?}");
            rig.click_at(edge);
            assert_eq!(rig.app.playlists[0].cursor, None, "{at}");
        }
    }

    #[test]
    fn edge_zones_meet_in_a_list_lower_than_two_rows() {
        for zoom in ZOOMS {
            let mut rig = Rig::new(200, 24.0, zoom);
            rig.panel = 120.0;
            rig.settle();
            let (top, bottom) = (rig.background().top(), rig.background().bottom());
            assert!(bottom - top < 2.0 * band(24.0), "{top}..{bottom}");
            // Held 10 points inside either edge: the list scrolls towards that edge.
            for (y, down) in [(bottom - 10.0, true), (top + 10.0, false)] {
                rig.scroll(100, ScrollMode::Nearest);
                // Row 100 ends at the list bottom.
                rig.drag_from(bottom - 17.0, y);
                let before = rig.offset();
                for _ in 0..5 {
                    rig.frame(Vec::new());
                }
                let after = rig.offset();
                assert!(
                    if down { after > before } else { after < before },
                    "zoom {zoom}, at {y} in {top}..{bottom}: {before} to {after}"
                );
                rig.release(y);
                rig.app.playlists[0].tracks = numbered(200);
                rig.app.playlists[0].select_none();
            }
        }
    }

    #[test]
    fn only_the_left_button_drags_rows() {
        let ordered: Vec<usize> = (0..20).collect();
        let target = |rig: &mut Rig| {
            let (top, bottom) = rig.inside(5);
            (top + bottom) / 2.0
        };
        for held in [egui::PointerButton::Secondary, egui::PointerButton::Middle] {
            let mut rig = Rig::new(20, 12.0, 1.0);
            rig.held = held;
            let y = target(&mut rig);
            rig.drag(1, y);
            rig.release(y);
            assert_eq!(rig.order(), ordered, "{held:?}: reordered");
            assert!(
                rig.app.playlists[0].selected.is_empty(),
                "{held:?}: selected"
            );
        }
        // The primary button still reorders.
        let mut rig = Rig::new(20, 12.0, 1.0);
        let y = target(&mut rig);
        rig.drag(1, y);
        rig.release(y);
        assert_ne!(rig.order(), ordered, "the primary drag did not reorder");
        // Another button pressed during a primary drag cancels it.
        let mut rig = Rig::new(20, 12.0, 1.0);
        let y = target(&mut rig);
        rig.drag(1, y);
        let at = pos2(212.0, y);
        rig.frame(vec![pointer(
            egui::PointerButton::Secondary,
            at,
            true,
            egui::Modifiers::NONE,
        )]);
        rig.frame(vec![pointer(
            egui::PointerButton::Secondary,
            at,
            false,
            egui::Modifiers::NONE,
        )]);
        rig.release(y);
        assert_eq!(rig.order(), ordered, "reordered after a second button");
    }

    #[test]
    fn escape_cancels_a_row_drag() {
        let ordered: Vec<usize> = (0..20).collect();
        let escape = || egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let target = |rig: &mut Rig| {
            let (top, bottom) = rig.inside(5);
            (top + bottom) / 2.0
        };
        // Escape in its own frame, then the release.
        let mut rig = Rig::new(20, 12.0, 1.0);
        let y = target(&mut rig);
        rig.drag(1, y);
        rig.frame(vec![escape()]);
        rig.release(y);
        assert_eq!(rig.order(), ordered, "escaped drag reordered");

        // Escape and the release in one frame.
        let mut rig = Rig::new(20, 12.0, 1.0);
        let y = target(&mut rig);
        rig.drag(1, y);
        rig.frame(vec![
            escape(),
            pointer(
                egui::PointerButton::Primary,
                pos2(212.0, y),
                false,
                egui::Modifiers::NONE,
            ),
        ]);
        rig.settle();
        assert_eq!(rig.order(), ordered, "escaped drag in one frame reordered");

        // A new drag after Escape still reorders.
        rig.drag(1, y);
        rig.release(y);
        assert_ne!(rig.order(), ordered, "a drag after Escape did not reorder");

        // Escape without a drag changes nothing.
        let mut rig = Rig::new(20, 12.0, 1.0);
        rig.app.playlists[0].select_none();
        rig.frame(vec![escape()]);
        rig.settle();
        assert_eq!(rig.order(), ordered, "Escape alone reordered");
        assert!(
            rig.app.playlists[0].selected.is_empty(),
            "Escape alone selected"
        );
    }

    #[test]
    fn edge_scroll_speed_does_not_follow_the_frame_rate() {
        for step in [1.0 / 60.0, 1.0 / 144.0] {
            for down in [true, false] {
                let mut rig = Rig::new(200, 12.0, 1.0);
                rig.step = step;
                rig.scroll(100, ScrollMode::Third);
                let (top, bottom) = rig.list();
                let middle = (top + bottom) / 2.0;
                let y = if down { bottom - 4.0 } else { top + 4.0 };
                rig.drag_from(middle, y);
                let before = rig.offset();
                let frames = (0.5 / step).round() as usize;
                for _ in 0..frames {
                    rig.frame(Vec::new());
                }
                let want = if down { 85.0 } else { -85.0 };
                let moved = rig.offset() - before;
                assert!(
                    (moved - want).abs() <= 6.0,
                    "step {step}, down {down}: moved {moved}, expected {want}"
                );
                rig.release(y);
            }
        }
    }

    /// The end of the wait for the window, as `sync_zoom` finds it before a frame.
    fn end_settling(rig: &mut Rig) {
        let ctx = rig.ctx.clone();
        let later = std::time::Instant::now() + std::time::Duration::from_secs(3);
        rig.app.sync_zoom(&ctx, later);
        assert!(!rig.app.window_settling());
    }

    /// A playlist saved 200 points high, grown to 312 by size 24, with the cursor on the fifth
    /// row in view and the size just reset: the window has not taken the smaller height yet.
    fn reset_in_a_grown_window() -> (Rig, usize) {
        let mut rig = Rig::new(200, 24.0, 1.0);
        rig.app
            .update_cfg(|c| c.window.h = Some(crate::ui::MAIN_H + 200.0));
        rig.panel = 312.0;
        rig.settle();
        end_settling(&mut rig);
        rig.wheel(40.0 * band(24.0));
        let row = rig.full_range().0 + 4;
        let (t, b) = rig.inside(row);
        rig.click_selects((t + b) / 2.0, row);
        rig.resize_text(12.0);
        assert!(rig.app.window_settling(), "no resize was asked for");
        rig.inside(row);
        (rig, row)
    }

    #[test]
    fn a_late_window_shrink_keeps_the_row() {
        // The frame that brings the new height also ends the wait.
        let (mut rig, row) = reset_in_a_grown_window();
        rig.panel = 200.0;
        end_settling(&mut rig);
        rig.settle();
        rig.inside(row);

        // The window shrinks in two steps while the wait goes on.
        let (mut rig, row) = reset_in_a_grown_window();
        for panel in [250.0, 200.0] {
            rig.panel = panel;
            rig.settle();
            rig.inside(row);
        }

        // After the wait a resize by the user moves nothing.
        let (mut rig, _) = reset_in_a_grown_window();
        end_settling(&mut rig);
        rig.settle();
        let offset = rig.offset();
        rig.panel = 140.0;
        rig.settle();
        assert_eq!(rig.offset(), offset);
    }

    #[test]
    fn scrolling_wins_over_the_kept_row() {
        // A scroll by the user while the window settles: the shrink leaves it alone.
        let (mut rig, row) = reset_in_a_grown_window();
        rig.wheel(340.0);
        let offset = rig.offset();
        assert!(offset > (row + 1) as f32 * band(12.0), "{offset}");
        rig.panel = 200.0;
        rig.settle();
        assert_eq!(rig.offset(), offset);

        // A scroll request while the window settles: its row is the one kept in view.
        let (mut rig, _) = reset_in_a_grown_window();
        rig.scroll(100, ScrollMode::Nearest);
        rig.inside(100);
        rig.panel = 200.0;
        rig.settle();
        rig.inside(100);
    }

    #[test]
    fn long_numbers_at_24() {
        for (n, zoom) in [1000, 12345]
            .into_iter()
            .flat_map(|n| ZOOMS.map(|z| (n, z)))
        {
            let mut rig = Rig::new(n, 24.0, zoom);
            rig.scroll(n - 1, ScrollMode::Nearest);
            rig.inside(n - 1);
            let number = rect_of(&rig.ink, &format!("{n}."));
            let name = rect_of(&rig.ink, &format!("t{:05}", n - 1));
            // The list starts 8 points into the panel.
            assert!(number.left() >= 7.5, "{n}, zoom {zoom}: {number:?}");
            assert!(
                number.right() < name.left(),
                "{n}, zoom {zoom}: {number:?} over {name:?}"
            );
        }
    }

    /// Hour long `numbered` tracks.
    fn hours(n: usize) -> Vec<Track> {
        let mut tracks = numbered(n);
        for t in &mut tracks {
            t.duration_ms = Some(3_600_000);
        }
        tracks
    }

    /// `numbered`, each four minutes long.
    fn minutes(n: usize) -> Vec<Track> {
        let mut tracks = numbered(n);
        for t in &mut tracks {
            t.duration_ms = Some(240_000);
        }
        tracks
    }

    /// Stored list height of one panel of `size` points, settled.
    fn list_height(app: &mut App, ctx: &egui::Context, size: egui::Vec2) -> f32 {
        frames(app, ctx, size, 3).drop_without_applying_deltas();
        let id = list_id(&app.playlists[app.active]).with("view");
        ctx.data(|d| d.get_temp::<(f32, f32, f32)>(id))
            .expect("the list was shown")
            .1
    }

    #[test]
    fn footer_rows_ignore_selection_and_progress() {
        let (mut app, _ports) = App::for_test(crate::config::Config::default(), None);
        app.playlists = vec![Playlist::new("Default")];
        app.active = 0;
        let ctx = egui::Context::default();
        app.theme.apply(&ctx);
        for size in 9..=24 {
            let k = size as f32 / PLAYLIST_TEXT_DEFAULT;
            ctx.run_ui(Default::default(), |ui| {
                scale_style(ui, k);
                for n in [0, 3, 1000] {
                    let mut pl = Playlist::new("P");
                    pl.tracks = hours(n);
                    for room in (0..3000).step_by(5).map(|r| r as f32) {
                        let at = format!("size {size}, {n} tracks, room {room}");
                        let rows =
                            |pl: &Playlist, dl| footer_rows(k, footer_need(ui, pl, k, dl), room);
                        let bare = rows(&pl, None);
                        let loading = rows(&pl, Some("DL 1"));
                        assert!(bare <= loading, "{at}");
                        for selected in [0, n.min(1), n] {
                            let mut pl = pl.clone();
                            pl.selected = (0..selected).collect();
                            assert_eq!(rows(&pl, None), bare, "{at}, {selected} selected");
                            for dl in ["DL 1", "DL 42%", "DL 100% +2"] {
                                assert_eq!(rows(&pl, Some(dl)), loading, "{at}, {dl}");
                            }
                        }
                        if size <= 12 || room >= 2500.0 {
                            assert_eq!((bare, loading), (1, 1), "{at}");
                        }
                    }
                }
            })
            .drop_without_applying_deltas();
        }

        // In the panel: neither the selection nor a width dragged back and forth flips it.
        app.playlists[0].tracks = hours(1000);
        app.update_cfg(|c| c.playlist_text_size = 24.0);
        let widths: Vec<f32> = (6..=28).map(|w| 50.0 * w as f32).collect();
        let heights = |app: &mut App, widths: &[f32]| -> Vec<f32> {
            widths
                .iter()
                .map(|&w| list_height(app, &ctx, vec2(w, 400.0)))
                .collect()
        };
        let none = heights(&mut app, &widths);
        app.playlists[0].select_all();
        assert_eq!(heights(&mut app, &widths), none);
        app.playlists[0].select_none();
        let mut back: Vec<f32> = widths.iter().rev().copied().collect();
        back = heights(&mut app, &back);
        back.reverse();
        assert_eq!(back, none);
        let changes = none.windows(2).filter(|w| w[0] != w[1]).count();
        assert_eq!(changes, 1, "{none:?}");

        // The computed end of the menus is where LIST ends.
        for size in [9.0, 12.0, 18.0, 24.0] {
            app.update_cfg(|c| c.playlist_text_size = size);
            let k = size / PLAYLIST_TEXT_DEFAULT;
            let out = frames(&mut app, &ctx, vec2(560.0, 400.0), 3);
            let list = rect_of(&line_boxes(&out), "LIST");
            out.drop_without_applying_deltas();
            let mut computed = 0.0;
            ctx.run_ui(Default::default(), |ui| {
                scale_style(ui, k);
                computed = 8.0 + menus_width(ui, FOOTER_GAP * k) - FOOTER_GAP * k;
            })
            .drop_without_applying_deltas();
            let painted = list.right() + ctx.global_style().spacing.button_padding.x * k;
            assert!(
                (painted - computed).abs() <= 1.0,
                "size {size}: {painted} and {computed}"
            );
        }
    }

    #[test]
    fn second_row_takes_list_height() {
        let mut cfg = crate::config::Config::default();
        cfg.download.folder = Some(crate::config::test_dir("second-row-dl"));
        let (mut app, _ports) = App::for_test(cfg, None);
        app.playlists = vec![Playlist::new("Default")];
        app.active = 0;
        app.playlists[0].tracks = hours(3);
        app.playlists[0].selected.insert(0);
        app.update_cfg(|c| c.playlist_text_size = 24.0);
        let ctx = egui::Context::default();
        app.theme.apply(&ctx);
        let one = list_height(&mut app, &ctx, vec2(2000.0, 400.0));
        let two = list_height(&mut app, &ctx, vec2(560.0, 400.0));
        assert_eq!(one - two, 42.0);

        app.start_download("https://e/x", false);
        app.playlists[0].select_none();
        // 560 has room for the label right of the menus, 430 has not.
        for (width, above) in [(2000.0, true), (560.0, true), (430.0, false)] {
            let size = vec2(width, 400.0);
            let out = frames(&mut app, &ctx, size, 3);
            let texts = line_boxes(&out);
            out.drop_without_applying_deltas();
            let panel = Rect::from_min_size(egui::Pos2::ZERO, size).shrink2(vec2(8.0, 4.0));
            let add = rect_of(&texts, "ADD");
            let label = rect_of(&texts, "DL 1");
            let info = texts
                .iter()
                .find(|(t, _)| t.contains("tracks"))
                .expect("the totals are painted")
                .1;
            for r in [add, label, info] {
                assert!(panel.contains_rect(r), "width {width}: {r:?}");
            }
            let first_row = |r: Rect| (r.center().y - add.center().y).abs() <= 6.0;
            assert_eq!(first_row(label), above, "width {width}: {label:?}, {add:?}");
            assert_eq!(first_row(info), width == 2000.0, "width {width}: {info:?}");

            // A click on the label opens the Downloads window.
            app.ui.modals.jobs_open = false;
            let pos = label.center();
            for events in [
                vec![egui::Event::PointerMoved(pos)],
                vec![button(pos, true)],
                vec![button(pos, false)],
            ] {
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)),
                    events,
                    ..Default::default()
                };
                ctx.run_ui(input, |ui| show(&mut app, ui))
                    .drop_without_applying_deltas();
            }
            assert!(app.ui.modals.jobs_open, "width {width}");
        }
    }

    #[test]
    fn low_window_keeps_one_footer_row() {
        for zoom in ZOOMS {
            let mut rig = Rig::new(200, 24.0, zoom);
            rig.panel = 144.0;
            let texts = rig.settle();
            let panel = Rect::from_min_max(pos2(8.0, 4.0), pos2(552.0, 140.0));
            let add = rect_of(&texts, "ADD");
            let info = texts
                .iter()
                .find(|(t, _)| t.contains("tracks"))
                .expect("the totals are painted")
                .1;
            assert!(panel.contains_rect(add), "{add:?}");
            assert!(panel.contains_rect(info), "{info:?}");
            assert!((info.center().y - add.center().y).abs() <= 6.0, "{info:?}");
            assert!(rig.view().1 >= 40.0, "{:?}", rig.view());

            // The hint of an empty list is cut at the list.
            rig.app.playlists[0].tracks.clear();
            rig.settle();
            let list = rig.background();
            let (hint, clip) = rig
                .shapes
                .iter()
                .find_map(|c| match &c.shape {
                    egui::Shape::Text(t) if t.galley.text().starts_with("Empty") => {
                        Some((t.galley.rect.translate(t.pos.to_vec2()), c.clip_rect))
                    }
                    _ => None,
                })
                .expect("the hint is painted");
            assert!(hint.height() > list.height(), "{hint:?} fits {list:?}");
            assert!(
                clip.top() >= list.top() - 0.5 && clip.bottom() <= list.bottom() + 0.5,
                "zoom {zoom}: {clip:?} leaves {list:?}"
            );
        }
    }

    /// Clicks `button` at `pos`; the texts once the panel has settled.
    fn click_button(
        rig: &mut Rig,
        pos: egui::Pos2,
        button: egui::PointerButton,
    ) -> Vec<(String, Rect)> {
        rig.time += 1.0;
        rig.frame(vec![egui::Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            rig.frame(vec![egui::Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }]);
        }
        rig.settle()
    }

    /// Opens the menu of the footer button, tab or row painted as `name`.
    fn open_menu(rig: &mut Rig, name: &str) -> Vec<(String, Rect)> {
        let texts = rig.settle();
        let button = if MENUS.contains(&name) {
            egui::PointerButton::Primary
        } else {
            egui::PointerButton::Secondary
        };
        click_button(rig, rect_of(&texts, name).center(), button)
    }

    #[test]
    fn tall_menu_scrolls_inside_the_window() {
        const ENTRIES: [&str; 6] = [
            "Sort by title",
            "Sort by artist",
            "Sort by album",
            "Sort by path",
            "Reverse",
            "Randomize",
        ];
        for zoom in ZOOMS {
            let mut rig = Rig::new(200, 24.0, zoom);
            let inside = |rig: &Rig, texts: &[(String, Rect)]| -> Vec<&str> {
                let window = Rect::from_min_size(egui::Pos2::ZERO, vec2(560.0, rig.panel));
                let shown: Vec<_> = texts
                    .iter()
                    .filter(|(t, _)| ENTRIES.contains(&t.as_str()))
                    .collect();
                for (t, r) in &shown {
                    assert!(window.contains_rect(*r), "zoom {zoom}: {t} at {r:?}");
                }
                ENTRIES
                    .into_iter()
                    .filter(|e| shown.iter().any(|(t, _)| t == e))
                    .collect()
            };
            // Lower than the six entries.
            rig.panel = 220.0;
            let texts = open_menu(&mut rig, "MISC");
            let top = inside(&rig, &texts);
            assert!(top.contains(&"Sort by title"), "{top:?}");
            assert!(!top.contains(&"Randomize"), "{top:?}");

            let over = rect_of(&texts, "Sort by album").center();
            rig.frame(vec![egui::Event::PointerMoved(over)]);
            rig.frame(vec![egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, -600.0),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            }]);
            let texts = rig.settle();
            let end = inside(&rig, &texts);
            assert!(end.contains(&"Randomize"), "zoom {zoom}: {end:?}");
            let before = rig.order();
            let pos = rect_of(&texts, "Randomize").center();
            click_button(&mut rig, pos, egui::PointerButton::Primary);
            assert_ne!(rig.order(), before, "zoom {zoom}");

            // A high window shows every entry, from the first one.
            rig.panel = 900.0;
            let texts = open_menu(&mut rig, "MISC");
            assert_eq!(inside(&rig, &texts), ENTRIES, "zoom {zoom}");
            let first = rect_of(&texts, "Sort by title");
            rig.frame(vec![egui::Event::PointerMoved(first.center())]);
            rig.frame(vec![egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, -600.0),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            }]);
            assert_eq!(
                rect_of(&rig.settle(), "Sort by title"),
                first,
                "zoom {zoom}"
            );
        }
    }

    #[test]
    fn menu_reopens_at_its_top() {
        for zoom in ZOOMS {
            let mut rig = Rig::new(200, 24.0, zoom);
            let sorted = rig.order();
            // Lower than the six entries of MISC.
            rig.panel = 220.0;
            let texts = open_menu(&mut rig, "MISC");
            let menu = menu_area(&rig, &texts, "Sort by title");
            let pos = reach(&mut rig, menu, "Randomize", "MISC").center();
            // The menu stays where it was scrolled to while it is open.
            rig.settle();
            assert!(wholly_shown(&rig, "Sort by title").is_none(), "zoom {zoom}");
            assert!(wholly_shown(&rig, "Randomize").is_some(), "zoom {zoom}");
            click_button(&mut rig, pos, egui::PointerButton::Primary);
            assert_ne!(rig.order(), sorted, "zoom {zoom}");

            open_menu(&mut rig, "MISC");
            let first = wholly_shown(&rig, "Sort by title");
            let pos = first
                .unwrap_or_else(|| panic!("zoom {zoom}: the menu opened scrolled"))
                .center();
            click_button(&mut rig, pos, egui::PointerButton::Primary);
            assert_eq!(rig.order(), sorted, "zoom {zoom}");
        }
    }

    #[test]
    fn menus_follow_the_size() {
        // What opens each menu, and one of its entries.
        const OPENERS: [(&str, &str); 8] = [
            ("Default", "Rename…"),
            ("t00000", "Play"),
            ("ADD", "Type a path…"),
            // Disabled: there is no download.
            ("ADD", "Downloads…"),
            ("REM", "Crop (keep selected)"),
            ("SEL", "Select none"),
            ("MISC", "Reverse"),
            ("LIST", "New…"),
        ];
        for (opener, entry) in OPENERS {
            let [small, large] = [12.0, 24.0].map(|size| {
                let mut rig = Rig::new(3, size, 1.0);
                rig.panel = 900.0;
                let before = rig.ctx.global_style();
                let texts = open_menu(&mut rig, opener);
                assert!(rig.ctx.global_style() == before, "{opener}: style changed");
                let found = rect_of(&texts, entry);
                // As wide as its content, not as the window.
                let menu = rig
                    .ctx
                    .memory(|m| m.layer_id_at(found.center()))
                    .and_then(|l| rig.ctx.memory(|m| m.area_rect(l.id)))
                    .expect("the menu's area");
                assert!(menu.width() < 540.0, "{opener}, size {size}: {menu:?}");
                found.height()
            });
            assert!(
                (large - 2.0 * small).abs() <= 1.0,
                "{opener}: {small} and {large}"
            );
        }

        let [small, large] = [12.0, 24.0].map(|size| {
            let mut rig = Rig::new(3, size, 1.0);
            let pos = rect_of(&rig.settle(), "+").center();
            rig.frame(vec![egui::Event::PointerMoved(pos)]);
            // The pointer rests past the tooltip delay.
            rig.time += 2.0;
            let texts = rig.settle();
            rect_of(&texts, "New playlist").height()
        });
        assert!(
            (large - 2.0 * small).abs() <= 1.0,
            "tooltip: {small} and {large}"
        );
    }

    #[test]
    fn row_menu_with_a_long_path_fits_a_low_window() {
        for zoom in ZOOMS {
            let mut rig = Rig::new(3, 24.0, zoom);
            let path = format!("/nonexistent/{}/end.mp3", "long folder name/".repeat(45));
            rig.app.playlists[0].tracks[0].path = path.clone().into();
            rig.panel = 300.0;
            let texts = open_menu(&mut rig, "t00000");
            let window = Rect::from_min_size(egui::Pos2::ZERO, vec2(560.0, 300.0));
            let over = rect_of(&texts, "Play").center();
            rig.frame(vec![egui::Event::PointerMoved(over)]);
            rig.frame(vec![egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, -2000.0),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            }]);
            let texts = rig.settle();
            let play = texts.iter().any(|(t, _)| t == "Play");
            assert!(!play, "zoom {zoom}: the menu did not scroll");
            // The path wraps and ends inside the window.
            let shown = rig
                .shapes
                .iter()
                .find_map(|c| match &c.shape {
                    egui::Shape::Text(t) if t.galley.text() == path => {
                        Some((t.galley.rect.translate(t.pos.to_vec2()), c.clip_rect))
                    }
                    _ => None,
                })
                .expect("the path is painted");
            let (text, clip) = shown;
            assert!(window.contains_rect(clip), "zoom {zoom}: {clip:?}");
            assert!(
                text.right() <= window.right() && text.bottom() <= window.bottom(),
                "zoom {zoom}: {text:?}"
            );

            // A high window shows the whole menu, higher than egui's default for a new popup.
            rig.panel = 900.0;
            // The open menu covers the row.
            rig.frame(vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }]);
            let texts = open_menu(&mut rig, "t00000");
            let play = rect_of(&texts, "Play");
            let (text, clip) = rig
                .shapes
                .iter()
                .find_map(|c| match &c.shape {
                    egui::Shape::Text(t) if t.galley.text() == path => {
                        Some((t.galley.rect.translate(t.pos.to_vec2()), c.clip_rect))
                    }
                    _ => None,
                })
                .expect("the path is painted");
            assert!(
                text.bottom() - play.top() > 450.0,
                "zoom {zoom}: {play:?} {text:?}"
            );
            assert!(
                clip.contains_rect(text),
                "zoom {zoom}: {text:?} cut to {clip:?}"
            );
        }
    }

    /// Where `text` is painted, when all of it shows: inside its clip rect and the window.
    fn wholly_shown(rig: &Rig, text: &str) -> Option<Rect> {
        let window = Rect::from_min_size(egui::Pos2::ZERO, vec2(560.0, rig.panel));
        rig.shapes.iter().find_map(|c| match &c.shape {
            egui::Shape::Text(t) if t.galley.text() == text => {
                let line = t.galley.rect.translate(t.pos.to_vec2());
                (window.contains_rect(line) && c.clip_rect.contains_rect(line)).then_some(line)
            }
            _ => None,
        })
    }

    /// Turns the wheel over the open menu `menu` until `entry` shows wholly; where it is then.
    #[track_caller]
    fn reach(rig: &mut Rig, menu: Rect, entry: &str, at: &str) -> Rect {
        for _ in 0..40 {
            if let Some(found) = wholly_shown(rig, entry) {
                return found;
            }
            rig.frame(vec![egui::Event::PointerMoved(menu.center())]);
            rig.frame(vec![egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, -40.0),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            }]);
            rig.settle();
        }
        panic!("{at}: {entry} cannot be brought into the window");
    }

    /// Backgrounds in the hover colour under `pos` that fit in the menu `menu`. The selected tab
    /// or row behind the menu has that colour too, so only the change under the pointer counts.
    fn highlights(rig: &Rig, menu: Rect, pos: egui::Pos2) -> usize {
        let fill = rig.app.theme.selection;
        rig.shapes
            .iter()
            .filter(|c| match &c.shape {
                egui::Shape::Rect(r) => {
                    r.fill == fill
                        && r.rect.contains(pos)
                        && c.clip_rect.contains(pos)
                        && menu.expand(2.0).contains_rect(r.rect)
                }
                _ => false,
            })
            .count()
    }

    /// The area of the menu just opened, found through its entry `first`.
    #[track_caller]
    fn menu_area(rig: &Rig, texts: &[(String, Rect)], first: &str) -> Rect {
        let at = rect_of(texts, first).center();
        rig.ctx
            .memory(|m| m.layer_id_at(at))
            .and_then(|l| rig.ctx.memory(|m| m.area_rect(l.id)))
            .expect("the menu's area")
    }

    #[test]
    fn every_menu_entry_is_reachable() {
        // What opens each menu, and its entries from the top.
        const MENU_ENTRIES: [(&str, &[&str]); 7] = [
            ("Default", &["Rename…", "Delete"]),
            (
                "t00000",
                &[
                    "Play",
                    "Queue / unqueue",
                    "File info",
                    "Copy path",
                    "Open folder",
                    "Remove selected",
                ],
            ),
            (
                "ADD",
                &[
                    "Add files…",
                    "Add folder…",
                    "Type a path…",
                    "Download URL…",
                    "Downloads…",
                    "Whole library",
                ],
            ),
            (
                "REM",
                &[
                    "Remove selected",
                    "Crop (keep selected)",
                    "Remove missing files",
                    "Remove duplicates",
                    "Remove duplicate songs (tags)",
                    "Clear playlist",
                ],
            ),
            ("SEL", &["Select all", "Select none", "Invert selection"]),
            (
                "MISC",
                &[
                    "Sort by title",
                    "Sort by artist",
                    "Sort by album",
                    "Sort by path",
                    "Reverse",
                    "Randomize",
                ],
            ),
            (
                "LIST",
                &[
                    "New…",
                    "Rename…",
                    "Import M3U…",
                    "Export M3U…",
                    "Delete playlist",
                ],
            ),
        ];
        let folder = crate::config::test_dir("menu-reach-dl");
        let long = format!("/nonexistent/{}/end.mp3", "long folder name/".repeat(45));
        for (size, zoom) in SIZES.into_iter().flat_map(|s| ZOOMS.map(|z| (s, z))) {
            // The minimum is that of the section; the panel's border takes 2 of it.
            let mut heights = vec![300.0, min_height(size) - 2.0];
            // Lower than the text needs: at 24 most menus have to scroll.
            if size == 24.0 {
                heights.push(144.0);
            }
            for height in heights {
                let open = |name: &str, first: &str| {
                    let mut rig = Rig::new(3, size, zoom);
                    rig.app.playlists[0].tracks[0].path = long.clone().into();
                    // "Downloads…" is enabled only with a download.
                    rig.app
                        .update_cfg(|c| c.download.folder = Some(folder.clone()));
                    rig.app.start_download("https://e/x", false);
                    // "Crop (keep selected)" is enabled only with a selection.
                    if name == "REM" {
                        rig.app.playlists[0].selected.insert(0);
                    }
                    rig.panel = height;
                    let texts = open_menu(&mut rig, name);
                    let menu = menu_area(&rig, &texts, first);
                    (rig, menu)
                };
                let at = format!("size {size}, zoom {zoom}, height {height}");
                let mut scrolled = 0;
                for (name, entries) in MENU_ENTRIES {
                    let at = format!("{at}, {name}");
                    let (mut rig, menu) = open(name, entries[0]);
                    let hidden = |e: &&str| wholly_shown(&rig, e).is_none();
                    scrolled += usize::from(entries.iter().any(hidden));
                    for entry in entries {
                        let pos = reach(&mut rig, menu, entry, &at).center();
                        assert_key_whole(&rig, entry, &at);
                        rig.frame(vec![egui::Event::PointerGone]);
                        rig.frame(Vec::new());
                        let unlit = highlights(&rig, menu, pos);
                        rig.frame(vec![egui::Event::PointerMoved(pos)]);
                        rig.frame(Vec::new());
                        assert_eq!(highlights(&rig, menu, pos), unlit + 1, "{at}: {entry}");
                    }
                }
                if height == 144.0 {
                    assert!(scrolled >= 4, "{at}: only {scrolled} menus had to scroll");
                }

                let (mut rig, menu) = open("MISC", "Sort by title");
                let pos = reach(&mut rig, menu, "Reverse", &at).center();
                click_button(&mut rig, pos, egui::PointerButton::Primary);
                assert_eq!(rig.order(), [2, 1, 0], "{at}");

                let (mut rig, menu) = open("SEL", "Select all");
                let pos = reach(&mut rig, menu, "Select all", &at).center();
                assert!(rig.app.playlists[0].selected.is_empty(), "{at}");
                click_button(&mut rig, pos, egui::PointerButton::Primary);
                assert_eq!(rig.app.playlists[0].selected.len(), 3, "{at}");
            }
        }
    }

    #[test]
    fn crop_needs_a_selection() {
        let mut rig = Rig::new(3, 12.0, 1.0);
        let texts = open_menu(&mut rig, "REM");
        click_button(
            &mut rig,
            rect_of(&texts, "Crop (keep selected)").center(),
            egui::PointerButton::Primary,
        );
        assert_eq!(rig.app.playlists[0].tracks.len(), 3);

        // Close the menu and select row 1.
        rig.frame(vec![egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        rig.app.playlists[0].selected.insert(1);
        let texts = open_menu(&mut rig, "REM");
        click_button(
            &mut rig,
            rect_of(&texts, "Crop (keep selected)").center(),
            egui::PointerButton::Primary,
        );
        assert_eq!(rig.order(), [1]);
    }

    /// The key that belongs at the right of the entry `name` of the row and footer menus.
    fn key_on(name: &str) -> Option<String> {
        let action = match name {
            "Play" => Action::PlaySelected,
            "Queue / unqueue" => Action::EnqueueSelected,
            "File info" => Action::FileInfo,
            "Remove selected" => Action::RemoveSelected,
            "Add files…" => Action::AddFiles,
            "Download URL…" => Action::DownloadUrl,
            "Select all" => Action::SelectAll,
            _ => return None,
        };
        Some(key_of(action))
    }

    /// Every painted shape of `text`: its line, its clip rect and the shape itself.
    fn lines_of<'a>(
        rig: &'a Rig,
        text: &'a str,
    ) -> impl Iterator<Item = (Rect, Rect, &'a egui::epaint::TextShape)> {
        rig.shapes.iter().filter_map(move |c| match &c.shape {
            egui::Shape::Text(t) if t.galley.text() == text => {
                Some((t.galley.rect.translate(t.pos.to_vec2()), c.clip_rect, t))
            }
            _ => None,
        })
    }

    /// The key beside the entry `name` of the open menu is painted whole and inside the
    /// window, and the name is not cut short.
    #[track_caller]
    fn assert_key_whole(rig: &Rig, name: &str, at: &str) {
        let Some(key) = key_on(name) else {
            return;
        };
        let (line, _, text) = lines_of(rig, name).next().expect("the name is painted");
        assert!(!text.galley.elided, "{at}: {name} is cut");
        let window = Rect::from_min_size(egui::Pos2::ZERO, vec2(rig.width, rig.panel));
        let beside =
            lines_of(rig, &key).find(|(k, ..)| k.top() < line.bottom() && k.bottom() > line.top());
        let (shown, clip, text) = beside.unwrap_or_else(|| panic!("{at}: {name} has no {key}"));
        assert!(!text.galley.elided, "{at}: {key} is cut");
        assert!(
            window.contains_rect(shown) && clip.contains_rect(shown),
            "{at}: {key} at {shown:?}"
        );
        assert!(shown.left() > line.right(), "{at}: {name} runs into {key}");
    }

    #[test]
    fn narrow_menu_wraps_the_name_and_keeps_the_key() {
        const MENUS: [(&str, &[&str]); 4] = [
            (
                "t00000",
                &[
                    "Play",
                    "Queue / unqueue",
                    "File info",
                    "Copy path",
                    "Open folder",
                    "Remove selected",
                ],
            ),
            ("ADD", &["Add files…", "Download URL…"]),
            ("REM", &["Remove selected"]),
            ("SEL", &["Select all"]),
        ];
        for zoom in [1.0, 2.0] {
            let mut wrapped = 0;
            for (menu, entries) in MENUS {
                let mut rig = Rig::new(3, 24.0, zoom);
                rig.width = 200.0;
                rig.panel = 900.0;
                open_menu(&mut rig, menu);
                for entry in entries {
                    assert_key_whole(&rig, entry, &format!("zoom {zoom}, {menu}"));
                    let (_, _, text) = lines_of(&rig, entry).next().expect("painted");
                    wrapped += usize::from(text.galley.rows.len() > 1);
                }
            }
            assert!(wrapped > 0, "zoom {zoom}: no menu was narrow");
        }
    }

    #[test]
    fn menu_keys_stand_at_the_right_edge() {
        const MENUS: [(&str, &[&str]); 6] = [
            (
                "t00000",
                &[
                    "Play",
                    "Queue / unqueue",
                    "File info",
                    "Copy path",
                    "Open folder",
                    "Remove selected",
                ],
            ),
            (
                "ADD",
                &[
                    "Add files…",
                    "Add folder…",
                    "Type a path…",
                    "Download URL…",
                    "Downloads…",
                    "Whole library",
                ],
            ),
            (
                "REM",
                &[
                    "Remove selected",
                    "Crop (keep selected)",
                    "Remove duplicate songs (tags)",
                    "Clear playlist",
                ],
            ),
            ("SEL", &["Select all", "Select none", "Invert selection"]),
            ("MISC", &["Sort by title", "Randomize"]),
            ("LIST", &["New…", "Delete playlist"]),
        ];
        let keys: Vec<String> = MENUS
            .iter()
            .flat_map(|(_, entries)| entries.iter().filter_map(|e| key_on(e)))
            .collect();
        for (size, (menu, entries)) in [12.0, 24.0].into_iter().flat_map(|s| MENUS.map(|m| (s, m)))
        {
            let at = format!("size {size}, {menu}");
            let mut rig = Rig::new(3, size, 1.0);
            rig.panel = 900.0;
            let texts = open_menu(&mut rig, menu);
            let area = menu_area(&rig, &texts, entries[0]);
            for (t, _) in &texts {
                let named = keys.iter().any(|k| t.contains(&format!("({k})")));
                assert!(!named, "{at}: {t}");
            }
            let mut lefts = Vec::new();
            let mut rights = Vec::new();
            for entry in entries {
                let (line, ..) = lines_of(&rig, entry).next().expect("the name is painted");
                lefts.push(line.left());
                let Some(key) = key_on(entry) else {
                    continue;
                };
                assert_key_whole(&rig, entry, &at);
                let (shown, ..) = lines_of(&rig, &key)
                    .find(|(k, ..)| (k.center().y - line.center().y).abs() < 1.0)
                    .unwrap_or_else(|| panic!("{at}: {entry} has no {key}"));
                // The entry's rect is what lights up under the pointer.
                let pos = line.center();
                rig.frame(vec![egui::Event::PointerMoved(pos)]);
                rig.frame(Vec::new());
                let fill = rig.app.theme.selection;
                let lit = rig.shapes.iter().rev().find_map(|c| match &c.shape {
                    egui::Shape::Rect(r)
                        if r.fill == fill && r.rect.contains(pos) && area.contains_rect(r.rect) =>
                    {
                        Some(r.rect)
                    }
                    _ => None,
                });
                let lit = lit.unwrap_or_else(|| panic!("{at}: {entry} does not light up"));
                // The name stands the button's padding in from the left.
                let pad = line.left() - lit.left();
                assert!(
                    (lit.right() - pad - shown.right()).abs() <= 0.5,
                    "{at}: {key} ends at {}, {entry} at {}",
                    shown.right(),
                    lit.right()
                );
                rights.push(shown.right());
                rig.frame(vec![egui::Event::PointerGone]);
                rig.frame(Vec::new());
            }
            for edges in [lefts, rights] {
                let off = edges.iter().any(|&x| (x - edges[0]).abs() > 0.5);
                assert!(!off, "{at}: {edges:?}");
            }
        }
    }

    #[test]
    fn disabled_entry_dims_its_key_with_its_name() {
        let mut rig = Rig::new(3, 12.0, 1.0);
        rig.panel = 900.0;
        rig.app.open_dialog(Purpose::AddFiles);
        assert!(rig.app.dialog_open());
        open_menu(&mut rig, "ADD");
        let look = |name: &str| {
            let (_, _, t) = lines_of(&rig, name).next().expect("painted");
            (t.fallback_color, t.opacity_factor)
        };
        let key = key_of(Action::AddFiles);
        assert_eq!(look("Add files…"), look(&key));
        assert_ne!(look("Add files…"), look("Type a path…"));
    }

    #[test]
    fn footer_buttons_say_what_they_hold() {
        /// The pointer goes to `pos` and rests past the tooltip delay.
        fn rest(rig: &mut Rig, pos: egui::Pos2) -> Vec<(String, Rect)> {
            rig.frame(vec![egui::Event::PointerMoved(pos)]);
            rig.time += 2.0;
            rig.settle()
        }
        fn hints(texts: &[(String, Rect)]) -> Vec<&str> {
            texts
                .iter()
                .filter_map(|(t, _)| MENU_HINTS.into_iter().find(|h| h == t))
                .collect()
        }
        // The smallest window.
        let window =
            Rect::from_min_size(egui::Pos2::ZERO, vec2(crate::ui::MAIN_W, crate::ui::MAIN_H));
        for (size, zoom) in [12.0, 24.0]
            .into_iter()
            .flat_map(|s| [1.0, 2.0].map(|z| (s, z)))
        {
            for (i, name) in super::MENUS.into_iter().enumerate() {
                let at = format!("size {size}, zoom {zoom}, {name}");
                let mut rig = Rig::new(3, size, zoom);
                rig.panel = window.height();
                let texts = rig.settle();
                let pos = rect_of(&texts, name).center();
                let other = rect_of(&texts, super::MENUS[(i + 1) % 5]).center();

                let texts = rest(&mut rig, pos);
                assert_eq!(hints(&texts), [MENU_HINTS[i]], "{at}");
                let tip = rect_of(&texts, MENU_HINTS[i]);
                assert!(window.contains_rect(tip), "{at}: {tip:?}");

                click_button(&mut rig, pos, egui::PointerButton::Primary);
                let texts = rest(&mut rig, pos);
                assert!(Popup::is_any_open(&rig.ctx), "{at}: no menu");
                assert!(hints(&texts).is_empty(), "{at}: over its menu {texts:?}");
                let texts = rest(&mut rig, other);
                assert!(hints(&texts).is_empty(), "{at}: elsewhere {texts:?}");

                // Closed by a click on its button: nothing until the pointer moves.
                rig.frame(vec![egui::Event::PointerMoved(pos)]);
                for pressed in [true, false] {
                    rig.frame(vec![button(pos, pressed)]);
                }
                rig.time += 2.0;
                let texts = rig.settle();
                assert!(!Popup::is_any_open(&rig.ctx), "{at}: still open");
                assert!(hints(&texts).is_empty(), "{at}: after the click {texts:?}");
            }
        }
    }

    /// What happens between the two clicks of a double click.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Between {
        Nothing,
        /// A second download changes the label of the one there from the start.
        DownloadTick,
        SelectAll,
    }

    #[test]
    fn double_click_on_the_last_row() {
        let folder = crate::config::test_dir("double-click-dl");
        // At 16 the totals alone would fit beside the menus, the line with a selection would not:
        // a footer that looked at the selection would grow with the first click.
        for (size, zoom) in [9.0, 12.0, 16.0, 24.0]
            .into_iter()
            .flat_map(|s| ZOOMS.map(|z| (s, z)))
        {
            // At 24 a low window keeps one footer row.
            let heights: &[f32] = if size == 24.0 {
                &[300.0, 144.0]
            } else {
                &[300.0]
            };
            let cases = [Between::Nothing, Between::DownloadTick, Between::SelectAll];
            for (&height, between, at_end) in heights
                .iter()
                .flat_map(|h| cases.map(|c| (h, c)))
                .flat_map(|(h, c)| [false, true].map(|e| (h, c, e)))
            {
                let at = format!(
                    "size {size}, zoom {zoom}, height {height}, {between:?}, at end {at_end}"
                );
                let mut rig = Rig::new(0, size, zoom);
                rig.app.playlists[0].tracks = hours(200);
                if between == Between::DownloadTick {
                    rig.app
                        .update_cfg(|c| c.download.folder = Some(folder.clone()));
                    rig.app.start_download("https://e/x", false);
                }
                rig.panel = height;
                rig.settle();
                if at_end {
                    rig.scroll(199, ScrollMode::Nearest);
                }

                let texts = rig.frame(Vec::new());
                let add = rect_of(&texts, "ADD").center().y;
                let two_rows = texts
                    .iter()
                    .any(|(t, r)| t.contains("tracks") && r.center().y > add + 6.0);
                let list = rig.background();
                let (row, top, bottom) = rig
                    .bands()
                    .into_iter()
                    .rfind(|&(_, t, b)| t >= list.top() - 1.0 && b <= list.bottom() + 1.0)
                    .unwrap_or_else(|| panic!("{at}: no whole row in {list:?}"));
                assert!(!at_end || row == 199, "{at}: {row}");
                assert!(rig.app.playlists[0].selected.is_empty(), "{at}");
                assert_eq!(rig.app.playlists[0].current, None, "{at}");

                let before = rig.view().1;
                let pos = pos2(200.0, (top + bottom) / 2.0);
                rig.time += 1.0;
                rig.frame(vec![egui::Event::PointerMoved(pos)]);
                rig.frame(vec![button(pos, true)]);
                rig.frame(vec![button(pos, false)]);
                assert_eq!(rig.app.playlists[0].cursor, Some(row), "{at}");
                match between {
                    Between::Nothing => {}
                    Between::DownloadTick => {
                        let label = rig.app.download_label();
                        rig.app.start_download("https://e/y", false);
                        assert_ne!(rig.app.download_label(), label, "{at}");
                    }
                    Between::SelectAll => rig.app.playlists[0].select_all(),
                }
                // Shows what the click and the change did to the layout.
                rig.frame(Vec::new());
                assert_eq!(rig.view().1, before, "{at}: between the clicks");
                assert_eq!(rig.app.playlists[0].current, None, "{at}");
                rig.frame(vec![button(pos, true)]);
                rig.frame(vec![button(pos, false)]);
                assert_eq!(rig.app.playlists[0].current, Some(row), "{at}");
                rig.settle();
                assert_eq!(rig.view().1, before, "{at}: after");
                let resized = rig
                    .commands
                    .iter()
                    .any(|c| matches!(c, egui::ViewportCommand::InnerSize(_)));
                assert!(!resized, "{at}: {:?}", rig.commands);
                // Both footers were tried: one row, and two.
                let expected = match size as u32 {
                    16 => true,
                    24 => height == 300.0,
                    _ => false,
                };
                assert_eq!(two_rows, expected, "{at}");
            }
        }
    }

    #[test]
    fn a_modifier_released_in_the_frame_of_the_click_counts() {
        use egui::{Event, Modifiers, PointerButton};
        let ctrl = Modifiers {
            ctrl: true,
            ..Default::default()
        };
        let plain = Modifiers::default();
        let mut rig = Rig::new(5, 12.0, 1.0);
        rig.app.playlists[0].selected = [0, 1].into_iter().collect();
        let (top, bottom) = rig.inside(3);
        let pos = pos2(200.0, (top + bottom) / 2.0);
        rig.time += 1.0;
        rig.frame(vec![
            Event::ModifiersChanged(ctrl),
            Event::PointerMoved(pos),
            pointer(PointerButton::Primary, pos, true, ctrl),
        ]);
        rig.frame(vec![
            pointer(PointerButton::Primary, pos, false, ctrl),
            Event::ModifiersChanged(plain),
        ]);
        assert_eq!(
            rig.app.playlists[0].selected,
            [0, 1, 3].into_iter().collect(),
            "ctrl released in the frame of the click"
        );

        // Ctrl and plain in one frame still play nothing.
        let mut rig = Rig::new(5, 12.0, 1.0);
        let (top, bottom) = rig.inside(2);
        let pos = pos2(200.0, (top + bottom) / 2.0);
        rig.time += 1.0;
        rig.frame(vec![
            Event::PointerMoved(pos),
            Event::ModifiersChanged(ctrl),
            pointer(PointerButton::Primary, pos, true, ctrl),
            pointer(PointerButton::Primary, pos, false, ctrl),
            Event::ModifiersChanged(plain),
            pointer(PointerButton::Primary, pos, true, plain),
            pointer(PointerButton::Primary, pos, false, plain),
        ]);
        assert_eq!(
            rig.app.playlists[0].current, None,
            "ctrl then plain in one frame"
        );
    }

    #[test]
    fn fast_modified_clicks_play_nothing() {
        use egui::Modifiers;
        let ctrl = Modifiers {
            ctrl: true,
            ..Default::default()
        };
        let shift = Modifiers {
            shift: true,
            ..Default::default()
        };
        let plain = Modifiers::default();
        for (name, first, second) in [
            ("ctrl pair", ctrl, ctrl),
            ("shift pair", shift, shift),
            ("plain then ctrl", plain, ctrl),
            ("ctrl then plain", ctrl, plain),
            ("plain then shift", plain, shift),
            ("shift then plain", shift, plain),
        ] {
            let mut rig = Rig::new(5, 12.0, 1.0);
            let (top, bottom) = rig.inside(2);
            let y = (top + bottom) / 2.0;
            rig.click_mods(y, first);
            rig.click_mods(y, second);
            assert_eq!(rig.app.playlists[0].current, None, "{name}");
            if name == "ctrl pair" {
                assert!(rig.app.playlists[0].selected.is_empty(), "{name}");
            }
        }

        // Ctrl and then plain in one frame: the last modifiers are plain, the releases
        // carry Ctrl and plain.
        let mut rig = Rig::new(5, 12.0, 1.0);
        let (top, bottom) = rig.inside(2);
        let pos = pos2(200.0, (top + bottom) / 2.0);
        let press =
            |pressed, modifiers| pointer(egui::PointerButton::Primary, pos, pressed, modifiers);
        rig.time += 1.0;
        rig.frame(vec![
            egui::Event::PointerMoved(pos),
            egui::Event::ModifiersChanged(ctrl),
            press(true, ctrl),
            press(false, ctrl),
            egui::Event::ModifiersChanged(plain),
            press(true, plain),
            press(false, plain),
        ]);
        assert_eq!(
            rig.app.playlists[0].current, None,
            "ctrl then plain in one frame"
        );
    }

    #[test]
    fn every_click_pair_in_the_playlist() {
        use egui::{Event, Modifiers, PointerButton};

        let mods = [
            (
                "Ctrl",
                Modifiers {
                    ctrl: true,
                    ..Default::default()
                },
            ),
            (
                "Shift",
                Modifiers {
                    shift: true,
                    ..Default::default()
                },
            ),
            ("none", Modifiers::NONE),
            (
                "Ctrl+Shift",
                Modifiers {
                    ctrl: true,
                    shift: true,
                    ..Default::default()
                },
            ),
        ];
        let starts = [
            "another row selected",
            "two selected, the clicked one among them",
        ];
        let ctrl = Modifiers {
            ctrl: true,
            ..Default::default()
        };
        let row_y = |rig: &mut Rig, row: usize| -> f32 {
            let (top, bottom) = rig.inside(row);
            (top + bottom) / 2.0
        };
        let state = |rig: &Rig| {
            let pl = &rig.app.playlists[0];
            (pl.selected.clone(), pl.cursor, pl.anchor)
        };
        let fresh = |start: &str| -> (Rig, f32) {
            let mut rig = Rig::new(5, 12.0, 1.0);
            let y = row_y(&mut rig, 2);
            let other = row_y(&mut rig, 1);
            rig.click_mods(other, Modifiers::NONE);
            if start == "two selected, the clicked one among them" {
                rig.click_mods(y, ctrl);
            }
            rig.time += 1.0;
            (rig, y)
        };

        for start in starts {
            for &(first_name, first) in &mods {
                for &(second_name, second) in &mods {
                    let case = format!("{start}, {first_name} + {second_name}");
                    let (mut fast, y) = fresh(start);
                    let (mut slow, slow_y) = fresh(start);
                    fast.click_mods(y, first);
                    let fast_first = fast.app.playlists[0].current;
                    fast.click_mods(y, second);
                    let fast_second = fast.app.playlists[0].current;
                    slow.click_mods(slow_y, first);
                    slow.time += 1.0;
                    slow.click_mods(slow_y, second);
                    let slow_current = slow.app.playlists[0].current;

                    let plain = first_name == "none" && second_name == "none";
                    if plain {
                        assert_eq!(fast_first, None, "{case}: fast first click");
                        assert_eq!(fast_second, Some(2), "{case}: fast second click");
                        assert_eq!(slow_current, None, "{case}: slow pair");
                    } else {
                        assert_eq!(fast_second, None, "{case}: fast pair");
                        assert_eq!(slow_current, None, "{case}: slow pair");
                        assert_eq!(state(&fast), state(&slow), "{case}: state");
                    }
                }
            }
        }

        // Three fast plain clicks: only the second one plays.
        let mut rig = Rig::new(5, 12.0, 1.0);
        let y = row_y(&mut rig, 2);
        rig.time += 1.0;
        rig.click_mods(y, Modifiers::NONE);
        assert_eq!(
            rig.app.playlists[0].current, None,
            "no selection, none + none, three clicks: first"
        );
        rig.click_mods(y, Modifiers::NONE);
        assert_eq!(
            rig.app.playlists[0].current,
            Some(2),
            "no selection, none + none, three clicks: second"
        );
        rig.app.playlists[0].current = None;
        rig.click_mods(y, Modifiers::NONE);
        assert_eq!(
            rig.app.playlists[0].current, None,
            "no selection, none + none, three clicks: third"
        );

        // Two plain clicks in one frame are one double click.
        let mut rig = Rig::new(5, 12.0, 1.0);
        let y = row_y(&mut rig, 2);
        let pos = pos2(200.0, y);
        let click = |pressed| pointer(PointerButton::Primary, pos, pressed, Modifiers::NONE);
        rig.time += 1.0;
        rig.frame(vec![
            Event::ModifiersChanged(Modifiers::NONE),
            Event::PointerMoved(pos),
        ]);
        rig.frame(vec![
            Event::ModifiersChanged(Modifiers::NONE),
            click(true),
            click(false),
            click(true),
            click(false),
        ]);
        assert_eq!(
            rig.app.playlists[0].current,
            Some(2),
            "no selection, none + none, two clicks in one frame"
        );
    }

    /// Frames without events for 0.3 s, twice the length of an effect, then asks for sleep.
    #[track_caller]
    fn assert_sleeps(rig: &mut Rig, case: &str) {
        for _ in 0..18 {
            rig.frame(Vec::new());
        }
        assert_eq!(rig.delay, std::time::Duration::MAX, "{case}");
    }

    /// Removes `rows` and runs to the middle of the effect, which has to be running.
    #[track_caller]
    fn halfway(rig: &mut Rig, rows: impl IntoIterator<Item = usize>, case: &str) {
        rig.remove(rows);
        for _ in 0..3 {
            rig.frame(Vec::new());
        }
        assert!(rig.app.ui.row_motion.fade.is_some(), "{case}: no effect");
        assert!(rig.delay <= FRAME, "{case}: {:?}", rig.delay);
    }

    /// Frames for `frames` sixtieths of a second in which the panel is not painted.
    fn hidden(rig: &mut Rig, frames: usize) {
        for _ in 0..frames {
            rig.time += 1.0 / 60.0;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(560.0, rig.panel),
                )),
                time: Some(rig.time),
                ..Default::default()
            };
            let out = rig.ctx.run_ui(input, |_| {});
            rig.delay = out.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
            out.drop_without_applying_deltas();
        }
    }

    #[test]
    fn an_idle_list_asks_for_no_repaint() {
        for state in [PlayerState::Stopped, PlayerState::Playing] {
            let rig = |rows: usize| {
                let mut rig = Rig::new(rows, 12.0, 1.0);
                now_playing(&mut rig, 1, state);
                rig.settle();
                assert_eq!(rig.delay, std::time::Duration::MAX, "{state:?}, at rest");
                rig
            };

            let case = format!("normal, {state:?}");
            let mut normal = rig(200);
            halfway(&mut normal, [3], &case);
            assert_sleeps(&mut normal, &case);

            // At 16 and 24 the footer of these lists has two rows until most of them is gone.
            for size in [12.0, 16.0, 24.0] {
                let rig = |rows: usize| {
                    let mut rig = Rig::new(rows, size, 1.0);
                    rig.app.playlists[0].tracks = minutes(rows);
                    now_playing(&mut rig, 1, state);
                    rig.settle();
                    assert_eq!(rig.delay, std::time::Duration::MAX, "{state:?}, {size}");
                    rig
                };

                let case = format!("far, {size}, {state:?}");
                let mut far = rig(1000);
                far.app.ui.scroll_to = Some((500, ScrollMode::Nearest));
                far.settle();
                halfway(&mut far, 0..300, &case);
                assert_sleeps(&mut far, &case);

                let case = format!("most, {size}, {state:?}");
                let mut most = rig(200);
                halfway(&mut most, 3..200, &case);
                assert_sleeps(&mut most, &case);

                let case = format!("emptied, {size}, {state:?}");
                let mut emptied = rig(200);
                halfway(&mut emptied, 0..200, &case);
                assert_sleeps(&mut emptied, &case);
            }

            for cut in ["undo", "tab", "text", "switch"] {
                let case = format!("cut by {cut}, {state:?}");
                let mut rig = rig(200);
                let mut second = Playlist::new("Second");
                second.tracks = numbered(200);
                rig.app.playlists.push(second);
                rig.settle();
                halfway(&mut rig, [3], &case);
                match cut {
                    "undo" => rig.app.undo_removal(),
                    "tab" => {
                        rig.app.active = 1;
                        rig.frame(Vec::new());
                        rig.app.active = 0;
                    }
                    "text" => {
                        let ctx = rig.ctx.clone();
                        rig.app.set_playlist_text_size(&ctx, 9.0);
                    }
                    _ => rig.app.update_cfg(|c| c.row_effects = false),
                }
                // Less than the rest of the effect: the cut alone ends the repaints.
                for _ in 0..3 {
                    rig.frame(Vec::new());
                }
                assert_eq!(rig.delay, std::time::Duration::MAX, "{case}");
                assert_sleeps(&mut rig, &case);
            }

            let case = format!("playlist hidden, {state:?}");
            let mut shown_later = rig(200);
            halfway(&mut shown_later, [3], &case);
            shown_later.app.update_cfg(|c| c.show_playlist = false);
            hidden(&mut shown_later, 18);
            assert_eq!(shown_later.delay, std::time::Duration::MAX, "{case}");
            shown_later.app.update_cfg(|c| c.show_playlist = true);
            shown_later.settle();
            assert_at_rest(&mut shown_later, &case);
            assert_sleeps(&mut shown_later, &case);

            let case = format!("key, {state:?}");
            let mut key = rig(200);
            press_down(&mut key);
            for _ in 0..60 {
                key.frame(Vec::new());
            }
            assert_eq!(key.delay, std::time::Duration::MAX, "{case}");

            let case = format!("switch off, {state:?}");
            let mut off = rig(200);
            off.app.update_cfg(|c| c.row_effects = false);
            off.settle();
            off.remove([3]);
            for _ in 0..3 {
                off.frame(Vec::new());
            }
            assert_eq!(off.delay, std::time::Duration::MAX, "{case}");
            assert_sleeps(&mut off, &case);
        }
    }

    #[test]
    fn long_lists_cost_the_same() {
        for size in [12.0, 16.0, 24.0] {
            costs_at(size);
        }
    }

    fn costs_at(size: f32) {
        let h = band(size);
        // Scrolled by part of a row, the pointer away.
        let scrolled = |rows: usize| {
            let mut rig = Rig::new(rows, size, 1.0);
            rig.app.playlists[0].tracks = minutes(rows);
            rig.settle();
            rig.wheel(10.4 * h);
            rig.frame(vec![egui::Event::PointerGone]);
            rig.settle();
            rig
        };
        let shapes = |rig: &mut Rig| {
            rig.frame(Vec::new());
            rig.shapes.len()
        };
        let halfway_shapes = |rig: &mut Rig, rows: Vec<usize>| {
            halfway(rig, rows, "long list");
            rig.shapes.len()
        };
        let run = |rows: usize| {
            let mut rig = scrolled(rows);
            let offset = rig.offset();
            let third = (offset / h).floor() as usize + 2;
            let rest = shapes(&mut rig);
            let one = halfway_shapes(&mut rig, vec![third + 1]);
            let mut rig = scrolled(rows);
            // The last 40 stay.
            let most = halfway_shapes(&mut rig, (third..rows - 40).collect());
            (offset, [rest, one, most])
        };
        assert_eq!(run(100), run(10_000), "size {size}");

        let mut rig = scrolled(10_000);
        let rest = shapes(&mut rig);
        let half = halfway_shapes(&mut rig, (0..10_000).step_by(2).collect());
        assert!(
            half <= 3 * rest,
            "size {size}: {half} shapes, {rest} at rest"
        );
    }

    /// Height of the middle of row `row` at rest.
    fn resting(rig: &Rig, row: usize) -> f32 {
        rig.list().0 + (row as f32 + 0.5) * band(rig.size()) - rig.offset()
    }

    /// Whether a kept row is painted off its resting place in `texts`.
    fn moving(rig: &Rig, texts: &[(String, Rect)]) -> bool {
        let tracks = &rig.app.playlists[rig.app.active].tracks;
        names(texts).iter().any(|(name, y)| {
            tracks
                .iter()
                .position(|t| t.display_name() == *name)
                .is_some_and(|row| !near(*y, resting(rig, row)))
        })
    }

    fn press_down(rig: &mut Rig) {
        let ctx = rig.ctx.clone();
        rig.app.dispatch(&ctx, Action::Cursor(Move::By(1), false));
    }

    #[test]
    fn actions_during_the_effect_hit_the_real_rows() {
        const ROWS: usize = 200;
        for (size, zoom) in SIZES.into_iter().flat_map(|s| ZOOMS.map(|z| (s, z))) {
            let h = band(size);
            for scrolled in [false, true] {
                let at = format!("size {size}, zoom {zoom}, scrolled {scrolled}");
                // The second visible row, one far below the view and, when scrolled, two
                // above it are removed.
                let removed = || {
                    let mut rig = Rig::new(ROWS, size, zoom);
                    if scrolled {
                        rig.wheel(10.4 * h);
                        rig.frame(vec![egui::Event::PointerGone]);
                        rig.settle();
                        let part = (rig.offset() / h).fract();
                        assert!(part > 0.1 && part < 0.9, "{at}: {}", rig.offset());
                    }
                    let mut out = vec![(rig.offset() / h).floor() as usize + 1, 150];
                    if scrolled {
                        out.extend([2, 5]);
                    }
                    rig.remove(out);
                    rig
                };
                // The same, one frame into the effect.
                let started = || {
                    let mut rig = removed();
                    let texts = rig.frame(Vec::new());
                    assert!(moving(&rig, &texts), "{at}: no effect");
                    rig
                };

                let mut probe = removed();
                probe.settle();
                let (offset, top, bottom) = (probe.offset(), probe.list().0, probe.list().1);
                // The part of row `row` inside the list.
                let visible = |row: usize| {
                    let t = top + row as f32 * h - offset;
                    (t.max(top), (t + h).min(bottom))
                };
                let in_view: Vec<usize> = (0..probe.app.playlists[0].len())
                    .filter(|&row| {
                        let (t, b) = visible(row);
                        // A sliver at the edge has no room for two points inside it.
                        b - t > 5.0
                    })
                    .collect();
                let (first, last) = (in_view[0], in_view[in_view.len() - 1]);

                for row in [first, in_view[in_view.len() / 2], last] {
                    let (t, b) = visible(row);
                    for y in [t + 2.0, b - 2.0] {
                        let mut rig = started();
                        rig.app.playlists[0].cursor = None;
                        let pos = pos2(200.0, y);
                        rig.frame(vec![egui::Event::PointerMoved(pos)]);
                        let texts = rig.frame(vec![button(pos, true)]);
                        assert!(moving(&rig, &texts), "{at}: effect over at the press");
                        rig.frame(vec![button(pos, false)]);
                        let want = ((y - top + offset) / h).floor() as usize;
                        assert_eq!(
                            rig.app.playlists[0].cursor,
                            Some(want),
                            "{at}: click at {y}"
                        );
                    }
                }

                // Down, and with it the row Enter would play.
                let mut rig = started();
                let cursor = rig.app.playlists[0].cursor.expect("a removal sets it");
                press_down(&mut rig);
                rig.frame(Vec::new());
                assert_eq!(rig.app.playlists[0].cursor, Some(cursor + 1), "{at}");
                assert_eq!(rig.app.playlists[0].target_row(), Some(cursor + 1), "{at}");

                // A second Del takes the row under the cursor.
                let mut rig = started();
                let cursor = rig.app.playlists[0].cursor.expect("a removal sets it");
                let mut want = rig.order();
                want.remove(cursor);
                let ctx = rig.ctx.clone();
                rig.app.dispatch(&ctx, Action::RemoveSelected);
                rig.frame(Vec::new());
                assert_eq!(rig.order(), want, "{at}: second Del");

                let mut rig = started();
                let ctx = rig.ctx.clone();
                rig.app.dispatch(&ctx, Action::UndoRemove);
                rig.frame(Vec::new());
                assert_eq!(rig.order(), (0..ROWS).collect::<Vec<_>>(), "{at}: undo");

                // A row dragged into the gap below another one.
                let (from, to) = (first + 3, first + 5);
                let start = pos2(200.0, top + (from as f32 + 0.5) * h - offset);
                let end = pos2(212.0, top + (to as f32 + 0.75) * h - offset);
                let drag = |rig: &mut Rig, during: bool| {
                    rig.frame(vec![egui::Event::PointerMoved(start)]);
                    let texts = rig.frame(vec![button(start, true)]);
                    assert_eq!(
                        moving(rig, &texts),
                        during,
                        "{at}: at the press of the drag"
                    );
                    rig.frame(vec![egui::Event::PointerMoved(start + vec2(12.0, 0.0))]);
                    rig.frame(vec![egui::Event::PointerMoved(end)]);
                    rig.frame(Vec::new());
                    rig.frame(vec![button(end, false)]);
                    rig.order()
                };
                let mut still = removed();
                still.settle();
                let untouched = still.order();
                let want = drag(&mut still, false);
                assert_ne!(want, untouched, "{at}: the drag moved nothing");
                assert_eq!(drag(&mut started(), true), want, "{at}: drag");
            }
        }
    }

    /// The painted track names of one frame and the height of their centres.
    fn names(texts: &[(String, Rect)]) -> Vec<(String, f32)> {
        let name = |t: &str| {
            t.strip_prefix('t')
                .is_some_and(|d| d.starts_with(|c: char| c.is_ascii_digit()))
        };
        texts
            .iter()
            .filter(|(t, _)| name(t))
            .map(|(t, r)| (t.clone(), r.center().y))
            .collect()
    }

    /// The height of the name `name` in one frame.
    #[track_caller]
    fn y_of(found: &[(String, f32)], name: &str) -> f32 {
        let at = found.iter().find(|n| n.0 == name);
        at.unwrap_or_else(|| panic!("no {name}: {found:?}")).1
    }

    /// The painted names that no row of the list has: ghosts.
    fn gone(rig: &Rig, found: &[(String, f32)]) -> Vec<String> {
        let tracks = &rig.app.playlists[rig.app.active].tracks;
        let kept: HashSet<String> = tracks.iter().map(Track::display_name).collect();
        found
            .iter()
            .filter(|n| !kept.contains(&n.0))
            .map(|n| n.0.clone())
            .collect()
    }

    /// One frame: every row is on its resting place and no ghost is left.
    #[track_caller]
    fn assert_at_rest(rig: &mut Rig, case: &str) {
        let found = names(&rig.frame(Vec::new()));
        let (top, offset, h) = (rig.list().0, rig.offset(), band(rig.size()));
        let tracks = &rig.app.playlists[rig.app.active].tracks;
        assert!(found.len() > 3, "{case}: {found:?}");
        for (name, y) in &found {
            let row = tracks.iter().position(|t| t.display_name() == *name);
            let row = row.unwrap_or_else(|| panic!("{case}: ghost {name}"));
            let want = top + (row as f32 + 0.5) * h - offset;
            assert!(near(*y, want), "{case}: {name} at {y}, not {want}");
        }
    }

    /// How opaque the name `name` is painted.
    #[track_caller]
    fn alpha(rig: &Rig, name: &str) -> f32 {
        rig.shapes
            .iter()
            .find_map(|c| match &c.shape {
                egui::Shape::Text(t) if t.galley.text() == name => {
                    // A painter's opacity is in the glyph colours, not in the text's format.
                    let color = t.galley.rows[0].visuals.mesh.vertices[0].color;
                    Some(f32::from(color.a()) / 255.0 * t.opacity_factor)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("no text {name}"))
    }

    /// Frames for longer than an effect runs.
    fn run_out(rig: &mut Rig) {
        for _ in 0..12 {
            rig.frame(Vec::new());
        }
    }

    #[test]
    fn removed_rows_fade_and_the_rest_slide() {
        for size in SIZES {
            let h = band(size);
            let mut rig = Rig::new(200, size, 1.0);
            let before = names(&rig.frame(Vec::new()));
            rig.remove([3]);
            let first = names(&rig.frame(Vec::new()));
            for (name, y) in &before {
                assert!(near(y_of(&first, name), *y), "{size}: {name} moved");
            }
            assert!(rig.delay <= FRAME, "{size}: {:?}", rig.delay);
            let opaque = alpha(&rig, "t00003");
            rig.frame(Vec::new());
            rig.frame(Vec::new());
            let middle = names(&rig.frame(Vec::new()));
            for name in ["t00000", "t00001", "t00002"] {
                assert!(near(y_of(&middle, name), y_of(&before, name)), "{size}");
            }
            let (now, old) = (y_of(&middle, "t00004"), y_of(&before, "t00004"));
            assert!(
                now < old - 1.0 && now > old - h + 1.0,
                "{size}: {now} {old}"
            );
            assert!(alpha(&rig, "t00003") < opaque * 0.8, "{size}");

            run_out(&mut rig);
            let mut fresh = Rig::new(200, size, 1.0);
            fresh.app.playlists[0].tracks.remove(3);
            fresh.settle();
            assert_eq!(rig.bands(), fresh.bands(), "size {size}");
            assert_eq!(rig.delay, std::time::Duration::MAX, "size {size}");
        }
    }

    #[test]
    fn every_command_starts_unmoved() {
        const ROWS: usize = 200;
        let dir = crate::config::test_dir("row-motion-missing");
        for size in SIZES {
            let h = band(size);
            for command in ["crop", "duplicates", "songs", "missing", "end"] {
                let case = format!("{command}, size {size}");
                let mut rig = Rig::new(ROWS, size, 1.0);
                if command == "end" {
                    rig.scroll(ROWS - 1, ScrollMode::Nearest);
                } else {
                    rig.wheel(40.4 * h);
                }
                let first = rig.full_range().0;
                // Three above the view and two inside it.
                let out = match command {
                    "end" => vec![ROWS - 2, ROWS - 1],
                    _ => vec![5, 6, 7, first + 1, first + 3],
                };
                let tracks = &mut rig.app.playlists[0].tracks;
                match command {
                    "duplicates" => {
                        for &i in &out {
                            tracks[i].path = tracks[0].path.clone();
                        }
                    }
                    "songs" => {
                        for t in tracks.iter_mut() {
                            t.artist = Some(String::new());
                        }
                        for &i in &out {
                            // The same title with a space, a name no kept row has.
                            tracks[i].title = Some("t00000 ".into());
                        }
                    }
                    "missing" => {
                        for (i, t) in tracks.iter_mut().enumerate() {
                            t.path = dir.join(format!("{i}.mp3"));
                            if out.contains(&i) {
                                let _ = std::fs::remove_file(&t.path);
                            } else {
                                std::fs::write(&t.path, b"").unwrap();
                            }
                        }
                    }
                    _ => {}
                }
                let before = names(&rig.frame(Vec::new()));
                match command {
                    "crop" => {
                        rig.app.playlists[0].selected =
                            (0..ROWS).filter(|i| !out.contains(i)).collect();
                        rig.app.remove_rows(0, Playlist::crop_selected);
                    }
                    "duplicates" => rig.app.remove_rows(0, Playlist::remove_duplicates),
                    "songs" => rig.app.remove_rows(0, Playlist::remove_duplicate_songs),
                    "missing" => {
                        rig.app.remove_missing_files(0);
                        let start = std::time::Instant::now();
                        while rig.app.playlists[0].len() == ROWS {
                            assert!(start.elapsed().as_secs() < 5, "{case}: no report");
                            std::thread::sleep(std::time::Duration::from_millis(5));
                            rig.app.handle_dead_events();
                        }
                    }
                    _ => rig.remove(out.clone()),
                }
                assert_eq!(rig.app.playlists[0].len(), ROWS - out.len(), "{case}");
                let started = names(&rig.frame(Vec::new()));
                // By name and place: the duplicate songs share one name.
                for (name, y) in &before {
                    let kept = started.iter().any(|n| n.0 == *name && near(n.1, *y));
                    assert!(kept, "{case}: {name} moved from {y}: {started:?}");
                }
                run_out(&mut rig);
                assert_at_rest(&mut rig, &case);
            }

            let mut rig = Rig::new(ROWS, size, 1.0);
            let before = names(&rig.frame(Vec::new()));
            rig.app.clear_playlist(0);
            let started = rig.frame(Vec::new());
            let empty = |texts: &[(String, Rect)]| texts.iter().any(|t| t.0.starts_with("Empty"));
            assert!(!empty(&started), "size {size}: the hint over the ghosts");
            let started = names(&started);
            for (name, y) in &before {
                assert!(near(y_of(&started, name), *y), "size {size}: {name}");
            }
            run_out(&mut rig);
            let after = rig.frame(Vec::new());
            assert!(empty(&after), "size {size}: {after:?}");
            assert_eq!(names(&after), [], "size {size}");
        }
    }

    #[test]
    fn far_removal_brightens_in_place() {
        for size in SIZES {
            let mut rig = Rig::new(1000, size, 1.0);
            rig.scroll(500, ScrollMode::Nearest);
            rig.remove(0..300);
            assert_at_rest(&mut rig, &format!("far, size {size}"));
            let shown = names(&rig.ink);
            let name = shown[shown.len() / 2].0.clone();
            let pale = alpha(&rig, &name);
            run_out(&mut rig);
            assert!(pale < alpha(&rig, &name) * 0.5, "size {size}: {pale}");
        }
    }

    #[test]
    fn the_effect_ends_when_the_view_changes() {
        for size in SIZES {
            for change in ["undo", "tab", "text", "height", "wheel", "scroll", "sort"] {
                let case = format!("{change}, size {size}");
                let mut rig = Rig::new(200, size, 1.0);
                let mut second = Playlist::new("Second");
                second.tracks = numbered(200);
                rig.app.playlists.push(second);
                rig.settle();
                rig.remove([3]);
                let started = names(&rig.frame(Vec::new()));
                assert_eq!(gone(&rig, &started), ["t00003"], "{case}");
                match change {
                    "undo" => rig.app.undo_removal(),
                    "tab" => {
                        rig.app.active = 1;
                        rig.frame(Vec::new());
                        rig.app.active = 0;
                    }
                    "text" => {
                        let ctx = rig.ctx.clone();
                        let other = if size == 12.0 { 9.0 } else { 12.0 };
                        rig.app.set_playlist_text_size(&ctx, other);
                    }
                    "height" => rig.panel = 460.0,
                    "wheel" => {
                        let pos = pos2(200.0, rig.list().1 - 40.0);
                        rig.frame(vec![egui::Event::PointerMoved(pos)]);
                        rig.frame(vec![egui::Event::MouseWheel {
                            unit: egui::MouseWheelUnit::Point,
                            delta: vec2(0.0, -100.0),
                            phase: egui::TouchPhase::Move,
                            modifiers: egui::Modifiers::NONE,
                        }]);
                    }
                    "scroll" => rig.app.ui.scroll_to = Some((150, ScrollMode::Nearest)),
                    _ => rig.app.edit_playlist(0, |p| p.sort(SortKey::Path)),
                }
                rig.frame(Vec::new());
                if change == "wheel" {
                    // Away from the rows: a hover is no part of this test.
                    rig.frame(vec![egui::Event::PointerGone]);
                }
                assert_at_rest(&mut rig, &case);
                assert!(rig.app.ui.row_motion.fade.is_none(), "{case}");
            }

            // A second removal in the middle of a first starts from the resting rows.
            let mut rig = Rig::new(200, size, 1.0);
            rig.remove([3]);
            rig.frame(Vec::new());
            rig.frame(Vec::new());
            rig.remove([4]);
            let second = names(&rig.frame(Vec::new()));
            assert_eq!(gone(&rig, &second), ["t00005"], "size {size}");

            let mut rig = Rig::new(200, size, 1.0);
            rig.remove([3]);
            rig.remove([4]);
            assert_at_rest(&mut rig, &format!("two removals, size {size}"));
        }
    }

    // The lists are unsaved, so the one that moves up takes the id of the deleted one.
    #[test]
    fn a_deleted_list_passes_no_effect_to_the_next() {
        for rows in [2, 300] {
            let case = format!("{rows} rows next");
            let mut rig = Rig::new(200, 12.0, 1.0);
            let mut second = Playlist::new("Second");
            second.tracks = numbered(rows);
            rig.app.playlists.push(second);
            rig.settle();
            halfway(&mut rig, [3], &case);
            rig.app.delete_playlist(0);
            let found = names(&rig.frame(Vec::new()));
            assert_eq!(gone(&rig, &found), Vec::<String>::new(), "{case}");
            assert!(rig.app.ui.row_motion.fade.is_none(), "{case}");
        }
    }

    // A report and the toggle key can come in one frame, before the panel is painted.
    #[test]
    fn a_hidden_playlist_keeps_no_effect_for_later() {
        for painted in [false, true] {
            let case = format!("painted {painted}");
            let mut rig = Rig::new(200, 12.0, 1.0);
            rig.remove([3]);
            if painted {
                rig.frame(Vec::new());
                assert!(rig.app.ui.row_motion.fade.is_some(), "{case}");
            }
            let ctx = rig.ctx.clone();
            rig.app.dispatch(&ctx, Action::TogglePlaylist);
            assert!(!rig.app.cfg.show_playlist, "{case}");
            hidden(&mut rig, 1);
            rig.app.dispatch(&ctx, Action::TogglePlaylist);
            assert_at_rest(&mut rig, &case);
            assert!(rig.app.ui.row_motion.fade.is_none(), "{case}");
            // The window resize asks for frames of its own first.
            assert_sleeps(&mut rig, &case);
        }
    }

    // At size 15 these 200 tracks of four minutes need two footer rows, and the few that stay
    // need one: the list is taller from the first frame of the effect on.
    #[test]
    fn a_shrinking_footer_keeps_the_effect() {
        for command in ["del", "crop", "clear"] {
            let case = command.to_string();
            let mut rig = Rig::new(200, 15.0, 1.0);
            rig.app.playlists[0].tracks = minutes(200);
            rig.settle();
            // The painted list: an emptied one stores no view.
            let height = rig.background().height();
            let before = names(&rig.frame(Vec::new()));
            match command {
                "del" => rig.remove(3..200),
                "crop" => {
                    rig.app.playlists[0].selected = (0..3).collect();
                    rig.app.remove_rows(0, Playlist::crop_selected);
                }
                _ => rig.app.clear_playlist(0),
            }
            let first = names(&rig.frame(Vec::new()));
            let taller = rig.background().height();
            assert!(taller > height + 10.0, "{case}: {height} {taller}");
            assert!(rig.app.ui.row_motion.fade.is_some(), "{case}: no effect");
            assert!(rig.delay <= FRAME, "{case}: {:?}", rig.delay);
            // Kept rows and ghosts alike: everything in view is where it was.
            for (name, y) in &before {
                assert!(near(y_of(&first, name), *y), "{case}: {name} moved");
            }
            assert_eq!(first.len(), before.len(), "{case}: {first:?}");

            // A height change on a later frame still ends it.
            rig.panel = 460.0;
            rig.frame(Vec::new());
            assert!(rig.app.ui.row_motion.fade.is_none(), "{case}");
        }
    }

    #[test]
    fn row_effects_off() {
        for size in SIZES {
            let off = |rig: &mut Rig, case: &str| {
                assert_at_rest(rig, case);
                assert_eq!(rig.delay, std::time::Duration::MAX, "{case}");
            };
            let mut rig = Rig::new(200, size, 1.0);
            rig.app.update_cfg(|c| c.row_effects = false);
            rig.settle();
            rig.remove([3]);
            off(&mut rig, &format!("off, size {size}"));

            rig.app.update_cfg(|c| c.row_effects = true);
            rig.remove([3]);
            let started = names(&rig.frame(Vec::new()));
            assert_eq!(gone(&rig, &started), ["t00004"], "size {size}");
            rig.app.update_cfg(|c| c.row_effects = false);
            off(&mut rig, &format!("turned off, size {size}"));
            rig.app.update_cfg(|c| c.row_effects = true);
            off(&mut rig, &format!("turned on again, size {size}"));
        }
    }

    /// Font size at a magnified text size, and the height of such a row, written out.
    fn large(size: f32) -> (f32, f32) {
        match size as u32 {
            9 => (11.0, 16.0),
            12 => (15.0, 21.0),
            24 => (30.0, 43.0),
            _ => panic!("no literal lens for {size}"),
        }
    }

    /// Font sizes the text `name` was painted with in the last frame, in paint order.
    fn fonts(rig: &Rig, name: &str) -> Vec<f32> {
        rig.shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::Shape::Text(t) if t.galley.text() == name => {
                    Some(t.galley.job.sections[0].format.font_id.size)
                }
                _ => None,
            })
            .collect()
    }

    /// The fills of magnified rows in the last frame.
    fn lenses(rig: &Rig) -> Vec<Rect> {
        let list = rig.background();
        rig.shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::Shape::Rect(r)
                    if r.fill == rig.app.theme.bg_darker
                        && r.rect.width() > 0.8 * list.width()
                        && (r.rect.height() - large(rig.size()).1).abs() < 0.5 =>
                {
                    Some(r.rect)
                }
                _ => None,
            })
            .collect()
    }

    fn press_key(rig: &mut Rig, mv: Move) {
        let ctx = rig.ctx.clone();
        rig.app.dispatch(&ctx, Action::Cursor(mv, false));
    }

    /// A list at rest with the cursor on `row`.
    fn with_cursor(size: f32, row: usize) -> Rig {
        let mut rig = Rig::new(200, size, 1.0);
        rig.app.playlists[0].cursor = Some(row);
        rig.settle();
        rig
    }

    /// Frames for 0.6 s: past the pause and the return.
    fn lens_over(rig: &mut Rig) {
        for _ in 0..36 {
            rig.frame(Vec::new());
        }
    }

    #[test]
    fn cursor_row_is_magnified_after_a_key() {
        let others = |rig: &mut Rig| {
            let mut rows = rig.bands();
            rows.retain(|r| r.0 != 4);
            rows
        };
        for size in SIZES {
            let big = large(size).0;
            let mut rig = with_cursor(size, 3);
            let before = others(&mut rig);
            press_key(&mut rig, Move::By(1));
            assert_eq!(others(&mut rig), before, "size {size}");
            assert_eq!(fonts(&rig, "t00004"), [size, big], "size {size}");
            assert_eq!(fonts(&rig, "t00003"), [size], "size {size}");
            assert_eq!(lenses(&rig).len(), 1, "size {size}");
            lens_over(&mut rig);
            assert_eq!(fonts(&rig, "t00004"), [size], "size {size}");
            assert!(lenses(&rig).is_empty(), "size {size}");

            // A held key: each move starts the pause again.
            for _ in 0..10 {
                press_key(&mut rig, Move::By(1));
                for _ in 0..5 {
                    rig.frame(Vec::new());
                }
            }
            assert_eq!(lenses(&rig).len(), 1, "held, size {size}");
            assert_eq!(fonts(&rig, "t00014"), [size, big], "held, size {size}");
            assert_eq!(fonts(&rig, "t00013"), [size], "held, size {size}");

            // While removed rows close above it, the lens moves with its row.
            let mut rig = with_cursor(size, 3);
            rig.remove([1]);
            rig.frame(Vec::new());
            rig.frame(Vec::new());
            // Index 3 holds `t00004` now, and the key goes on to `t00005`.
            rig.app.playlists[0].cursor = Some(3);
            press_key(&mut rig, Move::By(1));
            let found = names(&rig.frame(Vec::new()));
            let at: Vec<f32> = found
                .iter()
                .filter(|n| n.0 == "t00005")
                .map(|n| n.1)
                .collect();
            let rest = rig.list().0 + 4.5 * band(size);
            assert!(at.len() == 2 && near(at[0], at[1]), "size {size}: {at:?}");
            assert!(at[0] > rest + 1.0, "size {size}: {at:?} {rest}");

            let mut rig = with_cursor(size, 3);
            rig.app.update_cfg(|c| c.row_effects = false);
            rig.settle();
            press_key(&mut rig, Move::By(1));
            rig.frame(Vec::new());
            assert_eq!(fonts(&rig, "t00004"), [size], "off, size {size}");
            assert!(lenses(&rig).is_empty(), "off, size {size}");
            assert_eq!(rig.delay, std::time::Duration::MAX, "off, size {size}");
        }
    }

    #[test]
    fn magnifier_stays_in_the_list() {
        for size in SIZES {
            for scrolled in [false, true] {
                let mut rig = Rig::new(200, size, 1.0);
                if scrolled {
                    rig.wheel(10.4 * band(size));
                }
                let (first, last) = rig.full_range();
                // Onto the first and the last row in view, without a scroll.
                for (from, mv, to) in [(first + 1, -1, first), (last - 1, 1, last)] {
                    let case = format!("row {to}, size {size}, scrolled {scrolled}");
                    rig.app.playlists[0].cursor = Some(from);
                    press_key(&mut rig, Move::By(mv));
                    rig.frame(Vec::new());
                    let found = lenses(&rig);
                    assert_eq!(found.len(), 1, "{case}");
                    let (lens, back, list) = (found[0], rig.background(), rig.list());
                    assert!(back.expand(0.5).contains_rect(lens), "{case}: {lens:?}");
                    assert!(
                        lens.top() >= list.0 - 0.5 && lens.bottom() <= list.1 + 0.5,
                        "{case}: {lens:?} {list:?}"
                    );
                }
                // The move scrolls: the row at the edge is enlarged inward.
                let (_, last) = rig.full_range();
                rig.app.playlists[0].cursor = Some(last);
                press_key(&mut rig, Move::By(1));
                rig.frame(Vec::new());
                rig.frame(Vec::new());
                let (lens, list) = (lenses(&rig), rig.list());
                assert_eq!(lens.len(), 1, "scrolls, size {size}");
                assert!(
                    near(lens[0].bottom(), list.1),
                    "size {size}: {lens:?} {list:?}"
                );
            }
        }
    }

    #[test]
    fn magnifier_takes_no_clicks() {
        for size in SIZES {
            for (above, row) in [(true, 3), (false, 5)] {
                let mut rig = with_cursor(size, 3);
                let (top, bottom) = rig.inside(4);
                press_key(&mut rig, Move::By(1));
                rig.frame(Vec::new());
                let y = if above { top - 1.0 } else { bottom + 1.0 };
                let pos = pos2(200.0, y);
                assert!(lenses(&rig)[0].contains(pos), "size {size}: {y}");
                rig.frame(vec![egui::Event::PointerMoved(pos)]);
                rig.frame(vec![button(pos, true)]);
                assert!(lenses(&rig).is_empty(), "size {size}: at the press");
                rig.frame(vec![button(pos, false)]);
                assert_eq!(rig.app.playlists[0].cursor, Some(row), "size {size}");
                rig.frame(Vec::new());
                assert!(lenses(&rig).is_empty(), "size {size}: after the click");
            }
        }
    }

    #[test]
    fn magnifier_goes_with_its_reason() {
        for size in SIZES {
            for reason in ["removal", "added track", "tab switch", "switch off"] {
                let case = format!("{reason}, size {size}");
                let mut rig = with_cursor(size, 3);
                rig.app.playlists.push(Playlist::new("Other"));
                press_key(&mut rig, Move::By(1));
                rig.frame(Vec::new());
                assert_eq!(lenses(&rig).len(), 1, "{case}");
                match reason {
                    "removal" => rig.remove([10]),
                    "added track" => rig.app.edit_playlist(0, |p| p.add(numbered(1))),
                    "tab switch" => rig.app.active = 1,
                    _ => rig.app.update_cfg(|c| c.row_effects = false),
                }
                rig.frame(Vec::new());
                assert!(lenses(&rig).is_empty(), "{case}");
                if reason == "tab switch" {
                    rig.app.active = 0;
                    rig.frame(Vec::new());
                    assert!(lenses(&rig).is_empty(), "back, {case}");
                }
            }
        }
    }

    #[test]
    fn magnifier_lets_the_window_sleep() {
        for size in SIZES {
            let mut rig = with_cursor(size, 3);
            press_key(&mut rig, Move::By(1));
            rig.frame(Vec::new());
            rig.frame(Vec::new());
            rig.frame(Vec::new());
            let held = rig.delay;
            assert!(
                held > std::time::Duration::from_millis(200) && held.as_secs() == 0,
                "size {size}: {held:?}"
            );
            // 0.45 s after the key: on the way back.
            for _ in 0..25 {
                rig.frame(Vec::new());
            }
            assert!(rig.delay <= FRAME, "size {size}: {:?}", rig.delay);
            lens_over(&mut rig);
            assert_eq!(rig.delay, std::time::Duration::MAX, "size {size}");
        }
    }

    /// A lens is still kept, so nothing but its place keeps it from being painted.
    fn lens_held(rig: &Rig) -> bool {
        let id = list_id(&rig.app.playlists[0]).with("lens");
        rig.ctx
            .data(|d| d.get_temp::<(usize, usize, f64, u64)>(id))
            .is_some()
    }

    #[test]
    fn magnifier_leaves_a_row_wheeled_out_of_view() {
        for size in SIZES {
            let mut rig = with_cursor(size, 3);
            press_key(&mut rig, Move::By(1));
            rig.frame(Vec::new());
            assert_eq!(lenses(&rig).len(), 1, "size {size}");
            let pos = pos2(200.0, rig.list().1 - 40.0);
            rig.frame(vec![egui::Event::PointerMoved(pos)]);
            rig.frame(vec![egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, -12.0 * band(size)),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            }]);
            for _ in 0..15 {
                rig.frame(Vec::new());
            }
            assert!(rig.offset() > 5.0 * band(size), "size {size}");
            assert!(lens_held(&rig), "size {size}");
            assert!(lenses(&rig).is_empty(), "size {size}");
            assert_eq!(fonts(&rig, "t00004"), [], "size {size}");
        }
    }

    // Only at size 24 is the least list, of 40 points, lower than the enlarged row.
    #[test]
    fn magnifier_needs_a_list_as_high_as_the_large_row() {
        let mut rig = with_cursor(24.0, 0);
        rig.panel = 100.0;
        rig.settle();
        press_key(&mut rig, Move::By(1));
        rig.frame(Vec::new());
        rig.frame(Vec::new());
        assert!(rig.view().1 < large(24.0).1, "{:?}", rig.view());
        assert!(lens_held(&rig));
        assert!(lenses(&rig).is_empty());
        assert_eq!(fonts(&rig, "t00001"), [24.0]);
    }

    #[test]
    fn magnifier_follows_shift_page_home_and_end() {
        let moves = [
            ("shift down", Move::By(1), true),
            ("shift up", Move::By(-1), true),
            ("page down", Move::Page(1), false),
            ("page up", Move::Page(-1), false),
            ("home", Move::First, false),
            ("end", Move::Last, false),
        ];
        for size in SIZES {
            for (name, mv, extend) in moves {
                let case = format!("{name}, size {size}");
                let mut rig = with_cursor(size, 50);
                rig.scroll(50, ScrollMode::Nearest);
                let ctx = rig.ctx.clone();
                rig.app.dispatch(&ctx, Action::Cursor(mv, extend));
                rig.frame(Vec::new());
                rig.frame(Vec::new());
                let row = rig.app.playlists[0].cursor.expect("a cursor");
                assert_ne!(row, 50, "{case}");
                assert_eq!(lenses(&rig).len(), 1, "{case}");
                let big = large(size).0;
                assert_eq!(fonts(&rig, &format!("t{row:05}")), [size, big], "{case}");
            }
        }
    }

    /// A title no row is wide enough for.
    fn long_title(i: usize) -> String {
        format!("t{i:05} {}", "a very long title ".repeat(12))
    }

    fn long_rig(rows: usize, size: f32, zoom: f32) -> Rig {
        let mut rig = Rig::new(rows, size, zoom);
        for (i, t) in rig.app.playlists[0].tracks.iter_mut().enumerate() {
            t.title = Some(long_title(i));
        }
        rig.settle();
        rig
    }

    /// The painted texts of the last frame whose job is `text`: width, cut, and line box.
    fn galleys(rig: &Rig, text: &str) -> Vec<(f32, bool, Rect)> {
        rig.shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::Shape::Text(t) if t.galley.text() == text => Some((
                    t.galley.size().x,
                    t.galley.elided,
                    t.galley.rect.translate(t.pos.to_vec2()),
                )),
                _ => None,
            })
            .collect()
    }

    /// Titles of the removal tests: row 2 is queued first and row 4 second.
    fn queued_rig() -> Rig {
        let mut rig = long_rig(8, 12.0, 1.0);
        for row in [2, 4] {
            rig.app.playlists[0].selected = [row].into();
            rig.app.enqueue_selected();
        }
        rig.app.playlists[0].selected.clear();
        rig.settle();
        rig
    }

    /// `(width, cut)` of every painted title of rows 0 to 7 in the last frame, each the same
    /// as `rest` has it; how many were seen.
    #[track_caller]
    fn same_cut(rig: &Rig, rest: &[(f32, bool)], at: &str) -> usize {
        let mut seen = 0;
        for (i, &(width, cut)) in rest.iter().enumerate() {
            for (w, c, _) in galleys(rig, &long_title(i)) {
                assert_eq!((w, c), (width, cut), "row {i}, {at}");
                seen += 1;
            }
        }
        seen
    }

    #[test]
    fn a_removal_does_not_move_the_cut() {
        let mut rig = queued_rig();
        let rest: Vec<(f32, bool)> = (0..8)
            .map(|i| {
                let found = galleys(&rig, &long_title(i));
                assert_eq!(found.len(), 1, "row {i}");
                (found[0].0, found[0].1)
            })
            .collect();
        assert!(rest.iter().all(|r| r.1), "{rest:?}");
        assert!(rest[2].0 < rest[0].0, "the queue mark takes room: {rest:?}");
        for (name, gone) in [("removal", vec![2, 3]), ("clear", (0..8).collect())] {
            rig.remove(gone.clone());
            let mut ghost_frames = 0;
            for f in 0..12 {
                rig.frame(Vec::new());
                let seen = same_cut(&rig, &rest, &format!("{name}, frame {f}"));
                assert!(seen >= 8 - gone.len());
                if !galleys(&rig, &long_title(2)).is_empty() {
                    ghost_frames += 1;
                    assert!(!galleys(&rig, "[1]").is_empty(), "{name}, frame {f}");
                }
            }
            assert!(
                ghost_frames >= 2,
                "{name}: {ghost_frames} frames with a ghost"
            );
            assert!(galleys(&rig, &long_title(2)).is_empty(), "{name}: it ended");
            let ctx = rig.ctx.clone();
            rig.app.dispatch(&ctx, Action::UndoRemove);
            rig.settle();
            assert_eq!(same_cut(&rig, &rest, &format!("{name}, undone")), 8);
        }
    }

    /// Every painted title of row 0, `count` of them, is cut and ends before what follows it
    /// on its line; `(width, cut)` of each.
    #[track_caller]
    fn cut_before_next(rig: &Rig, count: usize, at: &str) -> Vec<(f32, bool)> {
        let found = galleys(rig, &long_title(0));
        assert_eq!(found.len(), count, "{at}");
        let list = rig.background();
        for &(_, cut, line) in &found {
            assert!(cut, "{at}");
            let next = rig
                .shapes
                .iter()
                .filter_map(|c| match &c.shape {
                    egui::Shape::Text(t) => Some(t.galley.rect.translate(t.pos.to_vec2())),
                    _ => None,
                })
                .filter(|r| (r.center().y - line.center().y).abs() < 1.0 && r.left() > line.left())
                .map(|r| r.left())
                .fold(list.right() - 6.0, f32::min);
            assert!(line.right() <= next - 7.0, "{at}: {line:?} and {next}");
        }
        found.iter().map(|g| (g.0, g.1)).collect()
    }

    #[test]
    fn titles_are_cut_before_what_follows_them() {
        for (size, zoom) in SIZES.iter().flat_map(|&s| ZOOMS.map(|z| (s, z))) {
            // One rig for the four: a new one costs more than the change.
            let mut rig = long_rig(3, size, zoom);
            rig.app.playlists[0].tracks[1].title = Some("short".into());
            for (duration, queued) in [
                (None, false),
                (Some(36_000_000), false),
                (Some(36_000_000), true),
                (None, true),
            ] {
                let pl = &mut rig.app.playlists[0];
                pl.tracks.iter_mut().for_each(|t| t.duration_ms = duration);
                pl.cursor = None;
                if pl.queue_pos(0).is_some() != queued {
                    pl.selected = [0].into();
                    rig.app.enqueue_selected();
                }
                for lens in [false, true] {
                    let at = format!(
                        "size {size}, zoom {zoom}, {duration:?}, queued {queued}, lens {lens}"
                    );
                    if lens {
                        rig.app.playlists[0].cursor = Some(0);
                        rig.app.ui.cursor_moved = Some(0);
                        rig.frame(Vec::new());
                    } else {
                        rig.settle();
                    }
                    assert_eq!(galleys(&rig, "[1]").is_empty(), !queued, "{at}");
                    cut_before_next(&rig, 1 + usize::from(lens), &at);
                    let short = galleys(&rig, "short");
                    assert!(!short.is_empty() && short.iter().all(|s| !s.1), "{at}");
                }
            }
            // A narrower window, another text size and another zoom cut anew on the same frame.
            rig.app.playlists[0].cursor = None;
            rig.settle();
            let wide = galleys(&rig, &long_title(0))[0].0;
            rig.width = 300.0;
            rig.frame(Vec::new());
            let narrow = galleys(&rig, &long_title(0))[0].0;
            assert!(narrow < wide - 100.0, "size {size}: {narrow} of {wide}");
            let other = if size == 24.0 { 9.0 } else { 24.0 };
            let ctx = rig.ctx.clone();
            rig.app.set_playlist_text_size(&ctx, other);
            rig.frame(Vec::new());
            let at = format!("size {size} to {other}, zoom {zoom}");
            let first = cut_before_next(&rig, 1, &at);
            rig.settle();
            assert_eq!(cut_before_next(&rig, 1, &at), first, "{at}: at rest");
            let other_zoom = if zoom == 1.0 { 1.25 } else { 1.0 };
            rig.ctx.set_zoom_factor(other_zoom);
            rig.frame(Vec::new());
            let at = format!("size {other}, zoom {zoom} to {other_zoom}");
            let first = cut_before_next(&rig, 1, &at);
            // The same window, in the new points: egui converts them on the frame of the change.
            rig.width *= zoom / other_zoom;
            rig.panel *= zoom / other_zoom;
            rig.settle();
            assert_eq!(cut_before_next(&rig, 1, &at), first, "{at}: at rest");
        }
    }

    /// The painted tooltip texts that are a title: whole, where the row's own is cut.
    fn tips(rig: &Rig) -> Vec<String> {
        rig.shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::Shape::Text(t) if !t.galley.elided => {
                    let text = t.galley.text();
                    text.contains("very long title").then(|| text.to_owned())
                }
                _ => None,
            })
            .collect()
    }

    /// The middle of the name of row `row`.
    fn name_at(rig: &mut Rig, row: usize) -> egui::Pos2 {
        let (top, bottom) = rig.inside_long(row);
        pos2(200.0, (top + bottom) / 2.0)
    }

    impl Rig {
        fn inside_long(&mut self, row: usize) -> (f32, f32) {
            self.frame(Vec::new());
            let found = galleys(self, &long_title(row));
            let line = found.first().unwrap_or_else(|| panic!("no row {row}")).2;
            (line.top(), line.bottom())
        }

        /// Lets the pointer rest past the tooltip delay.
        fn rest(&mut self) {
            self.frame(Vec::new());
            self.time += 2.0;
            self.settle();
        }

        fn point(&mut self, pos: egui::Pos2) {
            self.frame(vec![egui::Event::PointerMoved(pos)]);
            self.rest();
        }

        fn act(&mut self, action: Action) {
            let ctx = self.ctx.clone();
            self.app.dispatch(&ctx, action);
            self.rest();
        }
    }

    #[test]
    fn a_cut_title_shows_in_full_on_hover() {
        let mut rig = long_rig(40, 12.0, 1.0);
        rig.app.playlists[0].tracks[1].title = Some("short one".into());
        rig.app.playlists[0].tracks[3].title = Some(long_title(3).replacen(' ', "\n\t", 1));
        rig.settle();
        let first = name_at(&mut rig, 0);
        let step = band(12.0);
        rig.point(first);
        assert_eq!(tips(&rig), [long_title(0)]);
        rig.point(first + vec2(0.0, step));
        assert_eq!(tips(&rig), Vec::<String>::new(), "the title fits");
        assert_eq!(galleys(&rig, "short one").len(), 1);
        rig.point(first + vec2(0.0, 3.0 * step));
        let flat = long_title(3).replacen(' ', "  ", 1);
        assert_eq!(
            galleys(&rig, &flat).len(),
            2,
            "row and tooltip, one line each"
        );

        // Pressed, and dragged.
        rig.point(first);
        rig.frame(vec![button(first, true)]);
        rig.rest();
        let mut shown = vec![("pressed", tips(&rig).len())];
        rig.point(first + vec2(12.0, 1.0));
        shown.push(("dragged in its row", tips(&rig).len()));
        rig.point(first + vec2(12.0, 2.0 * step));
        shown.push(("dragged over another row", tips(&rig).len()));
        let want = [
            ("pressed", 0),
            ("dragged in its row", 0),
            ("dragged over another row", 0),
        ];
        assert_eq!(shown, want);
        rig.frame(vec![button(first + vec2(12.0, 2.0 * step), false)]);
        rig.settle();

        // With the menu open.
        let mut rig = long_rig(40, 12.0, 1.0);
        rig.point(first);
        assert_eq!(tips(&rig).len(), 1);
        click_button(&mut rig, first, egui::PointerButton::Secondary);
        rig.rest();
        assert_eq!(tips(&rig), Vec::<String>::new(), "menu open");
        rig.point(first + vec2(4.0, 0.0));
        assert_eq!(tips(&rig), Vec::<String>::new(), "menu open, pointer moved");
    }

    #[test]
    fn no_title_for_a_row_that_came_under_a_resting_pointer() {
        let mut rig = long_rig(200, 12.0, 1.0);
        let first = name_at(&mut rig, 0);
        let none = Vec::<String>::new();
        rig.point(first);
        assert_eq!(tips(&rig), [long_title(0)]);

        // The wheel is the pointer's own.
        rig.frame(vec![egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, -5.0 * band(12.0)),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
        }]);
        rig.settle();
        rig.rest();
        let row = (rig.offset() / band(12.0)).round() as usize;
        assert!(row > 0);
        assert_eq!(tips(&rig), [long_title(row)], "wheel");

        // The keyboard's scroll.
        rig.app.playlists[0].cursor = Some(row);
        rig.act(Action::Cursor(Move::Page(1), false));
        rig.act(Action::Cursor(Move::Page(1), false));
        assert_ne!((rig.offset() / band(12.0)).round() as usize, row);
        assert_eq!(tips(&rig), none, "page down");
        rig.point(first + vec2(1.0, 0.0));
        assert_eq!(tips(&rig).len(), 1, "moved");

        // A removal, then an undo.
        rig.app.playlists[0].selected = [(rig.offset() / band(12.0)).round() as usize].into();
        rig.act(Action::RemoveSelected);
        assert_eq!(tips(&rig), none, "removal");
        rig.point(first + vec2(2.0, 0.0));
        assert_eq!(tips(&rig).len(), 1, "moved after the removal");
        rig.act(Action::UndoRemove);
        assert_eq!(tips(&rig), none, "undo");

        // Playback scrolls to the track that now plays.
        rig.point(first + vec2(3.0, 0.0));
        rig.app.ui.scroll_to = Some((150, ScrollMode::Nearest));
        rig.rest();
        assert!(rig.offset() > 100.0 * band(12.0));
        assert_eq!(tips(&rig), none, "another track");

        // Away and back again, without a move.
        let mut rig = long_rig(200, 12.0, 1.0);
        rig.point(first);
        assert_eq!(tips(&rig), [long_title(0)]);
        rig.app.playlists[0].selected = [0].into();
        rig.act(Action::RemoveSelected);
        rig.act(Action::UndoRemove);
        let undone = tips(&rig);
        rig.point(first + vec2(1.0, 0.0));
        assert_eq!(tips(&rig), [long_title(0)]);
        rig.app.playlists[0].cursor = Some(0);
        for _ in 0..2 {
            rig.act(Action::Cursor(Move::Page(1), false));
        }
        assert!(rig.offset() > 0.0);
        for _ in 0..2 {
            rig.act(Action::Cursor(Move::Page(-1), false));
        }
        assert_eq!(rig.offset(), 0.0);
        let paged = tips(&rig);
        assert_eq!((undone, paged), (none.clone(), none), "undo, page back");
    }

    #[test]
    fn a_title_cut_only_in_the_lens_has_no_tooltip() {
        let mut rig = Rig::new(3, 12.0, 1.0);
        // Fits at rest, not at the lens's size.
        let title = "w".repeat(60);
        rig.app.playlists[0].tracks[0].title = Some(title.clone());
        rig.settle();
        let line = galleys(&rig, &title)[0].2;
        rig.app.playlists[0].cursor = Some(0);
        rig.app.ui.cursor_moved = Some(0);
        rig.frame(Vec::new());
        let found = galleys(&rig, &title);
        assert_eq!(found.len(), 2);
        assert!(!found[0].1 && found[1].1, "{found:?}");
        rig.frame(vec![egui::Event::PointerMoved(line.center())]);
        rig.frame(Vec::new());
        rig.time += 0.6;
        for _ in 0..3 {
            rig.app.ui.cursor_moved = Some(0);
            rig.frame(Vec::new());
        }
        assert_eq!(galleys(&rig, &title).len(), 2, "no tooltip");
    }

    #[test]
    fn a_row_with_no_room_for_its_title_still_has_a_tooltip() {
        let mut rig = long_rig(3, 24.0, 1.0);
        rig.app.playlists[0].tracks[0].duration_ms = Some(360_000_000);
        rig.app.playlists[0].selected = [0].into();
        rig.app.enqueue_selected();
        rig.width = 150.0;
        rig.settle();
        assert_eq!(
            galleys(&rig, &long_title(0)),
            [],
            "nothing over the duration"
        );
        let y = galleys(&rig, "[1]")[0].2.center().y;
        rig.point(pos2(75.0, y));
        assert_eq!(tips(&rig), [long_title(0)]);
    }

    #[test]
    fn a_longer_list_costs_no_more_per_frame() {
        let [small, large] = [100, 10_000].map(|n| {
            let (mut app, _ports) = App::for_test(crate::config::Config::default(), None);
            app.playlists = vec![Playlist::new("Default")];
            app.active = 0;
            app.playlists[0].tracks = numbered(n);
            for (i, t) in app.playlists[0].tracks.iter_mut().enumerate() {
                t.title = Some(long_title(i));
            }
            let ctx = egui::Context::default();
            app.theme.apply(&ctx);
            let out = frames(&mut app, &ctx, vec2(560.0, 400.0), 3);
            let titles = crate::ui::painted_texts(&out)
                .iter()
                .filter(|(t, _)| t.contains("very long title"))
                .count();
            out.drop_without_applying_deltas();
            assert!(titles <= 400 / 17 + 2, "{n} rows: {titles} titles painted");
            ctx.fonts(|f| f.num_galleys_in_cache())
        });
        assert!(small.abs_diff(large) <= 2, "{small} and {large} galleys");
    }
}
