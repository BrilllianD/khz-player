//! Playlist editor: tabs, track list, ADD/REM/SEL/MISC/LIST menus.

use std::collections::HashSet;
use std::path::PathBuf;

use egui::{Align2, FontId, Rect, RichText, Sense, Ui, pos2, vec2};

use super::confirm_dialog;
use crate::app::{App, Confirm, Prompt, PromptKind};
use crate::audio::PlayerState;
use crate::dialog::Purpose;
use crate::library::{Meta, Track, format_duration};

const ROW_H: f32 = 17.0;

/// A row is greyed when its file failed to play or the tag read found it gone.
/// No file system access: this runs for every visible row each frame.
fn row_muted(t: &Track, failed: &HashSet<PathBuf>) -> bool {
    failed.contains(&t.path) || t.meta == Meta::Missing
}

/// Where a scrolled-to row lands in the view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollMode {
    /// A third of the way down.
    Third,
    /// The nearest edge, so stepping row by row does not jump.
    Nearest,
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let theme = app.theme.clone();
    let full = ui.max_rect().shrink(4.0);
    ui.scope_builder(egui::UiBuilder::new().max_rect(full), |ui| {
        tabs(app, ui);
        let footer_h = 24.0;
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
    egui::ScrollArea::horizontal()
        .id_salt("pl-tabs")
        .max_height(22.0)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for (i, p) in app.playlists.iter().enumerate() {
                    let playing = i == app.playing_list && app.state != PlayerState::Stopped;
                    let text = if playing {
                        RichText::new(format!("▸ {}", p.name))
                    } else {
                        RichText::new(&p.name)
                    };
                    let resp = ui.selectable_label(i == app.active, text.monospace());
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
        confirm_dialog::request(app, Confirm::DeletePlaylist(i));
    }
    if let Some(kind) = action {
        let text = match &kind {
            PromptKind::RenamePlaylist(i) => app.playlists[*i].name.clone(),
            _ => String::new(),
        };
        app.ui.prompt = Some(Prompt {
            kind,
            text,
            focus: true,
        });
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
    app.ui.playlist_page_rows = ((ui.available_height() / ROW_H).floor() as usize).max(1);
    let active = app.active;
    let is_playing_list = active == app.playing_list && app.now.is_some();
    let n = app.playlists[active].len();
    let list = list_id(app.playlists[active].id, active);
    let scroll = take_scroll(&mut app.ui.scroll_to, n);
    if n == 0 {
        ui.painter().text(
            ui.max_rect().center(),
            Align2::CENTER_CENTER,
            "Empty — drop files, press L, or add from the library (Alt+L)",
            FontId::monospace(11.0),
            theme.text_dim,
        );
        return;
    }
    let num_w = format!("{n}").len() as f32 * 7.5 + 12.0;
    let font = FontId::monospace(12.0);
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
    // Scroll offset and height of the list as last shown.
    let view_id = list.with("view");
    if let Some((row, mode)) = scroll {
        let view = ui.ctx().data(|d| d.get_temp::<(f32, f32)>(view_id));
        let view = view.unwrap_or((f32::NAN, ui.available_height()));
        if let Some(y) = scroll_target(row, view, mode) {
            area = area.vertical_scroll_offset(y);
        }
    }
    // show_rows takes its row stride from this ui's spacing, so zero it here,
    // not inside the closure, or rows drift from where egui puts them.
    ui.spacing_mut().item_spacing.y = 0.0;
    let out = area.show_rows(ui, ROW_H, n, |ui, range| {
        let pl = &app.playlists[active];
        for i in range {
            let t = &pl.tracks[i];
            let (_, rect) = ui.allocate_space(vec2(ui.available_width(), ROW_H));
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
                pos2(rect.left() + num_w - 6.0, rect.center().y),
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
            if pos.y < clip.top() + ROW_H {
                ui.scroll_with_delta(vec2(0.0, 6.0));
            } else if pos.y > clip.bottom() - ROW_H {
                ui.scroll_with_delta(vec2(0.0, -6.0));
            }
        }
    });
    let view = (out.state.offset.y, out.inner_rect.height());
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

    let pl = &mut app.playlists[active];
    if let Some((i, m)) = clicked {
        pl.cursor = Some(i);
        if m.shift
            && let Some(a) = pl.anchor
        {
            let (lo, hi) = (a.min(i), a.max(i));
            if !m.ctrl {
                pl.selected.clear();
            }
            pl.selected.extend(lo..=hi);
        } else if m.ctrl {
            if !pl.selected.remove(&i) {
                pl.selected.insert(i);
            }
            pl.anchor = Some(i);
        } else {
            pl.selected.clear();
            pl.selected.insert(i);
            pl.anchor = Some(i);
        }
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
fn scroll_target(row: usize, (top, height): (f32, f32), mode: ScrollMode) -> Option<f32> {
    let y = row as f32 * ROW_H;
    if y >= top && y + ROW_H <= top + height {
        return None;
    }
    match mode {
        ScrollMode::Third => Some((y - height / 3.0).max(0.0)),
        ScrollMode::Nearest if y < top => Some(y),
        ScrollMode::Nearest => Some((y + ROW_H - height).max(0.0)),
    }
}

fn footer(app: &mut App, ui: &mut Ui) {
    let theme = app.theme.clone();
    ui.add_space(3.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        let mut edited = false;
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
                app.ui.prompt = Some(Prompt {
                    kind: PromptKind::AddPath,
                    text: String::new(),
                    focus: true,
                });
                ui.close();
            }
            if ui.button("Download URL… (Ctrl+L)").clicked() {
                app.ui.prompt_keep_video = app.cfg.download.keep_video;
                app.ui.prompt = Some(Prompt {
                    kind: PromptKind::Download,
                    text: String::new(),
                    focus: true,
                });
                ui.close();
            }
            let has_rows = !app.downloads().is_empty();
            if ui
                .add_enabled(has_rows, egui::Button::new("Downloads…"))
                .clicked()
            {
                app.ui.jobs_open = true;
                ui.close();
            }
            if ui.button("Whole library").clicked() {
                let all: Vec<usize> = (0..app.library.len()).collect();
                app.add_library_tracks(&all, false);
                ui.close();
            }
        });
        let mut remove_sel = false;
        let mut clear = false;
        ui.menu_button("REM", |ui| {
            let pl = &mut app.playlists[app.active];
            if ui.button("Remove selected (Del)").clicked() {
                remove_sel = true;
                ui.close();
            }
            if ui.button("Crop (keep selected)").clicked() {
                pl.crop_selected();
                edited = true;
                ui.close();
            }
            if ui.button("Remove missing files").clicked() {
                pl.remove_dead();
                edited = true;
                ui.close();
            }
            if ui.button("Remove duplicates").clicked() {
                pl.remove_duplicates();
                edited = true;
                ui.close();
            }
            if ui
                .button("Remove duplicate songs (tags)")
                .on_hover_text("Same artist and title, length within 2 s; keeps the first")
                .clicked()
            {
                pl.remove_duplicate_songs();
                edited = true;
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
            let pl = &mut app.playlists[app.active];
            let lc = |s: &Option<String>| s.as_deref().unwrap_or("").to_lowercase();
            if ui.button("Sort by title").clicked() {
                pl.sort_by(|a, b| {
                    a.display_title()
                        .to_lowercase()
                        .cmp(&b.display_title().to_lowercase())
                });
                edited = true;
                ui.close();
            }
            if ui.button("Sort by artist").clicked() {
                pl.sort_by(|a, b| {
                    (lc(&a.artist), lc(&a.album), a.disc_no, a.track_no).cmp(&(
                        lc(&b.artist),
                        lc(&b.album),
                        b.disc_no,
                        b.track_no,
                    ))
                });
                edited = true;
                ui.close();
            }
            if ui.button("Sort by album").clicked() {
                pl.sort_by(|a, b| {
                    (lc(&a.album), a.disc_no, a.track_no).cmp(&(
                        lc(&b.album),
                        b.disc_no,
                        b.track_no,
                    ))
                });
                edited = true;
                ui.close();
            }
            if ui.button("Sort by path").clicked() {
                pl.sort_by(|a, b| a.path.cmp(&b.path));
                edited = true;
                ui.close();
            }
            ui.separator();
            if ui.button("Reverse").clicked() {
                pl.reverse();
                edited = true;
                ui.close();
            }
            if ui.button("Randomize").clicked() {
                pl.randomize();
                edited = true;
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
                confirm_dialog::request(app, Confirm::DeletePlaylist(app.active));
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
                app.ui.prompt = Some(Prompt {
                    kind,
                    text,
                    focus: true,
                });
                ui.close();
            }
        });
        if remove_sel {
            app.remove_selected();
        }
        if clear {
            confirm_dialog::request(app, Confirm::ClearPlaylist(app.active));
        }
        if edited {
            app.after_playlist_edit();
        }

        let dl = app.download_label();
        let mut open_jobs = false;
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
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
            ui.label(
                RichText::new(format!(
                    "{adding}{sel}{} tracks {}",
                    pl.len(),
                    format_duration(total)
                ))
                .monospace()
                .color(theme.text_dim),
            );
            if let Some(s) = dl {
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
            app.ui.jobs_open = true;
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
        // View shows rows 10..20 (170..340 px).
        let view = (170.0, 170.0);
        assert_eq!(scroll_target(10, view, ScrollMode::Third), None);
        assert_eq!(scroll_target(19, view, ScrollMode::Third), None);
        // Below or above the view: row lands a third of the way down.
        assert_eq!(
            scroll_target(20, view, ScrollMode::Third),
            Some(20.0 * ROW_H - 170.0 / 3.0)
        );
        assert_eq!(
            scroll_target(9, view, ScrollMode::Third),
            Some(9.0 * ROW_H - 170.0 / 3.0)
        );
        // Partly hidden counts as out of view.
        assert!(scroll_target(10, (171.0, 170.0), ScrollMode::Third).is_some());
        // Near the top the offset clamps to 0.
        assert_eq!(
            scroll_target(1, (500.0, 170.0), ScrollMode::Third),
            Some(0.0)
        );
        // No view stored yet (NaN offset): always scroll.
        assert!(scroll_target(0, (f32::NAN, 170.0), ScrollMode::Third).is_some());
    }

    #[test]
    fn scroll_target_nearest_aligns_edge() {
        let view = (170.0, 170.0);
        let n = ScrollMode::Nearest;
        assert_eq!(scroll_target(10, view, n), None);
        assert_eq!(scroll_target(19, view, n), None);
        assert_eq!(
            scroll_target(20, view, n),
            Some(20.0 * ROW_H + ROW_H - 170.0)
        );
        assert_eq!(scroll_target(9, view, n), Some(9.0 * ROW_H));
        assert_eq!(scroll_target(0, (f32::NAN, 170.0), n), Some(0.0));
    }
}
