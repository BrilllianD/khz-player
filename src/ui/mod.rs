pub mod about_dialog;
pub mod confirm_dialog;
pub mod cover;
pub mod dialog_frame;
pub mod eq_panel;
pub mod info_dialog;
pub mod jobs_dialog;
pub mod jump_dialog;
pub mod key_menu;
pub mod library_panel;
pub mod library_select;
pub mod main_panel;
pub mod playlist_panel;
pub mod prompt_dialog;
pub mod row_motion;
pub mod search;
pub mod settings;
pub mod tag_dialog;
pub mod widgets;

use std::time::Instant;

use egui::text::LayoutJob;
use egui::{Button, Frame, Id, Margin, Order, Panel, Pos2, Rect, Sense, pos2, vec2};

use crate::app::{App, Severity};
use crate::config::Config;

pub const MAIN_W: f32 = 560.0;
pub const MAIN_H: f32 = 206.0;
pub const EQ_H: f32 = 200.0;
pub const PLAYLIST_H: f32 = 330.0;
/// Least height of the playlist section at text sizes up to 15; see `playlist_panel::min_height`.
pub const PLAYLIST_MIN_H: f32 = 200.0;
pub const LIBRARY_W: f32 = 420.0;
/// The least width of the library panel.
pub const LIBRARY_MIN_W: f32 = 260.0;

/// Least window height, in points, for the library below the player and the equalizer.
pub fn in_place_h(cfg: &Config) -> f32 {
    MAIN_H + if cfg.show_eq { EQ_H } else { 0.0 } + PLAYLIST_MIN_H
}

/// True when the library takes the playlist's place below the player: it is on, and the window
/// is narrower than `MAIN_W`, or narrower than `MAIN_W` + `LIBRARY_MIN_W` (820 points) and high
/// enough for it below the player and equalizer. `room` is the content size of the whole window
/// in points at the current zoom.
pub fn library_in_place(cfg: &Config, room: egui::Vec2) -> bool {
    // Rounded as `remember_window` rounds, so that both see the same width.
    cfg.show_library
        && (room.x.round() < MAIN_W
            || (room.x.round() < MAIN_W + LIBRARY_MIN_W && room.y.round() >= in_place_h(cfg)))
}

/// True when the library has the equalizer's place too: it is on, the window is narrower than
/// `MAIN_W` and lower than `MAIN_H + EQ_H + PLAYLIST_MIN_H`. Does not look at `cfg.show_eq`.
pub fn library_in_eq_place(cfg: &Config, room: egui::Vec2) -> bool {
    cfg.show_library && room.x.round() < MAIN_W && room.y.round() < MAIN_H + EQ_H + PLAYLIST_MIN_H
}

/// The width the user chose for the library.
pub fn library_w(cfg: &Config) -> f32 {
    cfg.window.library_w.unwrap_or(LIBRARY_W).max(LIBRARY_MIN_W)
}

/// Icon glyphs: Font Awesome codepoints from the Nerd Font when present,
/// plain Unicode otherwise.
pub struct Icons {
    pub prev: &'static str,
    pub play: &'static str,
    pub pause: &'static str,
    pub stop: &'static str,
    pub next: &'static str,
    pub eject: &'static str,
    pub shuffle: &'static str,
    pub repeat: &'static str,
    pub music: &'static str,
    pub settings: &'static str,
    pub search: &'static str,
}

pub fn icons(nerd: bool) -> Icons {
    if nerd {
        Icons {
            prev: "\u{f048}",
            play: "\u{f04b}",
            pause: "\u{f04c}",
            stop: "\u{f04d}",
            next: "\u{f051}",
            eject: "\u{f052}",
            shuffle: "\u{f074}",
            repeat: "\u{f01e}",
            music: "\u{f001}",
            settings: "\u{f013}",
            search: "\u{f002}",
        }
    } else {
        Icons {
            prev: "⏮",
            play: "▶",
            pause: "⏸",
            stop: "⏹",
            next: "⏭",
            eject: "⏏",
            shuffle: "🔀",
            repeat: "⟳",
            music: "♪",
            settings: "⚙",
            search: "🔍",
        }
    }
}

fn section_frame(app: &App) -> Frame {
    Frame::NONE
        .fill(app.theme.bg)
        .inner_margin(Margin::same(0))
        .stroke(egui::Stroke::new(1.0, app.theme.frame))
}

/// Pin while the window settles after a start or a zoom change, and one frame after: App::logic
/// clears the settle before ui runs, while egui still holds the panel rect of the previous
/// (possibly squeezed) frame.
fn library_pinned(settling: bool, was_settling: bool) -> bool {
    settling || was_settling
}

/// The library stands at `cap`, the widest the window allows, while the chosen width is larger.
/// A drag that leaves it there chooses nothing.
fn library_at_limit(w: f32, saved: Option<f32>, cap: f32) -> bool {
    (w - cap).abs() <= 0.5 && saved.unwrap_or(LIBRARY_W) > cap
}

/// Width to write to cfg.window.library_w, if any.
fn library_w_to_save(w: f32, saved: Option<f32>, pinned: bool, cap: f32) -> Option<f32> {
    let capped = library_at_limit(w, saved, cap);
    (!pinned && !capped && w >= LIBRARY_MIN_W && Some(w) != saved).then_some(w)
}

/// The library's contents, under one id wherever they are drawn: the search field, the tree and
/// the scrolling survive a move between the two places.
fn library(app: &mut App, ui: &mut egui::Ui) {
    let builder = egui::UiBuilder::new().id(Id::new("khz.library"));
    ui.scope_builder(builder, |ui| library_panel::show(app, ui));
}

/// The frame of the library, in the accent colour while it has the keys.
fn library_frame(app: &App) -> Frame {
    let border = if app.ui.library_focus {
        app.theme.accent
    } else {
        app.theme.frame
    };
    section_frame(app)
        .inner_margin(Margin::same(4))
        .stroke(egui::Stroke::new(1.0, border))
}

/// Applies the saved width: exact while pinned, default otherwise.
fn library_size(panel: Panel, saved: f32, pinned: bool) -> Panel {
    if pinned {
        panel.exact_size(saved)
    } else {
        panel.default_size(saved)
    }
}

/// Keeps tooltips inside a window narrower than egui's tooltip width; the frame of a tooltip
/// takes 4 points on each side.
fn fit_tooltips(ctx: &egui::Context) {
    let widest = egui::Spacing::default().tooltip_width;
    let width = widest.min(ctx.content_rect().width() - 8.0);
    if ctx.global_style().spacing.tooltip_width != width {
        ctx.all_styles_mut(|s| s.spacing.tooltip_width = width);
    }
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    fit_tooltips(&ctx);

    let mut library_rect = None;
    let cap_id = Id::new("khz.library.cap");
    let room = ctx.content_rect().size();
    let in_place = library_in_place(&app.cfg, room);
    let in_eq_place = library_in_eq_place(&app.cfg, room);
    if app.cfg.show_library && !in_place {
        let settling_id = Id::new("khz.library.settling");
        let was_settling = ctx
            .data(|d| d.get_temp::<bool>(settling_id))
            .unwrap_or(false);
        let settling = app.zoom_settling();
        ctx.data_mut(|d| d.insert_temp(settling_id, settling));
        // The widest library that leaves the main panel `MAIN_W`.
        let cap = (ui.available_width() - MAIN_W).max(LIBRARY_MIN_W);
        // egui keeps a width it had to clamp, so a new cap pins the panel for a frame. The cap
        // is stored only then: a window resized in small steps adds up to a new one.
        let last_cap = ctx.data(|d| d.get_temp::<f32>(cap_id));
        let new_cap = last_cap.is_none_or(|last| (last - cap).abs() > 0.5);
        if new_cap {
            ctx.data_mut(|d| d.insert_temp(cap_id, cap));
        }
        let pinned = library_pinned(settling, was_settling) || new_cap;
        let saved = library_w(&app.cfg);
        let panel = Panel::right("library")
            .resizable(true)
            .min_size(LIBRARY_MIN_W)
            .max_size(cap)
            .frame(library_frame(app));
        let resp = library_size(panel, saved.min(cap), pinned).show(ui, |ui| library(app, ui));
        library_rect = Some(resp.response.rect);
        let w = resp.response.rect.width().round();
        // egui registers a panel's resize handle under this id (`resize_widget_id`).
        let edge = Id::new("library").with("__resize");
        let edge_resp = ctx.read_response(edge);
        if edge_resp.as_ref().is_some_and(|r| r.has_focus()) {
            let grounds = [
                app.theme.bg,
                app.theme.bg_dark,
                app.theme.panel,
                app.theme.bg_darker,
            ];
            let color = crate::theme::Theme::readable_on(
                app.theme.accent,
                &grounds,
                crate::theme::Theme::MARK_CONTRAST,
            );
            let rect = resp.response.rect;
            ui.painter().line_segment(
                [
                    pos2(rect.left() + 1.0, rect.top()),
                    pos2(rect.left() + 1.0, rect.bottom()),
                ],
                egui::Stroke::new(2.0, color),
            );
        }
        // Only a drag of the edge is a choice. Any other width is one the window forced, and
        // egui can keep it for frames after the limit has moved on. The panel takes the
        // released pointer's width on the `drag_stopped` frame.
        if edge_resp
            .as_ref()
            .is_some_and(|r| r.dragged() || r.drag_stopped())
            && !library_at_limit(w, app.cfg.window.library_w, cap)
        {
            app.release_held_width();
            if let Some(w) = library_w_to_save(w, app.cfg.window.library_w, pinned, cap) {
                app.update_cfg(|c| {
                    c.window.library_w = Some(w);
                    // The dragged width is the one on the screen.
                    c.window.library_shown = None;
                });
            }
        }
    } else {
        ctx.data_mut(|d| d.remove::<f32>(cap_id));
    }

    Panel::top("main")
        .exact_size(MAIN_H)
        .resizable(false)
        .show_separator_line(false)
        .frame(section_frame(app))
        .show(ui, |ui| main_panel::show(app, ui));

    if app.cfg.show_eq && !in_eq_place {
        Panel::top("eq")
            .exact_size(EQ_H)
            .resizable(false)
            .show_separator_line(false)
            .frame(section_frame(app))
            .show(ui, |ui| eq_panel::show(app, ui));
    }

    let playlist_painted = app.cfg.show_playlist && !in_place;
    let frame = if in_place {
        library_frame(app)
    } else {
        let border = if app.ui.playlist_focus {
            app.theme.accent
        } else {
            app.theme.frame
        };
        section_frame(app).stroke(egui::Stroke::new(1.0, border))
    };
    let central = egui::CentralPanel::default().frame(frame).show(ui, |ui| {
        if in_place {
            library(app, ui);
        } else if app.cfg.show_playlist {
            playlist_panel::show(app, ui);
        }
    });
    if in_place {
        library_rect = Some(central.response.rect);
    }
    if !playlist_painted {
        // Or an effect not yet painted would start when the list is shown again.
        app.ui.row_motion = Default::default();
    }
    // No list took the request: it must not open a menu in a later frame.
    app.ui.key_menu.take_ask();
    let press = ctx.input(|i| {
        i.pointer
            .primary_pressed()
            .then(|| i.pointer.interact_pos())
            .flatten()
    });
    if let Some(pos) = press {
        app.ui.playlist_focus = playlist_painted && central.response.rect.contains(pos);
        app.ui.library_focus = library_rect.is_some_and(|r| r.contains(pos));
    }
    if !app.cfg.show_playlist {
        app.ui.playlist_focus = false;
    }
    if !app.cfg.show_library {
        app.ui.library_focus = false;
    }

    prompt_dialog::show(app, &ctx);
    confirm_dialog::show(app, &ctx);
    jump_dialog::show(app, &ctx);
    info_dialog::show(app, &ctx);
    tag_dialog::show(app, &ctx);
    jobs_dialog::show(app, &ctx);
    settings::show(app, &ctx);
    about_dialog::show(app, &ctx);
    if let Some(id) = toasts(app, &ctx) {
        app.open_jobs_at(id);
    }
    resize_grip(&ctx, &app.theme);
}

/// The messages, newest lowest, at the bottom right, over the panels and every dialog.
/// Clicks pass through a message only while no dialog is open; with a dialog, the areas of
/// `dialog_frame::scaled_modal` (fed by `set_messages`) and the covers over an open list take
/// them. "Details" returns the row id of the clicked download.
fn toasts(app: &App, ctx: &egui::Context) -> Option<u64> {
    if app.ui.toasts.is_empty() {
        dialog_frame::set_messages(ctx, Vec::new());
        return None;
    }
    let screen = ctx.content_rect();
    let room = Rect::from_min_max(
        screen.min + vec2(8.0, main_panel::TITLE_H + 8.0),
        screen.max - vec2(12.0, 8.0),
    );
    if !room.is_positive() {
        dialog_frame::set_messages(ctx, Vec::new());
        return None;
    }
    // Over the modal, whose backdrop would take the click and close it.
    let order = if app.ui.modals.any_open() {
        Order::Tooltip
    } else {
        Order::Middle
    };
    // A non-interactable area lets clicks through while no dialog is open. With a dialog they
    // are taken by the areas of `scaled_modal` and, over an open list, by the covers below.
    let messages = egui::Area::new(Id::new("toasts"))
        .fixed_pos(room.min)
        .order(order)
        .interactable(false)
        .show(ctx, |ui| paint_toasts(app, ui, room));
    let (buttons, frames) = messages.inner;
    if app.ui.modals.any_open() && egui::Popup::is_any_open(ctx) {
        // Over the open list (Foreground) and under the message and its button (Tooltip): a click
        // on a covered message presses no list row.
        for (i, frame) in frames.iter().enumerate() {
            let id = Id::new(("toast-cover", i));
            let layer = egui::LayerId::new(Order::Foreground, id);
            let appearing = !ctx.memory(|m| m.areas().visible_last_frame(&layer));
            let cover = egui::Area::new(id)
                .fixed_pos(frame.min)
                .order(Order::Foreground)
                .sense(Sense::hover())
                .movable(false)
                .show(ctx, |ui| {
                    ui.allocate_rect(*frame, Sense::CLICK | Sense::DRAG);
                });
            ctx.move_to_top(cover.response.layer_id);
            if appearing {
                ctx.request_repaint();
            }
        }
    }
    dialog_frame::set_messages(ctx, frames);
    let mut clicked = None;
    for (at, pos, id) in buttons {
        let button = egui::Area::new(Id::new(("toast-details", at)))
            .fixed_pos(pos)
            .order(order)
            .sense(Sense::hover())
            .movable(false)
            .show(ctx, |ui| ui.add(details_button()).clicked());
        ctx.set_sublayer(messages.response.layer_id, button.response.layer_id);
        if button.inner {
            clicked = Some(id);
        }
    }
    clicked
}

fn details_button() -> Button<'static> {
    Button::new("Details")
        .small()
        .sense(Sense::click_and_drag())
}

/// Paints the newest messages that fit `room`; returns where the buttons go, each with the time
/// of its message and the row id of its download, and the frame of each painted message.
fn paint_toasts(
    app: &App,
    ui: &mut egui::Ui,
    room: Rect,
) -> (Vec<(Instant, Pos2, u64)>, Vec<Rect>) {
    // Between the text and the edge of its frame, the stroke included.
    const PAD: egui::Vec2 = vec2(7.0, 2.0);
    const GAP: f32 = 6.0;
    let font = egui::TextStyle::Body.resolve(ui.style());
    // Measured in a child that takes no room and shows nothing.
    let button = ui
        .new_child(egui::UiBuilder::new().sizing_pass().invisible())
        .add(details_button())
        .rect
        .size();
    let mut buttons = Vec::new();
    let mut frames = Vec::new();
    let mut bottom = room.bottom();
    for (i, (msg, at, severity)) in app.ui.toasts.iter().rev().take(4).enumerate() {
        let (border, beside) = match severity {
            Severity::Failure => (app.theme.warn, 0.0),
            Severity::Notice => (app.theme.frame, 0.0),
            Severity::DownloadFailed(_) => (app.theme.warn, GAP + button.x),
        };
        let mut job = LayoutJob::simple(
            msg.clone(),
            font.clone(),
            app.theme.text_bright,
            room.width().min(534.0) - 2.0 * PAD.x - beside,
        );
        if job.wrap.max_width <= 0.0 {
            break;
        }
        let mut galley = ui.fonts_mut(|f| f.layout_job(job.clone()));
        let fits = bottom - room.top() - 2.0 * PAD.y;
        if galley.size().y > fits {
            // Older messages are left out; the newest is cut instead.
            let line = galley.rows.first().map_or(0.0, |r| r.height());
            if i > 0 || line <= 0.0 || line > fits {
                break;
            }
            job.wrap.max_rows = (fits / line) as usize;
            galley = ui.fonts_mut(|f| f.layout_job(job));
        }
        let size = galley.size() + 2.0 * PAD + vec2(beside, 0.0);
        let frame = Rect::from_min_size(pos2(room.right() - size.x, bottom - size.y), size);
        ui.painter().rect(
            frame,
            0.0,
            app.theme.bg_darker,
            egui::Stroke::new(1.0, border),
            egui::StrokeKind::Inside,
        );
        let text = Rect::from_min_size(frame.min + PAD, galley.size());
        if let Severity::DownloadFailed(id) = *severity {
            let line = galley.rows.first().map_or(0.0, |r| r.height());
            let x = frame.right() - PAD.x - button.x;
            buttons.push((*at, pos2(x, text.top() + (line - button.y) / 2.0), id));
        }
        ui.put(text, egui::Label::new(galley));
        frames.push(frame);
        bottom = frame.top() - 1.0;
    }
    (buttons, frames)
}

/// Bottom-right corner handle for resizing the undecorated window.
fn resize_grip(ctx: &egui::Context, theme: &crate::theme::Theme) {
    let screen = ctx.content_rect();
    let size = 12.0;
    let rect =
        egui::Rect::from_min_size(screen.max - egui::vec2(size, size), egui::vec2(size, size));
    egui::Area::new(Id::new("resize-grip"))
        .fixed_pos(rect.min)
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            let (resp, painter) = ui.allocate_painter(rect.size(), egui::Sense::DRAG);
            let c = if resp.hovered() {
                theme.accent
            } else {
                theme.frame
            };
            for k in 1..=3 {
                let o = k as f32 * 3.5;
                painter.line_segment(
                    [
                        egui::pos2(rect.max.x - o, rect.max.y - 1.0),
                        egui::pos2(rect.max.x - 1.0, rect.max.y - o),
                    ],
                    egui::Stroke::new(1.0, c),
                );
            }
            if resp.hovered() {
                ctx.set_cursor_icon(egui::CursorIcon::ResizeNwSe);
            }
            if resp.drag_started() {
                ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(
                    egui::viewport::ResizeDirection::SouthEast,
                ));
            }
        });
}

/// Every painted text of `out` that shows inside its clip rect, with the rect of its glyphs.
#[cfg(test)]
pub(crate) fn painted_texts(out: &egui::FullOutput) -> Vec<(String, egui::Rect)> {
    fn collect(shape: &egui::Shape, clip: egui::Rect, out: &mut Vec<(String, egui::Rect)>) {
        match shape {
            egui::Shape::Text(t) => {
                let r = t.visual_bounding_rect();
                if clip.intersects(r) {
                    out.push((t.galley.text().to_owned(), r));
                }
            }
            egui::Shape::Vec(v) => v.iter().for_each(|s| collect(s, clip, out)),
            _ => {}
        }
    }
    let mut found = Vec::new();
    for c in &out.shapes {
        collect(&c.shape, c.clip_rect, &mut found);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, LibraryView};
    use crate::download::ToolStatus;
    use crate::library::Track;
    use crate::playlist::Playlist;
    use crate::playlist::Repeat;
    use crate::shortcuts::{self, Action};
    use egui::{Event, PointerButton, Pos2, Rect, Vec2, pos2, vec2};

    #[test]
    fn library_width_not_saved_while_pinned() {
        let save = |w, saved, pinned| library_w_to_save(w, saved, pinned, 1000.0);
        assert_eq!(save(350.0, Some(700.0), true), None);
        assert_eq!(save(700.0, Some(700.0), false), None);
        assert_eq!(save(520.0, Some(700.0), false), Some(520.0));
        assert_eq!(save(200.0, Some(700.0), false), None);
        // At the limit the window set.
        assert_eq!(library_w_to_save(420.0, Some(700.0), false, 420.4), None);
        assert_eq!(library_w_to_save(260.0, None, false, 260.0), None);
        assert_eq!(
            library_w_to_save(420.0, Some(300.0), false, 420.0),
            Some(420.0)
        );
        assert!(library_pinned(false, true));
        assert!(library_pinned(true, false));
        assert!(!library_pinned(false, false));
    }

    fn frame(ctx: &egui::Context, screen_w: f32, pinned: bool) -> f32 {
        let mut w = 0.0;
        for _ in 0..2 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(screen_w, 600.0))),
                ..Default::default()
            };
            ctx.run_ui(input, |ui| {
                let panel = Panel::right("lib").resizable(true).min_size(260.0);
                let resp = library_size(panel, 700.0, pinned).show(ui, |ui| {
                    ui.take_available_width();
                });
                w = resp.response.rect.width().round();
            })
            .drop_without_applying_deltas();
        }
        w
    }

    #[test]
    fn pinned_library_keeps_saved_width_through_squeeze() {
        let ctx = egui::Context::default();
        assert_eq!(frame(&ctx, 1600.0, false), 700.0);
        assert!(frame(&ctx, 500.0, true) <= 500.0);
        assert_eq!(frame(&ctx, 1600.0, true), 700.0);
        assert_eq!(frame(&ctx, 1600.0, false), 700.0);
    }

    // Control for egui 0.36: documents that an unpinned panel keeps the clamped width. Delete it
    // when an egui upgrade stops keeping that width.
    #[test]
    fn unpinned_library_stays_squeezed() {
        let ctx = egui::Context::default();
        frame(&ctx, 1600.0, false);
        frame(&ctx, 500.0, false);
        assert!(frame(&ctx, 1600.0, false) < 700.0);
    }

    fn library_width(ctx: &egui::Context) -> f32 {
        let state = egui::PanelState::load(ctx, Id::new("library")).expect("the library");
        state.size().x.round()
    }

    /// Frames of a window `width` points wide, each followed by the app's own look at the window,
    /// so that the start-up settle ends and a held width is released as in the app.
    fn resize(app: &mut App, ctx: &egui::Context, width: f32, frames: usize) {
        let later = std::time::Instant::now() + std::time::Duration::from_secs(60);
        for _ in 0..frames {
            texts(app, ctx, vec2(width, 606.0), Vec::new());
            app.sync_zoom(ctx, later);
        }
    }

    /// A window `width` points wide with the library saved at `saved`, settled.
    fn with_library(
        saved: Option<f32>,
        width: f32,
        dir: &str,
    ) -> (App, impl Sized + use<>, egui::Context) {
        let (mut app, ports) = strip_app(true, false, dir);
        app.update_cfg(|c| c.window.library_w = saved);
        let ctx = themed(&mut app, vec2(width, 606.0), 1.0);
        resize(&mut app, &ctx, width, 3);
        assert!(!app.window_settling());
        (app, ports, ctx)
    }

    fn main_width(ctx: &egui::Context) -> f32 {
        let state = egui::PanelState::load(ctx, Id::new("main")).expect("the player");
        state.outer_rect.width().round()
    }

    #[test]
    fn library_in_place_below_820_points_with_room_for_it() {
        for (show_eq, h) in [(true, 606.0), (false, 406.0)] {
            let mut cfg = Config {
                show_eq,
                show_library: true,
                ..Config::default()
            };
            assert_eq!(in_place_h(&cfg), h);
            for (w, narrow) in [(819.0, true), (819.4, true), (819.5, false), (820.0, false)] {
                assert_eq!(library_in_place(&cfg, vec2(w, h)), narrow, "{w}, {show_eq}");
                assert!(!library_in_place(&cfg, vec2(w, h - 1.0)), "{w}, {show_eq}");
            }
            cfg.show_library = false;
            assert!(!library_in_place(&cfg, vec2(400.0, h)), "library off");
        }
    }

    #[test]
    fn the_library_is_below_the_player_under_560_points() {
        // (width, height, below the player, in the equalizer's place)
        let rows: &[(f32, f32, bool, bool)] = &[
            (559.4, 400.0, true, true),
            (559.5, 400.0, false, false),
            (400.0, 605.4, true, true),
            (400.0, 605.5, true, false),
            (400.0, 400.0, true, true),
            (400.0, 605.0, true, true),
            (300.0, 400.0, true, true),
            (559.0, 400.0, true, true),
            (560.0, 400.0, false, false),
            (400.0, 206.0, true, true),
            (400.0, 500.0, true, true),
            (400.0, 606.0, true, false),
            (400.0, 706.0, true, false),
            (819.0, 606.0, true, false),
            (820.0, 606.0, false, false),
        ];
        for show_eq in [true, false] {
            for show_library in [true, false] {
                for &(w, h, below, eq_place) in rows {
                    let cfg = Config {
                        show_eq,
                        show_library,
                        ..Config::default()
                    };
                    let state = format!("{w}x{h}, eq {show_eq}, library {show_library}");
                    let room = vec2(w, h);
                    assert_eq!(
                        library_in_place(&cfg, room),
                        show_library && below,
                        "{state}: below the player"
                    );
                    assert_eq!(
                        library_in_eq_place(&cfg, room),
                        show_library && eq_place,
                        "{state}: in the equalizer's place"
                    );
                }
            }
        }
    }

    #[test]
    fn a_low_narrow_window_shows_whole_panels() {
        for (w, h) in [
            (400.0, 400.0),
            (400.0, 605.0),
            (300.0, 400.0),
            (559.0, 400.0),
        ] {
            for zoom in [0.75, 1.0, 2.0] {
                let state = format!("{w}x{h}, zoom {zoom}");
                let window = SmallWindow {
                    w,
                    h,
                    eq: true,
                    playlist: true,
                    library: true,
                };
                let size = vec2(w, h);
                let (mut app, _ports) = window.app("window-low-narrow-dl", 12.0);
                let ctx = themed(&mut app, size, zoom);
                check_panels(
                    &mut app,
                    &ctx,
                    SmallWindow {
                        eq: false,
                        playlist: false,
                        library: false,
                        ..window
                    },
                    size,
                    &state,
                );
                let found = settle(&mut app, &ctx, size, Vec::new(), 2);
                assert_eq!(main_width(&ctx), w, "{state}");
                let below = Rect::from_min_max(pos2(0.0, MAIN_H), pos2(w, h));
                let library = found.iter().find(|(t, _)| t == "LIBRARY").expect(&state).1;
                assert!(below.contains_rect(library), "{state}: {library:?}");
                let rescan = found.iter().find(|(t, _)| t == "Rescan").expect(&state).1;
                assert!(below.contains_rect(rescan), "{state}: {rescan:?}");
                for text in ["AUTO", "PRE", "LIST"] {
                    assert!(!has(&found, text), "{text:?} painted, {state}");
                }
            }
        }

        // The library is below the player and paints nothing over it.
        let window = SmallWindow {
            w: 400.0,
            h: 206.0,
            eq: true,
            playlist: true,
            library: true,
        };
        let size = vec2(400.0, 206.0);
        let (mut app, _ports) = window.app("window-low-narrow-dl", 12.0);
        let ctx = themed(&mut app, size, 1.0);
        let found = settle(&mut app, &ctx, size, Vec::new(), 5);
        // With the library off, only the player's texts lie above `MAIN_H`.
        let (mut plain, _ports) = SmallWindow {
            library: false,
            ..window
        }
        .app("window-low-narrow-dl", 12.0);
        let plain_ctx = themed(&mut plain, size, 1.0);
        let player: Vec<String> = settle(&mut plain, &plain_ctx, size, Vec::new(), 5)
            .into_iter()
            .filter(|(_, r)| r.top() < MAIN_H)
            .map(|(t, _)| t)
            .collect();
        for (t, r) in &found {
            if r.top() < MAIN_H {
                assert!(player.contains(t), "{t:?} at {r:?} over the player");
            }
        }

        // The EQ light is off while the library has the equalizer's place.
        let off = eq_light(400.0, 606.0, false, true);
        let on = eq_light(400.0, 606.0, true, false);
        assert_ne!(on, off);
        assert_eq!(eq_light(400.0, 605.0, true, true), off, "in the place");
        assert_eq!(
            eq_light(400.0, 606.0, true, true),
            on,
            "below the equalizer"
        );
    }

    #[test]
    fn narrow_library_stands_below_the_player() {
        let size = vec2(400.0, 706.0);
        for (show_eq, show_playlist) in [(true, true), (true, false), (false, true), (false, false)]
        {
            let state = format!("equalizer {show_eq}, playlist {show_playlist}");
            let (mut app, _ports) = strip_app(true, false, "library-in-place");
            app.update_cfg(|c| {
                c.show_eq = show_eq;
                c.show_playlist = show_playlist;
                // The default is the user's own music folder, which no test may scan.
                c.library_roots = Vec::new();
                c.window.library_w = Some(300.0);
            });
            let saved = format!("{:?}", app.cfg.window);
            let ctx = egui::Context::default();
            app.theme.apply(&ctx);
            let below = MAIN_H + if show_eq { EQ_H } else { 0.0 };
            // The first frame of a narrow start already.
            let first = texts(&mut app, &ctx, size, Vec::new());
            resize(&mut app, &ctx, size.x, 3);
            let settled = texts(&mut app, &ctx, size, Vec::new());
            for found in [first, settled] {
                let rescan = found.iter().find(|(t, _)| t == "Rescan").expect(&state);
                assert!(rescan.1.top() > below, "{state}: {rescan:?}");
                assert!(has(&found, "Add music folder…"), "{state}: {found:?}");
                assert!(!has(&found, "LIST"), "{state}: {found:?}");
            }
            assert_eq!(main_width(&ctx), 400.0, "{state}");
            assert_eq!(format!("{:?}", app.cfg.window), saved, "{state}");
        }

        let (mut app, _ports) = strip_app(false, false, "library-in-place-off");
        let ctx = themed(&mut app, size, 1.0);
        let found = settle(&mut app, &ctx, size, Vec::new(), 3);
        assert!(has(&found, "LIST") && !has(&found, "Rescan"), "{found:?}");
    }

    #[test]
    fn library_leaves_the_main_panel_its_width() {
        for saved in [Some(420.0), None] {
            for (width, library) in [(820.0, 260.0), (980.0, 420.0)] {
                let (app, _ports, ctx) = with_library(saved, width, "library-cap");
                assert_eq!(library_width(&ctx), library, "{saved:?}, window {width}");
                assert_eq!(app.cfg.window.library_w, saved, "window {width}");
            }
        }
        let (_app, _ports, ctx) = with_library(Some(420.0), 1200.0, "library-cap");
        assert_eq!(library_width(&ctx), 420.0);
        // A wider choice from an earlier version is shown at the limit and kept.
        let (app, _ports, ctx) = with_library(Some(700.0), 980.0, "library-cap");
        assert_eq!(library_width(&ctx), 420.0);
        assert_eq!(app.cfg.window.library_w, Some(700.0));
    }

    #[test]
    fn library_width_returns_when_the_window_grows() {
        for saved in [Some(420.0), Some(700.0), None] {
            let (mut app, _ports, ctx) = with_library(saved, 1400.0, "library-grow");
            let chosen = saved.unwrap_or(LIBRARY_W);
            let at = |app: &mut App, width: f32| {
                resize(app, &ctx, width, 3);
                library_width(&ctx)
            };
            assert_eq!(at(&mut app, 1400.0), chosen);
            // Here the library stands below the player.
            resize(&mut app, &ctx, 560.0, 3);
            assert_eq!(main_width(&ctx), 560.0);
            assert_eq!(at(&mut app, 1400.0), chosen);

            // Half a point a frame, as a drag of the window's edge at scale 2.
            let steps = (0..=1680).map(|i| 1400.0 - i as f32 * 0.5);
            for width in steps.clone().chain(steps.rev()) {
                resize(&mut app, &ctx, width, 1);
            }
            assert!((library_width(&ctx) - chosen).abs() <= 1.0, "{saved:?}");

            // Hidden at one size and shown at another: right from the first frame.
            for (hidden_at, shown_at) in [(1400.0, 560.0), (560.0, 1400.0)] {
                resize(&mut app, &ctx, hidden_at, 3);
                app.update_cfg(|c| c.show_library = false);
                resize(&mut app, &ctx, shown_at, 3);
                app.update_cfg(|c| c.show_library = true);
                texts(&mut app, &ctx, vec2(shown_at, 606.0), Vec::new());
                let (got, want) = if shown_at == 560.0 {
                    (main_width(&ctx), 560.0)
                } else {
                    (library_width(&ctx), chosen)
                };
                assert_eq!(got, want, "{saved:?}, at {shown_at}");
            }
            assert_eq!(app.cfg.window.library_w.unwrap_or(LIBRARY_W), chosen);
        }
    }

    #[test]
    fn a_width_forced_by_the_window_is_never_saved() {
        // Window widths, in points, after a much wider one.
        let pixel_by_pixel: Vec<f32> = (0..1400).map(|i| 861.2 + i as f32 * 0.4).collect();
        let back_and_forth = vec![860.5, 860.0, 861.0, 1400.0];
        for (zoom, widths) in [(2.5, pixel_by_pixel), (2.0, back_and_forth)] {
            for saved in [Some(420.0), Some(700.0), None] {
                let (mut app, _ports, ctx) = with_library(saved, 1400.0, "library-forced");
                ctx.set_zoom_factor(zoom);
                texts(&mut app, &ctx, vec2(1400.0, 606.0), Vec::new());
                assert_eq!(ctx.pixels_per_point(), zoom);
                // A floating window: the width is the user's, only the library's is forced.
                app.release_held_width();
                for &width in &widths {
                    texts(&mut app, &ctx, vec2(width, 606.0), Vec::new());
                    assert_eq!(app.cfg.window.library_w, saved, "window {width}");
                }
                let chosen = saved.unwrap_or(LIBRARY_W);
                assert!((library_width(&ctx) - chosen).abs() <= 1.0, "{saved:?}");
            }
        }
    }

    #[test]
    fn a_drag_of_the_library_edge_stops_at_the_limit() {
        let size = vec2(980.0, 606.0);
        let (mut app, _ports, ctx) = with_library(Some(700.0), size.x, "library-drag");
        // `last` is the pointer's place on the frame that releases the button.
        let drag_to = |app: &mut App, from: f32, to: f32, last: f32| {
            let at = |x| Pos2::new(x, 400.0);
            let button = |x, pressed| Event::PointerButton {
                pos: at(x),
                button: PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            for events in [
                vec![Event::PointerMoved(at(from))],
                vec![button(from, true)],
                vec![Event::PointerMoved(at((from + to) / 2.0))],
                vec![Event::PointerMoved(at(to))],
                Vec::new(),
                vec![Event::PointerMoved(at(last)), button(last, false)],
                vec![Event::PointerGone],
            ] {
                texts(app, &ctx, size, events);
            }
            (library_width(&ctx), app.cfg.window.library_w)
        };
        let drag = |app: &mut App, from: f32, to: f32| drag_to(app, from, to, to);
        // Outwards from the limit: nothing changes, and the wider choice stays.
        assert_eq!(drag(&mut app, 561.0, 300.0), (420.0, Some(700.0)));
        assert_eq!(drag(&mut app, 561.0, 680.0), (300.0, Some(300.0)));
        assert_eq!(drag(&mut app, 681.0, 300.0), (420.0, Some(420.0)));
        // The last movement comes with the release: shown and saved alike.
        assert_eq!(drag_to(&mut app, 561.0, 600.0, 680.0), (300.0, Some(300.0)));
    }

    #[test]
    fn a_saved_library_width_under_the_minimum_is_shown_at_the_minimum() {
        let (mut app, _ports, ctx) = with_library(Some(100.0), 980.0, "library-small");
        for width in [980.0, 1100.0, 1000.0] {
            // The first frame at a new width is the pinned one.
            for _ in 0..3 {
                texts(&mut app, &ctx, vec2(width, 606.0), Vec::new());
                assert_eq!(library_width(&ctx), 260.0, "window {width}");
            }
        }
    }

    /// One frame of the whole window, `size` points large, after `events`: every painted text
    /// that shows inside its clip rect, with the rect of its glyphs.
    fn texts(
        app: &mut App,
        ctx: &egui::Context,
        size: Vec2,
        events: Vec<Event>,
    ) -> Vec<(String, Rect)> {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            events,
            ..Default::default()
        };
        let out = ctx.run_ui(input, |ui| show(app, ui));
        let found = painted_texts(&out);
        out.drop_without_applying_deltas();
        found
    }

    fn themed(app: &mut App, size: Vec2, zoom: f32) -> egui::Context {
        let ctx = egui::Context::default();
        app.theme.apply(&ctx);
        ctx.set_zoom_factor(zoom);
        texts(app, &ctx, size, Vec::new());
        assert_eq!(ctx.pixels_per_point(), zoom);
        ctx
    }

    /// The texts after `frames` frames, `events` arriving in the first one.
    fn settle(
        app: &mut App,
        ctx: &egui::Context,
        size: Vec2,
        events: Vec<Event>,
        frames: usize,
    ) -> Vec<(String, Rect)> {
        let mut found = texts(app, ctx, size, events);
        for _ in 1..frames {
            found = texts(app, ctx, size, Vec::new());
        }
        found
    }

    fn click(app: &mut App, ctx: &egui::Context, size: Vec2, pos: Pos2) -> Vec<(String, Rect)> {
        let button = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        texts(app, ctx, size, vec![Event::PointerMoved(pos)]);
        texts(app, ctx, size, vec![button(true)]);
        texts(app, ctx, size, vec![button(false)]);
        settle(app, ctx, size, vec![Event::PointerGone], 5)
    }

    /// Puts the pointer on the centre of each text of `rest` in turn: all of them stay put.
    fn sweep(app: &mut App, ctx: &egui::Context, size: Vec2, rest: &[(String, Rect)], state: &str) {
        for (target, at) in rest {
            let events = vec![Event::PointerMoved(at.center())];
            let now = settle(app, ctx, size, events, 3);
            for (t, r) in rest {
                assert!(
                    now.iter().any(|(t2, r2)| t2 == t
                        && (r2.min - r.min).length() <= 0.01
                        && (r2.max - r.max).length() <= 0.01),
                    "{state}: pointer on {target:?} moved {t:?} from {r:?} to {:?}",
                    now.iter()
                        .filter(|(t2, _)| t2 == t)
                        .map(|(_, r2)| *r2)
                        .collect::<Vec<_>>()
                );
            }
        }
    }

    fn has(found: &[(String, Rect)], text: &str) -> bool {
        found.iter().any(|(t, _)| t == text)
    }

    /// The fill of the light of the PL switch in a window `width` points wide.
    fn pl_light(width: f32, show_playlist: bool, show_library: bool) -> egui::Color32 {
        let (mut app, _ports) = strip_app(show_library, false, "ui-pl-light");
        app.update_cfg(|c| c.show_playlist = show_playlist);
        let size = vec2(width, in_place_h(&app.cfg));
        let ctx = themed(&mut app, size, 1.0);
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            ..Default::default()
        };
        let out = ctx.run_ui(input, |ui| show(&mut app, ui));
        let label = painted_texts(&out)
            .into_iter()
            .find(|(t, _)| t == "PL")
            .expect("PL")
            .1;
        let light = out
            .shapes
            .iter()
            .find_map(|c| match &c.shape {
                egui::Shape::Rect(r)
                    if r.rect.size() == vec2(5.0, 5.0)
                        && (0.0..12.0).contains(&(label.left() - r.rect.right()))
                        && (r.rect.center().y - label.center().y).abs() < 4.0 =>
                {
                    Some(r.fill)
                }
                _ => None,
            })
            .expect("the light of PL");
        out.drop_without_applying_deltas();
        light
    }

    #[test]
    fn pl_light_is_off_while_the_library_stands_in_its_place() {
        let off = pl_light(400.0, false, false);
        let on = pl_light(400.0, true, false);
        assert_ne!(on, off);
        assert_eq!(pl_light(400.0, true, true), off, "in place");
        assert_eq!(pl_light(1000.0, true, true), on, "beside");
    }

    /// The fill of the light of the EQ switch in a window `width` × `height` points large.
    fn eq_light(width: f32, height: f32, show_eq: bool, show_library: bool) -> egui::Color32 {
        let (mut app, _ports) = strip_app(show_library, false, "ui-eq-light");
        app.update_cfg(|c| {
            c.show_eq = show_eq;
            c.library_roots = Vec::new();
        });
        let size = vec2(width, height);
        let ctx = themed(&mut app, size, 1.0);
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            ..Default::default()
        };
        let out = ctx.run_ui(input, |ui| show(&mut app, ui));
        let label = painted_texts(&out)
            .into_iter()
            .find(|(t, _)| t == "EQ")
            .expect("EQ")
            .1;
        let light = out
            .shapes
            .iter()
            .find_map(|c| match &c.shape {
                egui::Shape::Rect(r)
                    if r.rect.size() == vec2(5.0, 5.0)
                        && (0.0..12.0).contains(&(label.left() - r.rect.right()))
                        && (r.rect.center().y - label.center().y).abs() < 4.0 =>
                {
                    Some(r.fill)
                }
                _ => None,
            })
            .expect("the light of EQ");
        out.drop_without_applying_deltas();
        light
    }

    /// The painted shapes of the time readout, its texts (the state glyph) aside.
    fn lcd(app: &mut App, ctx: &egui::Context, size: Vec2) -> Vec<String> {
        let digits = Rect::from_min_size(egui::pos2(8.0, 26.0), vec2(180.0, 60.0));
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            ..Default::default()
        };
        let out = ctx.run_ui(input, |ui| show(app, ui));
        let found = out
            .shapes
            .iter()
            .filter(|c| !matches!(c.shape, egui::Shape::Text(_)))
            .filter(|c| digits.contains_rect(c.shape.visual_bounding_rect()))
            .map(|c| format!("{:?}", c.shape))
            .collect();
        out.drop_without_applying_deltas();
        found
    }

    #[test]
    fn an_opening_file_shows_no_old_numbers() {
        let size = vec2(560.0, 600.0);
        let mut cfg = Config::default();
        cfg.video.enabled = false;
        cfg.time_remaining = true;
        let (mut app, ports) = App::for_test(cfg, None);
        let old = Track {
            path: "/nonexistent/khz/old.flac".into(),
            duration_ms: Some(100_000),
            ..Default::default()
        };
        let new = Track::from_path("/nonexistent/khz/new.flac".into());
        app.playlists = vec![Playlist::new("A")];
        app.playlists[0].add([old.clone(), new]);
        app.active = 0;
        app.playing_list = 0;
        app.now = Some(crate::audio::TrackInfo {
            path: old.path.clone(),
            sample_rate: Some(44_000),
            channels: Some(2),
            duration: old.duration(),
            kbps: Some(320),
            codec: String::new(),
        });
        app.now_track = Some(old);
        app.state = crate::audio::PlayerState::Playing;
        let ctx = themed(&mut app, size, 1.0);
        // The middle of the seek bar.
        let seek = egui::pos2(280.0, 152.0);
        let seeks = || {
            ports
                .commands
                .try_iter()
                .filter(|c| matches!(c, crate::audio::Command::Seek(_)))
                .count()
        };
        let painted = |found: &[(String, Rect)]| {
            ["(1:40)", "320 kbps", "44 kHz"].map(|n| found.iter().any(|(t, _)| t.contains(n)))
        };

        let found = click(&mut app, &ctx, size, seek);
        assert_eq!(painted(&found), [true; 3], "{found:?}");
        assert_eq!(seeks(), 1, "the bar seeks before the opening");
        let running = lcd(&mut app, &ctx, size);
        let now = app.now.take();
        let blank = lcd(&mut app, &ctx, size);
        app.now = now;

        app.play_index(0, 1);
        app.tick_opening(std::time::Instant::now() + std::time::Duration::from_secs(1));
        app.ui.seek_drag = Some(0.5);
        let found = click(&mut app, &ctx, size, seek);
        assert!(has(&found, "Opening: 2. new"), "{found:?}");
        assert_eq!(painted(&found), [false; 3], "{found:?}");
        assert_eq!(seeks(), 0);
        assert_eq!(app.ui.seek_drag, None);
        assert_eq!(lcd(&mut app, &ctx, size), blank);
        assert_ne!(running, blank);
    }

    /// A window of `MAIN_W` x `MAIN_H` that plays a track of 200 s.
    fn playing_200s() -> (App, crate::app::TestPorts, egui::Context, Vec2) {
        let size = vec2(MAIN_W, MAIN_H);
        let mut cfg = Config::default();
        cfg.video.enabled = false;
        let (mut app, ports) = App::for_test(cfg, None);
        app.now = Some(crate::audio::TrackInfo {
            path: "/nonexistent/khz/a.flac".into(),
            sample_rate: Some(48_000),
            channels: Some(2),
            duration: Some(std::time::Duration::from_secs(200)),
            kbps: None,
            codec: String::new(),
        });
        app.state = crate::audio::PlayerState::Playing;
        let ctx = themed(&mut app, size, 1.0);
        (app, ports, ctx, size)
    }

    /// The popups among `found`: the only texts with a total after a slash.
    fn popups(found: &[(String, Rect)]) -> Vec<(String, Rect)> {
        let ours = |t: &str| t.ends_with(" / 3:20");
        found.iter().filter(|(t, _)| ours(t)).cloned().collect()
    }

    fn popup_texts(found: &[(String, Rect)]) -> Vec<String> {
        popups(found).into_iter().map(|(t, _)| t).collect()
    }

    #[test]
    fn drag_shows_the_target_over_the_bar() {
        let (mut app, ports, ctx, size) = playing_200s();
        let found = texts(&mut app, &ctx, size, Vec::new());
        let vol = found.iter().find(|(t, _)| t == "VOL").expect("VOL").1;
        let y = vol.center().y + 30.0;
        let at = |x: f32| Pos2::new(x, y);
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        // One frame at `time` seconds of input time.
        let mut time = 10.0;
        let mut frame = |app: &mut App, step: f64, events: Vec<Event>| {
            time += step;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                time: Some(time),
                events,
                ..Default::default()
            };
            let out = ctx.run_ui(input, |ui| show(app, ui));
            let found = painted_texts(&out);
            out.drop_without_applying_deltas();
            found
        };
        let seeks = || {
            ports
                .commands
                .try_iter()
                .filter(|c| matches!(c, crate::audio::Command::Seek(_)))
                .count()
        };

        let start = at(100.0);
        frame(&mut app, 0.1, vec![Event::PointerMoved(start)]);
        frame(&mut app, 0.1, vec![button(start, true)]);
        let middle = at(size.x / 2.0);
        frame(&mut app, 0.1, vec![Event::PointerMoved(middle)]);
        for _ in 0..10 {
            frame(&mut app, 0.1, Vec::new());
        }
        let held = frame(&mut app, 0.1, Vec::new());
        assert_eq!(popup_texts(&held), ["1:40 / 3:20"], "{held:?}");
        let r = popups(&held)[0].1;
        assert!(r.bottom() <= y - 7.0, "not above the bar: {r:?}");
        assert!((r.center().x - size.x / 2.0).abs() <= 1.0, "{r:?}");
        assert!(!has(&held, "1:40"), "{held:?}");
        assert_eq!(seeks(), 0);

        // A key's second still runs: the release ends it, and so does a click below.
        app.ui.seek_key_at = Some(std::time::Instant::now());
        let released = frame(&mut app, 0.1, vec![button(middle, false)]);
        assert_eq!(popup_texts(&released), [""; 0], "{released:?}");
        assert_eq!(seeks(), 1);

        frame(&mut app, 0.1, vec![Event::PointerGone]);
        frame(&mut app, 0.1, vec![Event::PointerMoved(start)]);
        app.ui.seek_key_at = Some(std::time::Instant::now());
        frame(&mut app, 0.1, vec![button(start, true)]);
        let clicked = frame(&mut app, 0.1, vec![button(start, false)]);
        assert_eq!(popup_texts(&clicked), [""; 0], "{clicked:?}");
        let after = frame(&mut app, 0.1, Vec::new());
        assert_eq!(popup_texts(&after), [""; 0], "{after:?}");
        assert_eq!(seeks(), 1);

        // The popup over the VOL bar takes no click from it.
        ports
            .shared
            .consumed
            .store(60 * 48_000, std::sync::atomic::Ordering::Release);
        app.dispatch(&ctx, Action::SeekRel(5000));
        frame(&mut app, 0.1, vec![Event::PointerGone]);
        let shown = frame(&mut app, 0.1, Vec::new());
        let r = popups(&shown)[0].1;
        // Inside both: the popup's text and the VOL bar, 16 points high around its label.
        let pos = Pos2::new(r.center().x, r.top());
        assert!(
            pos.y < vol.center().y + 8.0 && pos.x < 36.0 + 170.0,
            "{r:?}"
        );
        let before = app.cfg.volume;
        frame(&mut app, 0.1, vec![Event::PointerMoved(pos)]);
        frame(&mut app, 0.1, vec![button(pos, true)]);
        frame(&mut app, 0.1, vec![button(pos, false)]);
        assert_ne!(app.cfg.volume, before);
    }

    /// The main window with a pointer on the seek bar, one frame per call.
    struct SeekBar {
        app: App,
        ports: crate::app::TestPorts,
        ctx: egui::Context,
        size: Vec2,
        time: f64,
        y: f32,
        /// The token of the last `Load` and of the last track announced as the next.
        load: Option<crate::audio::LoadToken>,
        next: Option<crate::audio::LoadToken>,
    }

    impl SeekBar {
        fn new() -> Self {
            let (mut app, ports, ctx, size) = playing_200s();
            let found = texts(&mut app, &ctx, size, Vec::new());
            let vol = found.iter().find(|(t, _)| t == "VOL").expect("VOL").1;
            let y = vol.center().y + 30.0;
            Self {
                app,
                ports,
                ctx,
                size,
                time: 10.0,
                y,
                load: None,
                next: None,
            }
        }

        fn frame(&mut self, events: Vec<Event>) {
            self.time += 0.1;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let app = &mut self.app;
            self.ctx
                .run_ui(input, |ui| show(app, ui))
                .drop_without_applying_deltas();
        }

        fn button(&self, x: f32, pressed: bool) -> Event {
            Event::PointerButton {
                pos: Pos2::new(x, self.y),
                button: PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }
        }

        fn point(&mut self, x: f32) {
            self.frame(vec![Event::PointerMoved(Pos2::new(x, self.y))]);
        }

        fn press(&mut self, x: f32) {
            self.point(x);
            let down = self.button(x, true);
            self.frame(vec![down]);
        }

        fn release(&mut self, x: f32) {
            let up = self.button(x, false);
            self.frame(vec![up]);
        }

        /// The seeks among the commands sent since the last call; keeps the tokens.
        fn seeks(&mut self) -> usize {
            use crate::audio::Command;
            let mut seeks = 0;
            for c in self.ports.commands.try_iter() {
                match c {
                    Command::Seek(_) => seeks += 1,
                    Command::Load { token, .. } => self.load = Some(token),
                    Command::PrefetchNext(Some((_, _, token))) => self.next = Some(token),
                    _ => {}
                }
            }
            seeks
        }

        /// Where the seeks sent since the last call go.
        fn targets(&mut self) -> Vec<std::time::Duration> {
            let commands = self.ports.commands.try_iter();
            commands
                .filter_map(|c| match c {
                    crate::audio::Command::Seek(to) => Some(to),
                    _ => None,
                })
                .collect()
        }

        /// The seeks sent and the "no length" messages standing since the last call.
        fn seen(&mut self) -> (usize, usize) {
            let seeks = self.seeks();
            let toasts = self.app.ui.toasts.iter();
            let said = toasts.filter(|t| t.0 == crate::app::NO_BAR_SEEK).count();
            (seeks, said)
        }

        /// A drag over ten held frames, a click and a click within one frame: `at_end` at each
        /// release, nothing before it.
        fn three_presses(&mut self, at_end: (usize, usize), what: &str) {
            self.app.ui.toasts.clear();
            self.press(100.0);
            assert_eq!(self.seen(), (0, 0), "{what}: press");
            for i in 0..10 {
                self.point(150.0 + 10.0 * i as f32);
                assert_eq!(self.seen(), (0, 0), "{what}: held frame {i}");
            }
            self.release(250.0);
            assert_eq!(self.seen(), at_end, "{what}: end of the drag");
            self.app.ui.toasts.clear();
            self.frame(vec![Event::PointerGone]);
            assert_eq!(self.seen(), (0, 0), "{what}: after the drag");

            self.press(120.0);
            assert_eq!(self.seen(), (0, 0), "{what}: press of a click");
            self.release(120.0);
            assert_eq!(self.seen(), at_end, "{what}: click");
            self.app.ui.toasts.clear();

            self.frame(vec![Event::PointerGone]);
            self.point(130.0);
            let both = vec![self.button(130.0, true), self.button(130.0, false)];
            self.frame(both);
            assert_eq!(self.seen(), at_end, "{what}: click within one frame");
            self.app.ui.toasts.clear();
            self.frame(vec![Event::PointerGone]);
            assert_eq!(self.seen(), (0, 0), "{what}: at rest");
        }
    }

    #[test]
    fn seek_bar_without_a_length_says_so_once_per_press() {
        let mut bar = SeekBar::new();
        bar.three_presses((1, 0), "a length");

        let length = |bar: &mut SeekBar, d| bar.app.now.as_mut().unwrap().duration = d;
        let long = Some(std::time::Duration::from_secs(200));
        length(&mut bar, None);
        bar.three_presses((0, 1), "no length");

        bar.app.state = crate::audio::PlayerState::Stopped;
        bar.three_presses((0, 0), "stopped");
        bar.app.state = crate::audio::PlayerState::Playing;
        let now = bar.app.now.take();
        bar.three_presses((0, 0), "nothing loaded");
        bar.app.now = now;

        // The length arrives during the press.
        bar.press(100.0);
        bar.point(200.0);
        length(&mut bar, long);
        bar.point(210.0);
        bar.release(210.0);
        assert_eq!(bar.seen(), (1, 0), "a length that arrives");

        // It arrives between the last held frame and the release.
        length(&mut bar, None);
        bar.press(100.0);
        bar.point(200.0);
        length(&mut bar, long);
        bar.app.ui.toasts.clear();
        bar.release(200.0);
        let late = bar.targets();
        assert_eq!(late.len(), 1, "a length that arrives with the release");
        assert_eq!(bar.seen(), (0, 0), "and no message");
        bar.frame(vec![Event::PointerGone]);
        bar.press(100.0);
        bar.point(200.0);
        bar.release(200.0);
        assert_eq!(bar.targets(), late, "the place of an ordinary drag");
        bar.frame(vec![Event::PointerGone]);

        bar.app.playlists = vec![Playlist::new("A")];
        bar.app.playlists[0].add([Track::from_path("/nonexistent/khz/b.flac".into())]);
        bar.app.playing_list = 0;
        bar.app.play_index(0, 0);
        bar.app
            .tick_opening(std::time::Instant::now() + std::time::Duration::from_secs(1));
        assert!(bar.app.opening_track().is_some());
        length(&mut bar, None);
        bar.three_presses((0, 0), "shown as opening");
    }

    /// The track `name` of the held-press test, `secs` long.
    fn info(name: &str, secs: Option<u64>) -> crate::audio::TrackInfo {
        crate::audio::TrackInfo {
            path: format!("/nonexistent/khz/{name}.flac").into(),
            sample_rate: Some(48_000),
            channels: Some(2),
            duration: secs.map(std::time::Duration::from_secs),
            kbps: None,
            codec: String::new(),
        }
    }

    /// What ends the track a press began on.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Change {
        /// The next track starts without a gap.
        Gapless,
        /// The track ends, then the next one is loaded.
        TrackEnd,
        /// `Next`, as a key or MPRIS sends it; released before the file starts.
        Pick,
        /// The same, released after the file failed to load.
        FailedPick,
    }

    /// `a` of `first` seconds plays, with `b` of `then` seconds behind it.
    fn playing_a(repeat: Repeat, first: Option<u64>) -> SeekBar {
        use crate::audio::{Event as Engine, PlayerState};
        let mut bar = SeekBar::new();
        bar.app.set_repeat(repeat);
        bar.app.playlists = vec![Playlist::new("A")];
        let tracks = ["a", "b"].map(|n| Track::from_path(info(n, None).path));
        bar.app.playlists[0].add(tracks);
        bar.app.playing_list = 0;
        bar.app.play_index(0, 0);
        bar.seeks();
        let token = bar.load.unwrap();
        bar.app.feed_engine([
            Engine::Loaded {
                info: info("a", first),
                token,
            },
            Engine::StateChanged(PlayerState::Playing),
        ]);
        bar.seeks();
        bar
    }

    #[test]
    fn a_held_seek_press_never_seeks_the_next_track() {
        use crate::audio::{Event as Engine, PlayerState};
        use Change::*;
        let long = Some(200);
        let cases = [
            (Gapless, Repeat::Off, long, long),
            (TrackEnd, Repeat::Off, long, long),
            (Gapless, Repeat::One, long, long),
            (TrackEnd, Repeat::One, long, long),
            (Pick, Repeat::Off, long, long),
            (FailedPick, Repeat::Off, long, long),
            (Gapless, Repeat::Off, long, None),
            (Gapless, Repeat::Off, None, long),
            (Pick, Repeat::Off, long, None),
            (TrackEnd, Repeat::Off, None, long),
        ];
        for case @ (change, repeat, first, then) in cases {
            let what = format!("{case:?}");
            let mut bar = playing_a(repeat, first);
            let (name, then) = match repeat {
                Repeat::One => ("a", first),
                _ => ("b", then),
            };
            let started = |bar: &mut SeekBar| {
                let token = bar.load.unwrap();
                let info = info(name, then);
                bar.app.feed_engine([Engine::Loaded { info, token }]);
            };

            bar.press(100.0);
            bar.point(200.0);
            match change {
                Gapless => {
                    let token = bar.next.expect("a prefetch");
                    let info = info(name, then);
                    bar.app.feed_engine([Engine::Advanced { info, token }]);
                }
                TrackEnd => {
                    let token = bar.load.unwrap();
                    bar.app.feed_engine([Engine::TrackEnded { token }]);
                    bar.seeks();
                    started(&mut bar);
                }
                Pick | FailedPick => {
                    bar.app.dispatch(&bar.ctx, Action::Next);
                    bar.seeks();
                    if change == FailedPick {
                        let token = bar.load.unwrap();
                        bar.app.feed_engine([
                            Engine::LoadFailed {
                                path: info(name, None).path,
                                msg: "bad".into(),
                                play: true,
                                token,
                            },
                            Engine::StateChanged(PlayerState::Stopped),
                        ]);
                    }
                }
            }
            bar.app.ui.toasts.clear();
            bar.point(210.0);
            assert_eq!(bar.seen(), (0, 0), "{what}: held after the change");
            let drag = bar.app.ui.seek_drag;
            bar.release(210.0);
            assert_eq!(bar.seen(), (0, 0), "{what}: release");
            assert_eq!(drag, None, "{what}: shown after the change");
            bar.frame(vec![Event::PointerGone]);
            if change == FailedPick {
                bar.app.play_index(0, 0);
                bar.seeks();
                let token = bar.load.unwrap();
                bar.app.feed_engine([
                    Engine::Loaded {
                        info: info("a", first),
                        token,
                    },
                    Engine::StateChanged(PlayerState::Playing),
                ]);
            }
            if change == Pick {
                started(&mut bar);
            }
            bar.app.ui.toasts.clear();
            bar.press(120.0);
            bar.release(120.0);
            let next = if then.is_some() { (1, 0) } else { (0, 1) };
            assert_eq!(bar.seen(), next, "{what}: the next click");
        }

        // Play reopens the same file: the press stays with it.
        let mut bar = playing_a(Repeat::Off, long);
        bar.app
            .feed_engine([Engine::StateChanged(PlayerState::Stopped)]);
        bar.press(100.0);
        bar.app.t_play();
        // The engine's stop closed the file, so its Play loads it anew.
        let token = bar.load.unwrap();
        bar.app.feed_engine([
            Engine::Loaded {
                info: info("a", long),
                token,
            },
            Engine::StateChanged(PlayerState::Playing),
        ]);
        bar.point(200.0);
        bar.release(200.0);
        assert_eq!(bar.seen(), (1, 0), "a reopened file");
    }

    /// One frame of a main panel `width` points wide: the rectangle of every control below the
    /// title strip and of each info label, named by the text it shows.
    fn main_controls(app: &mut App, ctx: &egui::Context, width: f32) -> Vec<(String, Rect)> {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, MAIN_H))),
            ..Default::default()
        };
        let mut widgets = Vec::new();
        let out = ctx.run_ui(input, |ui| {
            main_panel::show(app, ui);
            ui.ctx().viewport(|v| {
                for layer in v.this_pass.widgets.layer_ids() {
                    for w in v.this_pass.widgets.get_layer(layer) {
                        if (w.sense.senses_click() || w.sense.senses_drag())
                            && w.rect.center().y > main_panel::TITLE_H
                        {
                            widgets.push(w.rect);
                        }
                    }
                }
            });
        });
        let texts = painted_texts(&out);
        out.drop_without_applying_deltas();
        let mut found: Vec<(String, Rect)> = widgets
            .into_iter()
            .map(|w| {
                // The LCD also shows the glyph of the state: its own box is wider than a button.
                let off = |r: &Rect| (r.center() - w.center()).length();
                let name = texts
                    .iter()
                    .filter(|(_, r)| w.width() <= 120.0 && w.contains(r.center()))
                    .min_by(|(_, a), (_, b)| off(a).total_cmp(&off(b)));
                (name.map_or(String::new(), |(t, _)| t.clone()), w)
            })
            .collect();
        for (t, r) in &texts {
            let info = t.ends_with(" kbps") || t.ends_with(" kHz") || t == "stereo" || t == "mono";
            if info && r.center().y > main_panel::TITLE_H {
                found.push((t.clone(), *r));
            }
        }
        found
    }

    #[test]
    fn no_control_covers_another() {
        use crate::config::Visualization;
        use crate::playlist::Repeat;

        let mut widths: Vec<f32> = (280..=560).step_by(5).map(|w| w as f32).collect();
        widths.push(386.0);
        for nerd in [false, true] {
            let mut cfg = Config::default();
            cfg.video.enabled = false;
            let (mut app, _ports) = App::for_test(cfg, None);
            app.nerd_font = nerd;
            let i = icons(nerd);
            let one = format!("{} 1", i.repeat);
            let shuffles = [format!("{} SHUF", i.shuffle), i.shuffle.to_owned()];
            let repeats = [
                format!("{} REP", i.repeat),
                format!("{} REP ALL", i.repeat),
                format!("{} REP 1", i.repeat),
                i.repeat.to_owned(),
                one,
            ];
            for zoom in [0.75, 1.0, 2.0] {
                let ctx = themed(&mut app, vec2(MAIN_W, MAIN_H), zoom);
                for &width in &widths {
                    let panel = Rect::from_min_size(Pos2::ZERO, vec2(width, MAIN_H));
                    let mut anchors = None;
                    // The visualization changes what is above the strip, so one width has all.
                    let visuals: &[Visualization] = if width == 280.0 {
                        &[
                            Visualization::Bars,
                            Visualization::Scope,
                            Visualization::Off,
                        ]
                    } else {
                        &[Visualization::Bars]
                    };
                    for (&visual, repeat) in visuals
                        .iter()
                        .flat_map(|v| [Repeat::Off, Repeat::All, Repeat::One].map(|r| (v, r)))
                    {
                        for shuffle in [false, true] {
                            app.update_cfg(|c| c.visualization = visual);
                            app.update_cfg(|c| c.repeat = repeat);
                            app.update_cfg(|c| c.shuffle = shuffle);
                            let found = main_controls(&mut app, &ctx, width);
                            let state = format!(
                                "width {width}, zoom {zoom}, nerd {nerd}, {repeat:?}, \
                                 shuffle {shuffle}, {visual:?}"
                            );
                            for (n, (a_name, a)) in found.iter().enumerate() {
                                assert!(
                                    panel.contains_rect(*a),
                                    "{a_name:?} at {a:?} leaves the panel, {state}"
                                );
                                for (b_name, b) in &found[n + 1..] {
                                    assert!(
                                        !a.shrink(0.5).intersects(b.shrink(0.5)),
                                        "{a_name:?} at {a:?} and {b_name:?} at {b:?} meet, {state}"
                                    );
                                }
                            }
                            let one_of = |names: &[String]| -> Rect {
                                let hits: Vec<_> =
                                    found.iter().filter(|(t, _)| names.contains(t)).collect();
                                assert_eq!(hits.len(), 1, "{names:?} at {state}: {found:?}");
                                hits[0].1
                            };
                            let glyphs = [i.prev, i.play, i.pause, i.stop, i.next, i.eject];
                            for glyph in glyphs {
                                one_of(&[glyph.to_owned()]);
                            }
                            one_of(&repeats);
                            for suffix in [" kbps", " kHz"] {
                                let n = found.iter().filter(|(t, _)| t.ends_with(suffix)).count();
                                assert_eq!(n, 1, "{suffix} at {state}: {found:?}");
                            }
                            one_of(&["stereo".to_owned(), "mono".to_owned()]);
                            let next = one_of(&[i.next.to_owned()]).left();
                            let shuf = one_of(&shuffles);
                            // With words SHUF stays beside REP; symbols keep their place.
                            let spelled = found.iter().any(|(t, _)| *t == shuffles[0]);
                            if spelled {
                                let gap = one_of(&repeats).left() - shuf.right();
                                assert!((gap - 3.0).abs() < 0.5, "gap {gap}, {state}");
                            }
                            let place = (next, spelled, (!spelled).then(|| shuf.left()));
                            let first = *anchors.get_or_insert(place);
                            assert_eq!(place, first, "moved, {state}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn next_and_eject_take_their_clicks_in_a_narrow_panel() {
        let size = vec2(280.0, MAIN_H);
        let mut cfg = Config::default();
        cfg.video.enabled = false;
        let (mut app, _ports) = App::for_test(cfg, None);
        app.playlists[0].add(
            ["/nonexistent/khz/a.flac", "/nonexistent/khz/b.flac"]
                .map(|p| Track::from_path(p.into())),
        );
        app.playlists[0].current = Some(0);
        let ctx = themed(&mut app, size, 1.0);
        let i = icons(app.nerd_font);
        let panel = |app: &mut App, events: Vec<Event>| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                events,
                ..Default::default()
            };
            let out = ctx.run_ui(input, |ui| main_panel::show(app, ui));
            let found = painted_texts(&out);
            out.drop_without_applying_deltas();
            found
        };
        let found = panel(&mut app, Vec::new());
        let at = |glyph| rect_of(&found, glyph).center();
        let (next, eject) = (at(i.next), at(i.eject));
        let click = |app: &mut App, pos: Pos2| {
            let button = |pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            panel(app, vec![Event::PointerMoved(pos)]);
            panel(app, vec![button(true)]);
            panel(app, vec![button(false)]);
        };

        click(&mut app, next);
        assert_eq!(app.playlists[0].current, Some(1));
        assert!(!app.dialog_open());
        click(&mut app, eject);
        assert!(app.dialog_open());
    }

    #[test]
    fn panel_tooltips_name_their_keys() {
        use crate::audio::PlayerState;

        let size = vec2(MAIN_W, 600.0);
        let mut cfg = Config::default();
        cfg.video.enabled = false;
        cfg.speed = 1.5;
        let (mut app, ports) = App::for_test(cfg, None);
        ports.shared.speed.store(1.5);
        assert_eq!(
            main_panel::marquee_text(&app),
            "khz-player — drop files here or press L to open"
        );
        let ctx = themed(&mut app, size, 1.0);
        let i = icons(app.nerd_font);
        let shuffle = format!("{} SHUF", i.shuffle);
        let repeat = format!("{} REP", i.repeat);
        let controls = [
            (main_panel::VERSION, "About (F1)"),
            (i.settings, "Settings (Ctrl+P)"),
            (
                "1.50x",
                "Playback speed: click or Backspace resets to 1.00x",
            ),
            ("LIB", "Library (Alt+L)"),
            ("PL", "Playlist (Alt+E)"),
            ("EQ", "Equalizer (Alt+G)"),
            (i.prev, "Previous (Z)"),
            (i.play, "Play (X)"),
            (i.pause, "Pause (C)"),
            (i.stop, "Stop (V). Right-click: stop after current (Ctrl+V)"),
            (i.next, "Next (B)"),
            (i.eject, "Add files… (L)"),
            (&repeat, "Repeat: off / all / one (R)"),
            (&shuffle, "Shuffle (S)"),
        ];
        // Past the tooltip delay, at rest.
        let mut time = 10.0;
        let mut frame = |app: &mut App, step: f64, events: Vec<Event>| {
            time += step;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                time: Some(time),
                events,
                ..Default::default()
            };
            let out = ctx.run_ui(input, |ui| show(app, ui));
            let found = painted_texts(&out);
            out.drop_without_applying_deltas();
            found
        };
        for state in [
            PlayerState::Stopped,
            PlayerState::Playing,
            PlayerState::Paused,
        ] {
            app.state = state;
            for (label, tip) in controls {
                let found = frame(&mut app, 0.1, vec![Event::PointerGone]);
                // The LCD repeats the glyph of the state: the button is the lower one.
                let at = found
                    .iter()
                    .filter(|(t, _)| t == label)
                    .map(|(_, r)| r.center())
                    .max_by(|a, b| a.y.total_cmp(&b.y))
                    .unwrap_or_else(|| panic!("{label:?} is not painted: {found:?}"));
                frame(&mut app, 0.1, vec![Event::PointerMoved(at)]);
                frame(&mut app, 1.0, Vec::new());
                let found = frame(&mut app, 1.0, Vec::new());
                assert!(has(&found, tip), "{state:?}, {label:?}: {found:?}");
            }
        }
    }

    #[test]
    fn keyboard_seek_shows_the_popup_for_a_second() {
        use crate::audio::PlayerState;
        use std::sync::atomic::Ordering;
        use std::time::{Duration, Instant};

        let (mut app, ports, ctx, size) = playing_200s();
        let at = |secs: u64| {
            ports
                .shared
                .consumed
                .store(secs * 48_000, Ordering::Release);
        };
        let shown = |app: &mut App| popup_texts(&settle(app, &ctx, size, Vec::new(), 3));
        let press = |app: &mut App| app.dispatch(&ctx, Action::SeekRel(5000));
        let delay = |app: &mut App| {
            let out = output(app, &ctx, size);
            let d = out.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
            out.drop_without_applying_deltas();
            d
        };

        at(60);
        press(&mut app);
        assert_eq!(shown(&mut app), ["1:00 / 3:20"]);
        press(&mut app);
        at(65);
        assert_eq!(shown(&mut app), ["1:05 / 3:20"]);

        // A held key: each press starts the second again.
        let ago = |ms| Instant::now().checked_sub(Duration::from_millis(ms));
        app.ui.seek_key_at = ago(900);
        press(&mut app);
        let age = app.ui.seek_key_at.expect("pressed").elapsed();
        assert!(age < Duration::from_millis(100), "{age:?}");

        app.ui.seek_key_at = ago(1000);
        assert_eq!(shown(&mut app), [""; 0]);
        assert_eq!(app.ui.seek_key_at, None);

        app.state = PlayerState::Paused;
        press(&mut app);
        settle(&mut app, &ctx, size, Vec::new(), 5);
        let d = delay(&mut app);
        assert!(d <= Duration::from_millis(100), "{d:?}");
        app.ui.seek_key_at = None;
        settle(&mut app, &ctx, size, Vec::new(), 5);
        let d = delay(&mut app);
        assert!(d > Duration::from_millis(100), "{d:?}");

        app.state = PlayerState::Stopped;
        press(&mut app);
        assert_eq!(shown(&mut app), [""; 0]);
        assert_eq!(app.ui.seek_key_at, None);
        app.state = PlayerState::Playing;

        let duration = app.now.as_mut().and_then(|n| n.duration.take());
        press(&mut app);
        assert_eq!(shown(&mut app), [""; 0]);
        assert_eq!(app.ui.seek_key_at, None);
        app.now.as_mut().expect("loaded").duration = duration;

        app.dispatch(&ctx, Action::SeekOrNext(1_000_000));
        app.dispatch(&ctx, Action::SeekTo(Duration::from_secs(10)));
        assert_eq!(app.ui.seek_key_at, None);

        app.playlists = vec![Playlist::new("A")];
        app.playlists[0].add([Track::from_path("/nonexistent/khz/new.flac".into())]);
        app.active = 0;
        app.play_index(0, 0);
        app.tick_opening(Instant::now() + Duration::from_secs(1));
        press(&mut app);
        let found = settle(&mut app, &ctx, size, Vec::new(), 3);
        assert!(has(&found, "Opening: 1. new"), "{found:?}");
        assert_eq!(popup_texts(&found), [""; 0]);
        assert_eq!(app.ui.seek_key_at, None);
    }

    /// The volume texts among `found`: the popup and the hover tooltip of the bar.
    fn volume_texts(found: &[(String, Rect)]) -> Vec<String> {
        let ours = |t: &str| t.starts_with("Volume ") && t.ends_with('%');
        found
            .iter()
            .filter(|(t, _)| ours(t))
            .map(|(t, _)| t.clone())
            .collect()
    }

    fn millis_ago(ms: u64) -> Option<std::time::Instant> {
        std::time::Instant::now().checked_sub(std::time::Duration::from_millis(ms))
    }

    #[test]
    fn keyboard_volume_shows_the_popup_for_a_second() {
        use std::time::Duration;

        let (mut app, _ports, ctx, size) = playing_200s();
        let shown = |app: &mut App| volume_texts(&settle(app, &ctx, size, Vec::new(), 3));
        app.update_cfg(|c| c.volume = 0.6);
        assert_eq!(shown(&mut app), [""; 0]);
        for (start, step, text) in [(0.6, 0.02, "Volume 62%"), (1.0, 0.02, "Volume 100%")]
            .into_iter()
            .chain([(0.0, -0.02, "Volume 0%")])
        {
            app.update_cfg(|c| c.volume = start);
            app.dispatch(&ctx, Action::VolumeDelta(step));
            assert_eq!(shown(&mut app), [text]);

            app.ui.volume_key_at = millis_ago(1000);
            assert_eq!(shown(&mut app), [""; 0]);
            assert_eq!(app.ui.volume_key_at, None);

            // A held key: each repeat starts the second again.
            app.ui.volume_key_at = millis_ago(900);
            app.dispatch(&ctx, Action::VolumeDelta(step));
            let age = app.ui.volume_key_at.expect("pressed").elapsed();
            assert!(age < Duration::from_millis(100), "{age:?}");
            app.ui.volume_key_at = None;
        }
    }

    #[test]
    fn volume_popup_asks_for_the_frame_that_removes_it() {
        use crate::audio::PlayerState;
        use std::time::Duration;

        let (mut app, _ports, ctx, size) = playing_200s();
        let delay = |app: &mut App| {
            // Past the fade-in of the window's area, which asks for frames of its own.
            settle(app, &ctx, size, Vec::new(), 30);
            let out = output(app, &ctx, size);
            let d = out.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
            out.drop_without_applying_deltas();
            d
        };
        for (state, loaded) in [
            (PlayerState::Stopped, true),
            (PlayerState::Paused, true),
            (PlayerState::Stopped, false),
        ] {
            app.state = state;
            if !loaded {
                app.now = None;
            }
            let idle = delay(&mut app);
            // The paused clock blinks, so it asks for frames of its own.
            if state == PlayerState::Stopped {
                assert!(
                    idle > Duration::from_secs(1),
                    "{state:?} {loaded}: {idle:?}"
                );
            }
            app.dispatch(&ctx, Action::VolumeDelta(-0.02));
            let d = delay(&mut app);
            assert!(d <= Duration::from_secs(1), "{state:?} {loaded}: {d:?}");
            let found = settle(&mut app, &ctx, size, Vec::new(), 1);
            assert_eq!(volume_texts(&found).len(), 1, "{found:?}");
            app.ui.volume_key_at = millis_ago(1000);
            let found = settle(&mut app, &ctx, size, Vec::new(), 3);
            assert_eq!(volume_texts(&found), [""; 0]);
        }
    }

    #[test]
    fn volume_popup_and_seek_popup_do_not_meet() {
        let (mut app, _ports, ctx, size) = playing_200s();
        app.dispatch(&ctx, Action::VolumeDelta(-0.02));
        app.dispatch(&ctx, Action::SeekRel(5000));
        let found = settle(&mut app, &ctx, size, Vec::new(), 3);
        let out = output(&mut app, &ctx, size);
        let rects = painted_rects(&out);
        out.drop_without_applying_deltas();
        // The box of a popup: the smallest painted rectangle around its text.
        let boxed = |text: &str| {
            *rects
                .iter()
                .filter(|r| r.contains_rect(rect_of(&found, text)))
                .min_by(|a, b| a.area().total_cmp(&b.area()))
                .expect("a box")
        };
        let volume = boxed(&volume_texts(&found)[0]);
        let seek = boxed(&popup_texts(&found)[0]);
        assert!(volume.height() < 30.0 && seek.height() < 30.0);
        assert!(!volume.intersects(seek), "{volume:?} {seek:?}");
    }

    #[test]
    fn wheel_and_drag_on_the_bar_and_the_volume_popup() {
        let (mut app, _ports, ctx, size) = playing_200s();
        app.update_cfg(|c| c.volume = 0.5);
        let found = texts(&mut app, &ctx, size, Vec::new());
        let label = rect_of(&found, "VOL");
        let on_bar = pos2(label.right() + 40.0, label.center().y);
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let mut time = 10.0;
        let mut frame = |app: &mut App, step: f64, events: Vec<Event>| {
            time += step;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                time: Some(time),
                events,
                ..Default::default()
            };
            let out = ctx.run_ui(input, |ui| show(app, ui));
            let found = painted_texts(&out);
            out.drop_without_applying_deltas();
            found
        };

        // MPRIS sets the volume with this action.
        app.dispatch(&ctx, Action::SetVolume(0.5));
        assert_eq!(app.ui.volume_key_at, None);

        frame(&mut app, 0.1, vec![Event::PointerMoved(on_bar)]);
        frame(&mut app, 1.0, Vec::new());
        let hovered = frame(&mut app, 1.0, Vec::new());
        assert_eq!(volume_texts(&hovered), ["Volume 50%"], "the tooltip");

        let wheel = Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: vec2(0.0, 1.0),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
        };
        let turned = frame(&mut app, 0.1, vec![wheel.clone()]);
        assert_eq!(volume_texts(&turned), ["Volume 52%"], "{turned:?}");
        assert!(app.ui.volume_key_at.is_some());
        for _ in 0..3 {
            let after = frame(&mut app, 1.0, Vec::new());
            assert_eq!(volume_texts(&after), ["Volume 52%"], "{after:?}");
        }

        // A click or a drag on the bar: the box goes, the tooltip takes over.
        for drag in [false, true] {
            app.ui.volume_key_at = Some(std::time::Instant::now());
            frame(&mut app, 0.1, vec![button(on_bar, true)]);
            if drag {
                let to = on_bar + vec2(30.0, 0.0);
                frame(&mut app, 0.1, vec![Event::PointerMoved(to)]);
                assert_eq!(app.ui.volume_key_at, None, "drag");
                // The wheel does nothing while the hand is on the bar.
                let held = app.cfg.volume;
                let turned = frame(&mut app, 0.1, vec![wheel.clone()]);
                assert_eq!(app.cfg.volume, held, "wheel during a drag");
                assert_eq!(app.ui.volume_key_at, None, "wheel during a drag");
                assert!(volume_texts(&turned).len() <= 1, "{turned:?}");
                frame(&mut app, 0.1, vec![button(to, false)]);
            } else {
                frame(&mut app, 0.1, vec![button(on_bar, false)]);
            }
            assert_eq!(app.ui.volume_key_at, None, "drag {drag}");
            // egui holds tooltips back after a click until the pointer comes again.
            frame(&mut app, 0.1, vec![Event::PointerGone]);
            frame(&mut app, 0.1, vec![Event::PointerMoved(on_bar)]);
            frame(&mut app, 1.0, Vec::new());
            let after = frame(&mut app, 1.0, Vec::new());
            assert_eq!(volume_texts(&after).len(), 1, "drag {drag}: {after:?}");
        }
    }

    /// The volume and balance bars apply the dragged place in the same frame, before the
    /// pointer is released, and the engine hears each one.
    #[test]
    fn volume_and_balance_follow_the_drag() {
        use crate::theme::Theme;

        let size = vec2(900.0, 700.0);
        let cfg = Config {
            show_library: false,
            ..Config::default()
        };
        let (mut app, ports, ctx) = painted_window(&Theme::winamp(), cfg, size);
        let mut time = 0.0;
        let mut frame = |app: &mut App, events: Vec<Event>| {
            time += 0.1;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                time: Some(time),
                events,
                ..Default::default()
            };
            let out = ctx.run_ui(input, |ui| show(app, ui));
            let found = painted_texts(&out);
            let rects = painted_rects(&out);
            out.drop_without_applying_deltas();
            (found, rects)
        };
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let fractions = [0.2_f32, 0.45, 0.7];
        for (name, balance) in [("VOL", false), ("BAL", true)] {
            let (found, rects) = frame(&mut app, Vec::new());
            let label = rect_of(&found, name);
            let track = rects
                .iter()
                .copied()
                .filter(|r| {
                    (r.height() - 6.0).abs() < 0.1
                        && r.width() > 50.0
                        && r.left() > label.left()
                        && (r.center().y - label.center().y).abs() < 2.0
                })
                .min_by(|a, b| a.left().total_cmp(&b.left()))
                .unwrap_or_else(|| panic!("{name}: no bar track beside {label:?}"));
            let at = |f: f32| pos2(track.left() + f * track.width(), track.center().y);
            let expected = |f: f32| {
                if balance {
                    let b = f * 2.0 - 1.0;
                    if b.abs() < 0.04 {
                        0.0
                    } else {
                        b.clamp(-1.0, 1.0)
                    }
                } else {
                    f.clamp(0.0, 1.0)
                }
            };
            let in_cfg = |app: &App| {
                if balance {
                    app.cfg.balance
                } else {
                    app.cfg.volume
                }
            };
            let in_engine = || {
                if balance {
                    ports.shared.balance.load()
                } else {
                    ports.shared.volume.load()
                }
            };

            let start = at(fractions[0]);
            frame(&mut app, vec![Event::PointerMoved(start)]);
            frame(&mut app, vec![button(start, true)]);
            let mut last = in_cfg(&app);
            for &f in &fractions[1..] {
                frame(&mut app, vec![Event::PointerMoved(at(f))]);
                let want = expected(f);
                let now = in_cfg(&app);
                assert!(
                    (now - want).abs() < 1e-4,
                    "{name}: drag to {f}: cfg {now}, want {want}"
                );
                assert!(
                    (in_engine() - now).abs() < 1e-6,
                    "{name}: drag to {f}: engine {}, cfg {now}",
                    in_engine()
                );
                assert_ne!(now, last, "{name}: drag to {f} changed nothing");
                last = now;
            }
            let end = at(fractions[2]);
            frame(&mut app, vec![button(end, false)]);
            assert_eq!(in_cfg(&app), last, "{name}: release");
            assert!((in_engine() - last).abs() < 1e-6, "{name}: release engine");
            frame(&mut app, Vec::new());
            assert_eq!(in_cfg(&app), last, "{name}: after release");
            assert!(
                (in_engine() - last).abs() < 1e-6,
                "{name}: after release engine"
            );
        }
    }

    #[test]
    fn hover_moves_no_text() {
        let size = vec2(980.0, 736.0);
        for zoom in [1.0, 2.0] {
            let mut cfg = Config {
                show_library: true,
                show_eq: true,
                show_playlist: true,
                library_view: LibraryView::TrackList,
                ..Config::default()
            };
            cfg.eq.preset.clear();
            let (mut app, _ports) = App::for_test(cfg, None);
            app.playlists = ["one", "two", "three"].map(Playlist::new).into();
            app.active = 0;
            app.playlists[0].tracks = (0..3)
                .map(|i| Track {
                    path: format!("/nonexistent/khz/{i}.mp3").into(),
                    duration_ms: Some(60_000),
                    ..Default::default()
                })
                .collect();
            let ctx = themed(&mut app, size, zoom);

            let rest = settle(&mut app, &ctx, size, Vec::new(), 5);
            for text in ["one", "two", "three", "Title", "Tracks", "Presets"] {
                assert!(has(&rest, text), "{text}: {rest:?}");
            }
            sweep(&mut app, &ctx, size, &rest, &format!("zoom {zoom}"));

            // The closed view list is one of the texts that read "Tracks".
            let rest = settle(&mut app, &ctx, size, vec![Event::PointerGone], 5);
            let open = rest
                .iter()
                .filter(|(t, _)| t == "Tracks")
                .find_map(|(_, r)| {
                    let open = click(&mut app, &ctx, size, r.center());
                    has(&open, "Folders").then_some(open)
                })
                .expect("the library view list opens");
            sweep(
                &mut app,
                &ctx,
                size,
                &open,
                &format!("zoom {zoom}, view list"),
            );

            // A click outside closes the list.
            let closed = click(&mut app, &ctx, size, Pos2::new(2.0, 2.0));
            assert!(!has(&closed, "Folders"), "{closed:?}");
            let presets = closed.iter().find(|(t, _)| t == "Presets").unwrap().1;
            let open = click(&mut app, &ctx, size, presets.center());
            let first = app.builtin_presets[0].name.clone();
            assert!(has(&open, &first), "{first}: {open:?}");
            sweep(
                &mut app,
                &ctx,
                size,
                &open,
                &format!("zoom {zoom}, preset list"),
            );
        }
    }

    #[test]
    fn footer_clear_of_buttons_at_minimum_width() {
        const MENUS: [&str; 5] = ["ADD", "REM", "SEL", "MISC", "LIST"];
        let size = vec2(MAIN_W, 736.0);
        let zooms = [0.75, 1.0, 1.25, 2.0];
        let sizes = [9.0, 12.0, 18.0, 24.0];
        for (zoom, text_size) in zooms.into_iter().flat_map(|z| sizes.map(|s| (z, s))) {
            // (tracks, each one's duration, whether all are selected)
            for (n, duration_ms, all) in [(12_345, 3_600_000, true), (3, 60_000, false)] {
                let mut cfg = Config {
                    show_library: false,
                    playlist_text_size: text_size,
                    ..Config::default()
                };
                cfg.download.folder = Some(crate::config::test_dir("window-footer-dl"));
                let (mut app, _ports) = App::for_test(cfg, None);
                let pl = &mut app.playlists[app.active];
                pl.tracks = (0..n)
                    .map(|i| Track {
                        path: format!("/nonexistent/khz/{i}.mp3").into(),
                        duration_ms: Some(duration_ms),
                        ..Default::default()
                    })
                    .collect();
                if all {
                    pl.select_all();
                } else {
                    pl.selected.insert(0);
                }
                app.start_download("https://e/x", false);
                assert_eq!(app.download_label().as_deref(), Some("DL 1"));

                let ctx = themed(&mut app, size, zoom);
                let found = settle(&mut app, &ctx, size, Vec::new(), 3);
                let list = found
                    .iter()
                    .find(|(t, _)| t == "LIST")
                    .expect("LIST is painted")
                    .1;
                let pad = ctx.global_style().spacing.button_padding.x * text_size / 12.0;
                let limit = list.right() + pad;
                for menu in MENUS {
                    let r = found.iter().find(|(t, _)| t == menu).expect(menu).1;
                    assert!(r.right() <= size.x, "size {text_size}: {menu} at {r:?}");
                }
                let row: Vec<_> = found
                    .iter()
                    .filter(|(t, r)| {
                        (r.center().y - list.center().y).abs() <= 6.0 && !MENUS.contains(&&**t)
                    })
                    .collect();
                // Above size 12 the info line may be on a second row, below the menus.
                let below: Vec<_> = found
                    .iter()
                    .filter(|(_, r)| r.center().y > list.center().y + 6.0)
                    .collect();
                let footer: Vec<_> = row.iter().chain(&below).copied().collect();
                assert!(
                    footer.iter().any(|(t, _)| t.contains("tracks")),
                    "{footer:?}"
                );
                assert!(text_size > 12.0 || below.is_empty(), "{below:?}");
                for (t, r) in &below {
                    assert!(
                        r.left() >= 0.0 && r.right() <= size.x,
                        "zoom {zoom}, size {text_size}, {n} tracks: {t:?} at {r:?}"
                    );
                }
                for (t, r) in &row {
                    assert!(
                        r.left() >= limit && r.right() <= size.x,
                        "zoom {zoom}, size {text_size}, {n} tracks: {t:?} at {r:?} leaves {limit}..{}",
                        size.x
                    );
                }
                if !all {
                    assert!(
                        footer.iter().any(|(t, _)| t.contains("1 sel")),
                        "{footer:?}"
                    );
                    assert!(footer.iter().any(|(t, _)| t == "DL 1"), "{footer:?}");
                }
            }
        }
    }

    /// The window sizes of the title strip checks, each with whether the library is shown.
    /// Every one is run at every zoom, without and with a download.
    const STRIP_SIZES: [(f32, f32, bool); 4] = [
        (MAIN_W, MAIN_H, false),
        (280.0, MAIN_H, false),
        (MAIN_W, 736.0, true),
        (170.0, MAIN_H, false),
    ];

    fn strip_cases() -> impl Iterator<Item = (Vec2, bool, f32, bool)> {
        STRIP_SIZES.into_iter().flat_map(|(w, h, library)| {
            [0.75, 1.0, 1.25, 2.0].into_iter().flat_map(move |zoom| {
                [false, true].map(|download| (vec2(w, h), library, zoom, download))
            })
        })
    }

    /// Preset tool answers, so that no probe starts; ffmpeg's line is as long as a real one.
    fn tool_versions() -> ToolStatus {
        ToolStatus {
            ytdlp: Some(Ok("2026.12.12".into())),
            ffmpeg: Some(Ok(FFMPEG_LINE.into())),
            mpv: Some(Ok("v0.42.0".into())),
        }
    }

    const FFMPEG_LINE: &str = "ffmpeg version n9.0 Copyright (c) 2000-2026 the FFmpeg developers";

    fn strip_app(library: bool, download: bool, dir: &str) -> (App, crate::app::TestPorts) {
        let mut cfg = Config {
            show_library: library,
            ..Config::default()
        };
        cfg.window.library_w = Some(LIBRARY_W);
        cfg.download.folder = Some(crate::config::test_dir(dir));
        let (mut app, ports) = App::for_test(cfg, None);
        // About is drawn too: no test may start the real tools.
        app.set_tool_status(tool_versions());
        if download {
            app.start_download("https://e/x", false);
            assert_eq!(app.download_label().as_deref(), Some("DL 1"));
        }
        (app, ports)
    }

    /// What the title strip paints, left to right: each text with its box. The box of a window
    /// button is the button's, around the glyph; the glyph of `_` sits low in it.
    fn strip(found: &[(String, Rect)]) -> Vec<(String, Rect)> {
        let y = main_panel::TITLE_H / 2.0;
        let gear = icons(false).settings;
        let button = |t: &str| t == gear || t == "_" || t == "x";
        let level = |t: &str, r: &Rect| {
            let slack = if t == "_" { y } else { 3.0 };
            (r.center().y - y).abs() <= slack
        };
        // The library may paint at the same height, right of the strip.
        let end = found
            .iter()
            .filter(|(t, r)| t == "x" && level(t, r))
            .map(|(_, r)| r.left())
            .min_by(f32::total_cmp)
            .expect("x is painted");
        let mut strip: Vec<_> = found
            .iter()
            .filter(|(t, r)| level(t, r) && r.left() <= end)
            .map(|(t, r)| {
                let r = if button(t) {
                    Rect::from_center_size(Pos2::new(r.center().x, y), vec2(18.0, 14.0))
                } else {
                    *r
                };
                (t.clone(), r)
            })
            .collect();
        strip.sort_by(|a, b| a.1.left().total_cmp(&b.1.left()));
        strip
    }

    #[test]
    fn title_strip_never_overlaps() {
        let gear = icons(false).settings;
        for (size, library, zoom, download) in strip_cases() {
            let (mut app, _ports) = strip_app(library, download, "window-title-fit-dl");
            let ctx = themed(&mut app, size, zoom);
            let strip = strip(&settle(&mut app, &ctx, size, Vec::new(), 3));
            let state =
                format!("{size:?}, library {library}, zoom {zoom}, download {download}: {strip:?}");

            let at = |name: &str| {
                let found: Vec<_> = strip.iter().filter(|(t, _)| t == name).collect();
                assert!(found.len() <= 1, "{name} twice at {state}");
                found.first().map(|(_, r)| *r)
            };
            for name in [gear, "_", "x"] {
                assert!(at(name).is_some(), "no {name} at {state}");
            }
            assert!(
                strip.first().is_some_and(|(t, _)| t.ends_with("kHz")),
                "no name at {state}"
            );
            let end = at("x").map(|r| r.center().x + 14.0).unwrap_or_default();
            assert_eq!(
                library && !app.library_in_place(&ctx),
                end < size.x - 100.0,
                "panel ends at {end}, {state}"
            );
            for (t, r) in &strip {
                assert!(
                    r.left() >= 0.0 && r.right() <= end,
                    "{t:?} leaves 0..{end} at {state}"
                );
            }
            for pair in strip.windows(2) {
                assert!(
                    pair[0].1.right() <= pair[1].1.left(),
                    "{:?} overlaps {:?} at {state}",
                    pair[0].0,
                    pair[1].0
                );
            }

            let order: Vec<&str> = strip.iter().skip(1).map(|(t, _)| t.as_str()).collect();
            if size.x == MAIN_W && !library {
                let want: &[&str] = if download {
                    &["DL 1", main_panel::VERSION, gear, "_", "x"]
                } else {
                    &[main_panel::VERSION, gear, "_", "x"]
                };
                assert_eq!(order, want, "{state}");
            }
            if download && at(main_panel::VERSION).is_some() {
                assert!(at("DL 1").is_some(), "version without the label at {state}");
            }
        }
    }

    /// Presses at `from`, moves to `to` and releases there; the viewport commands of all frames.
    fn press_and_release(
        app: &mut App,
        ctx: &egui::Context,
        size: Vec2,
        from: Pos2,
        to: Pos2,
    ) -> Vec<egui::ViewportCommand> {
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let frames = [
            vec![Event::PointerMoved(from)],
            vec![button(from, true)],
            vec![Event::PointerMoved(to)],
            vec![button(to, false)],
            Vec::new(),
        ];
        let mut commands = Vec::new();
        for events in frames {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                events,
                ..Default::default()
            };
            let out = ctx.run_ui(input, |ui| show(app, ui));
            commands.extend_from_slice(&out.viewport_output[&egui::ViewportId::ROOT].commands);
            out.drop_without_applying_deltas();
        }
        commands
    }

    #[test]
    fn title_strip_buttons_work_at_every_width() {
        use egui::ViewportCommand::{Close, Minimized, StartDrag};

        let gear = icons(false).settings;
        let version = main_panel::VERSION;
        // Each text, and how far down the pointer moves between press and release.
        let targets = [
            (gear, 0.0),
            ("_", 0.0),
            ("x", 0.0),
            ("DL 1", 0.0),
            (version, 20.0),
            (version, 0.0),
        ];
        for (size, library, zoom, download) in strip_cases() {
            for (target, moved) in targets {
                let (mut app, _ports) = strip_app(library, download, "window-title-click-dl");
                let ctx = themed(&mut app, size, zoom);
                let strip = strip(&settle(&mut app, &ctx, size, Vec::new(), 3));
                let state = format!(
                    "{target:?} moved {moved} at {size:?}, library {library}, zoom {zoom}, \
                     download {download}"
                );
                let Some(from) = strip
                    .iter()
                    .find(|(t, _)| t == target)
                    .map(|(_, r)| r.center())
                else {
                    // A label may be left out; `title_strip_never_overlaps` says when.
                    assert!(target == "DL 1" || target == version, "{state}");
                    assert!(
                        target != version || size.x != MAIN_W || library,
                        "no version at {state}"
                    );
                    continue;
                };
                let to = from + vec2(0.0, moved);
                let commands = press_and_release(&mut app, &ctx, size, from, to);
                let sent = |c: egui::ViewportCommand| commands.contains(&c);

                // A drag that starts on the version moves the window.
                assert_eq!(sent(StartDrag), moved > 0.0, "{state}: {commands:?}");
                assert_eq!(app.ui.modals.settings_open, target == gear, "{state}");
                assert_eq!(
                    sent(Minimized(true)),
                    target == "_",
                    "{state}: {commands:?}"
                );
                assert_eq!(sent(Close), target == "x", "{state}: {commands:?}");
                assert_eq!(app.ui.modals.jobs_open, target == "DL 1", "{state}");
                assert_eq!(
                    app.ui.modals.about_open,
                    target == version && moved == 0.0,
                    "{state}"
                );
            }
        }
    }

    #[test]
    fn a_dialog_keeps_the_version_click() {
        let size = vec2(1000.0, 900.0);
        for settings in [true, false] {
            let (mut app, _ports) = strip_app(false, false, "window-version-dialog-dl");
            let ctx = themed(&mut app, size, 1.0);
            let found = settle(&mut app, &ctx, size, Vec::new(), 3);
            let at = rect_of(&found, main_panel::VERSION).center();
            if settings {
                app.open_settings();
            } else {
                app.open_about();
            }
            settle(&mut app, &ctx, size, Vec::new(), 5);

            click(&mut app, &ctx, size, at);
            settle(&mut app, &ctx, size, Vec::new(), 3);
            assert!(!app.ui.modals.settings_open, "settings {settings}");
            assert!(!app.ui.modals.about_open, "settings {settings}");
        }
    }

    #[track_caller]
    fn rect_of(found: &[(String, Rect)], text: &str) -> Rect {
        found
            .iter()
            .find(|(t, _)| t == text)
            .unwrap_or_else(|| panic!("{text:?} is not painted: {found:?}"))
            .1
    }

    /// The painted rectangles of a frame: fills, strokes and frames.
    fn painted_rects(out: &egui::FullOutput) -> Vec<Rect> {
        fn collect(shape: &egui::Shape, out: &mut Vec<Rect>) {
            match shape {
                egui::Shape::Rect(r) => out.push(r.rect),
                egui::Shape::Vec(v) => v.iter().for_each(|s| collect(s, out)),
                _ => {}
            }
        }
        let mut found = Vec::new();
        for c in &out.shapes {
            collect(&c.shape, &mut found);
        }
        found
    }

    #[test]
    fn panels_share_their_side_lines_and_margins() {
        let size = vec2(MAIN_W, 600.0);
        let mut cfg = Config {
            show_playlist: true,
            show_eq: false,
            show_library: false,
            ..Config::default()
        };
        cfg.video.enabled = false;
        let (mut app, _ports) = App::for_test(cfg, None);
        let ctx = themed(&mut app, size, 1.0);
        settle(&mut app, &ctx, size, Vec::new(), 3);
        let out = output(&mut app, &ctx, size);
        let found = painted_texts(&out);
        let rects = painted_rects(&out);
        out.drop_without_applying_deltas();
        let near = |a: f32, b: f32| (a - b).abs() <= 0.5;

        let seek = rects
            .iter()
            .find(|r| near(r.height(), 6.0) && r.width() > size.x - 40.0)
            .expect("the seek bar");
        // The section frame takes one point, the margin the other eight.
        assert!(near(seek.left(), 9.0), "{seek:?}");
        assert!(near(seek.right(), size.x - 9.0), "{seek:?}");
        let close = ctx
            .read_response(Id::new(("title-btn", "x")))
            .expect("the close button")
            .rect;
        assert!(near(close.right(), seek.right()), "{close:?}, {seek:?}");

        let prev = rect_of(&found, icons(app.nerd_font).prev);
        let button = rects
            .iter()
            .find(|r| near(r.width(), 34.0) && r.contains(prev.center()))
            .expect("the previous button");
        let under = MAIN_H - button.bottom();
        assert!(near(under, 8.0), "{under} under {button:?}");

        let pad = ctx.global_style().spacing.button_padding.x.round();
        let vol = rect_of(&found, "VOL");
        let add = rect_of(&found, "ADD");
        assert!(near(add.left() - pad, vol.left()), "{add:?}, {vol:?}");
        let list = rects
            .iter()
            .filter(|r| r.top() > MAIN_H && r.width() > size.x - 40.0)
            .max_by(|a, b| a.height().total_cmp(&b.height()))
            .expect("the list");
        assert!(near(list.left(), seek.left()), "{list:?}, {seek:?}");
        assert!(near(list.right(), seek.right()), "{list:?}, {seek:?}");
        let totals = found
            .iter()
            .find(|(t, _)| t.contains("tracks"))
            .expect("the totals")
            .1;
        // A glyph box ends a side bearing short of its line.
        assert!(
            (totals.right() - seek.right()).abs() <= 1.5,
            "{totals:?}, {seek:?}"
        );
    }

    #[test]
    fn download_label_stands_apart_from_the_totals() {
        for text_size in [9.0, 12.0, 24.0] {
            let k = text_size / 12.0;
            let mut cfg = Config {
                show_library: false,
                show_playlist: true,
                show_eq: false,
                playlist_text_size: text_size,
                ..Config::default()
            };
            cfg.download.folder = Some(crate::config::test_dir("window-dl-gap-dl"));
            let (mut app, _ports) = App::for_test(cfg, None);
            let pl = &mut app.playlists[app.active];
            pl.tracks = (0..3)
                .map(|i| Track {
                    path: format!("/nonexistent/khz/{i}.mp3").into(),
                    duration_ms: Some(3_600_000),
                    ..Default::default()
                })
                .collect();
            pl.selected.insert(0);
            app.start_download("https://e/x", false);
            let ctx = themed(&mut app, vec2(MAIN_W, 600.0), 1.0);
            let mut on_one_row = 0;
            for width in (300..=1600).step_by(2) {
                let size = vec2(width as f32, 600.0);
                let found = settle(&mut app, &ctx, size, Vec::new(), 3);
                // The title strip has a label of its own.
                let footer = |wanted: &dyn Fn(&str) -> bool| {
                    found
                        .iter()
                        .find(|(t, r)| wanted(t) && r.top() > MAIN_H)
                        .map(|(_, r)| *r)
                };
                let (Some(label), Some(info)) =
                    (footer(&|t| t == "DL 1"), footer(&|t| t.contains("tracks")))
                else {
                    continue;
                };
                if (label.center().y - info.center().y).abs() > 6.0 * k {
                    continue;
                }
                on_one_row += 1;
                let gap = info.left() - label.right();
                let state = format!("size {text_size}, width {width}: {label:?}, {info:?}");
                assert!(gap >= 9.0 * k, "{gap} apart at {state}");
                let pad = ctx.global_style().spacing.button_padding.x * k;
                let list = footer(&|t| t == "LIST").expect("LIST");
                assert!(
                    label.left() >= list.right() + pad - 0.5,
                    "{list:?}, {state}"
                );
            }
            assert!(on_one_row > 50, "size {text_size}: {on_one_row}");
        }
    }

    #[test]
    fn about_values_share_one_column() {
        let size = vec2(1000.0, 900.0);
        let (mut app, _ports) = strip_app(false, false, "window-about-column-dl");
        let ctx = themed(&mut app, size, 1.0);
        // As wide as the app's Nerd Font: the two grids' labels differ in width.
        ctx.all_styles_mut(|st| {
            let font = egui::FontId::monospace(13.0);
            st.text_styles.insert(egui::TextStyle::Body, font);
        });
        app.open_about();
        let found = settle(&mut app, &ctx, size, Vec::new(), 5);
        let version = rect_of(&found, env!("CARGO_PKG_VERSION"));
        for tool in ["2026.12.12", FFMPEG_LINE, "v0.42.0"] {
            let r = rect_of(&found, tool);
            assert!(
                // Glyph boxes: a side bearing is up to a point.
                (r.left() - version.left()).abs() <= 1.5,
                "{tool}: {r:?}, {version:?}"
            );
        }
    }

    /// One frame as the app runs it: the global keys, their actions, then the window.
    fn app_frame(app: &mut App, ctx: &egui::Context, events: Vec<Event>) -> Vec<Action> {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 900.0))),
            events,
            ..Default::default()
        };
        let mut sent = Vec::new();
        ctx.run_ui(input, |ui| {
            let ctx = ui.ctx().clone();
            sent = app.frame_keys(&ctx);
            for a in &sent {
                app.dispatch(&ctx, *a);
            }
            show(app, ui);
        })
        .drop_without_applying_deltas();
        sent
    }

    fn key(key: egui::Key, pressed: bool, repeat: bool) -> Event {
        Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat,
            modifiers: egui::Modifiers::NONE,
        }
    }

    #[test]
    fn about_opens_and_closes_with_f1() {
        use egui::Key::{Escape, F1, Space};

        let (mut app, _ports) = strip_app(false, false, "window-about-f1-dl");
        let ctx = themed(&mut app, vec2(1000.0, 900.0), 1.0);
        let down = |k| vec![key(k, true, false)];
        let held = |k| vec![key(k, true, true)];
        let again = |k| vec![key(k, false, false), key(k, true, false)];
        let up = |k| vec![key(k, false, false)];

        assert_eq!(app_frame(&mut app, &ctx, down(F1)), [Action::About]);
        assert!(app.ui.modals.about_open, "after the opening press");
        for _ in 0..2 {
            app_frame(&mut app, &ctx, held(F1));
            assert!(app.ui.modals.about_open, "F1 held");
        }
        app_frame(&mut app, &ctx, again(F1));
        assert!(!app.ui.modals.about_open, "second press");
        app_frame(&mut app, &ctx, held(F1));
        assert!(!app.ui.modals.about_open, "held after closing");
        app_frame(&mut app, &ctx, up(F1));

        app_frame(&mut app, &ctx, down(F1));
        app_frame(&mut app, &ctx, up(F1));
        assert!(app.ui.modals.about_open);
        assert_eq!(app_frame(&mut app, &ctx, down(Space)), []);
        app_frame(&mut app, &ctx, up(Space));
        app_frame(&mut app, &ctx, down(Escape));
        assert!(!app.ui.modals.about_open, "Esc");
        app_frame(&mut app, &ctx, up(Escape));

        app.open_settings();
        app_frame(&mut app, &ctx, Vec::new());
        assert_eq!(app_frame(&mut app, &ctx, down(F1)), []);
        assert!(!app.ui.modals.about_open, "over Settings");
        assert!(app.ui.modals.settings_open);
    }

    #[test]
    fn about_fits_every_window() {
        let url = env!("CARGO_PKG_REPOSITORY");
        let cases = [
            (vec2(MAIN_W, MAIN_H), 0.75),
            (vec2(MAIN_W, MAIN_H), 1.0),
            (vec2(MAIN_W, MAIN_H), 2.0),
            (vec2(MAIN_W, MAIN_H), 3.0),
            (vec2(280.0, MAIN_H), 2.0),
            (vec2(1000.0, 900.0), 1.0),
        ];
        for (size, zoom) in cases {
            let state = format!("{size:?}, zoom {zoom}");
            let (mut app, _ports) = strip_app(false, false, "window-about-fit-dl");
            let ctx = themed(&mut app, size, zoom);
            app.open_about();
            let window = Rect::from_min_size(Pos2::ZERO, size);
            // The dialog is painted last: its texts run from its title on.
            let dialog = |found: Vec<(String, Rect)>| {
                let from = found
                    .iter()
                    .position(|(t, _)| t == "About kHz player")
                    .unwrap_or_else(|| panic!("no title at {state}: {found:?}"));
                found[from..].to_vec()
            };
            let check = |found: &[(String, Rect)]| {
                let area = ctx
                    .memory(|m| m.area_rect(Id::new("about")))
                    .expect("the dialog has an area");
                for name in ["About kHz player", "Close"] {
                    let r = rect_of(found, name);
                    assert!(window.contains_rect(r), "{name} at {r:?}, {state}");
                }
                for (t, r) in found {
                    let edge = area.right().min(window.right());
                    assert!(r.right() <= edge, "{t:?} passes {edge}: {r:?}, {state}");
                }
            };

            let found = dialog(settle(&mut app, &ctx, size, Vec::new(), 5));
            check(&found);
            if size.y > 800.0 {
                let close = rect_of(&found, "Close");
                for text in [
                    env!("CARGO_PKG_VERSION"),
                    env!("CARGO_PKG_LICENSE"),
                    url,
                    "yt-dlp",
                    "2026.12.12",
                    "ffmpeg",
                    FFMPEG_LINE,
                    "mpv",
                    "v0.42.0",
                ] {
                    assert!(rect_of(&found, text).bottom() <= close.top(), "{text}");
                }
            }

            let over = window.center();
            texts(&mut app, &ctx, size, vec![Event::PointerMoved(over)]);
            let scroll = |by| Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, by),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            };
            // The rows stay close: no cell takes the free height of the body. A low window
            // shows a pair of them only part of the way down.
            let mut rows = vec![("License", "Project"), ("Project", "Tools")];
            let mut found = found;
            for _ in 0..60 {
                rows.retain(|&(above, below)| {
                    let at = |name: &str| found.iter().find(|(t, _)| t == name).map(|(_, r)| *r);
                    let (Some(a), Some(b), Some(link)) = (at(above), at(below), at(url)) else {
                        return true;
                    };
                    let gap = b.top() - a.bottom();
                    assert!(
                        gap <= link.height() + 3.0 * a.height(),
                        "{above} to {below}: {gap}, {state}"
                    );
                    false
                });
                if rows.is_empty() {
                    break;
                }
                found = dialog(settle(&mut app, &ctx, size, vec![scroll(-8.0)], 10));
            }
            assert!(rows.is_empty(), "never shown together: {rows:?}, {state}");
            let wheel = scroll(-5000.0);
            let found = dialog(settle(&mut app, &ctx, size, vec![wheel], 40));
            check(&found);
            let (keys, text) = shortcuts::main_keys().pop().expect("a key row");
            let close = rect_of(&found, "Close");
            for t in [keys.as_str(), text] {
                let r = rect_of(&found, t);
                assert!(
                    window.contains_rect(r) && r.bottom() <= close.top(),
                    "{t:?} at {r:?}, Close at {close:?}, {state}"
                );
            }
        }
    }

    /// A dialog of `dialogs_fit_every_window`.
    struct DialogCase {
        id: &'static str,
        title: &'static str,
        /// Controls that must be inside the window.
        inside: &'static [&'static str],
        /// Width of the content in a large window.
        width: f32,
        text_size: f32,
        open: fn(&mut App),
    }

    fn long_track() -> Track {
        let long = |c: &str| Some(format!("{c} ").repeat(60));
        Track {
            title: long("title"),
            artist: long("artist"),
            album: long("album"),
            ..Track::from_path(format!("/nonexistent/khz/{}.flac", "p".repeat(200)).into())
        }
    }

    /// File info of `long_track` with the cover at `art`, once its texture is loaded.
    fn open_info_with_cover(app: &mut App, ctx: &egui::Context, size: Vec2, art: &std::path::Path) {
        app.open_info(long_track());
        app.ui.info_art = Some(art.to_path_buf());
        for _ in 0..500 {
            texts(app, ctx, size, Vec::new());
            if app.ui.info_cover.texture().is_some() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("no cover texture");
    }

    fn open_downloads(app: &mut App) {
        app.ui.modals.jobs_open = true;
    }

    fn open_confirm(app: &mut App) {
        app.playlists[app.active].add([Track::from_path("/nonexistent/khz/a.mp3".into())]);
        app.request_confirm(crate::app::Confirm::ClearPlaylist(app.active));
    }

    fn open_tags(app: &mut App) {
        app.library = some_tracks(3).collect();
        app.apply_library_act(crate::app::Act::EditTags(vec![0, 1, 2]));
        // The notes of the read job change the height of the dialog when it ends.
        let dialog = app.ui.modals.tags.as_mut().expect("the tag dialog");
        dialog.finish_reading();
    }

    const JUMP_HINT: &str =
        "Enter play · Ctrl+Enter enqueue · Esc close · ↑↓ PgUp PgDn Ctrl+Home/End select";

    const INFO_BUTTONS: [&str; 4] = ["Edit", "Copy path", "Open folder", "Close"];

    fn dialog_cases() -> [DialogCase; 8] {
        use crate::app::PromptKind;

        let case = |id, title, inside, width, open| DialogCase {
            id,
            title,
            inside,
            width,
            text_size: 12.0,
            open,
        };
        let ok: &[&str] = &["OK", "Cancel"];
        [
            case(
                "jump",
                "Jump to file",
                &["Enqueue", JUMP_HINT],
                480.0,
                |a| a.open_jump(),
            ),
            case("info", "File info", &INFO_BUTTONS, 460.0, |a| {
                a.open_info(long_track())
            }),
            case(
                "jobs",
                "Downloads",
                &["Clear", "Close"],
                520.0,
                open_downloads,
            ),
            case(
                "tags",
                "Edit tags",
                &["Continue", "Close"],
                420.0,
                open_tags,
            ),
            case(
                "confirm",
                "Clear playlist",
                &["Cancel", "Clear playlist"],
                380.0,
                open_confirm,
            ),
            case("prompt", "New playlist name", ok, 420.0, |a| {
                a.open_prompt(PromptKind::NewPlaylist, "")
            }),
            case("prompt", "Save EQ preset as", ok, 420.0, |a| {
                a.open_prompt(PromptKind::SavePreset, "")
            }),
            DialogCase {
                text_size: 24.0,
                ..case("prompt", "Download URL (yt-dlp)", ok, 840.0, |a| {
                    a.open_prompt(PromptKind::Download, "")
                })
            },
        ]
    }

    /// The eight dialogs: the openers of `dialog_cases` and `scroll_dialogs`.
    fn eight_dialogs() -> Vec<Opened> {
        let mut dialogs = Vec::new();
        for c in dialog_cases() {
            if dialogs.iter().all(|(id, _)| *id != c.id) {
                dialogs.push((c.id, c.open));
            }
        }
        for (title, open) in scroll_dialogs() {
            if let Some(id) = match title {
                "About kHz player" => Some("about"),
                "Settings" => Some("settings"),
                _ => None,
            } {
                dialogs.push((id, open));
            }
        }
        assert_eq!(dialogs.len(), 8);
        dialogs
    }

    /// True while the dialog `id` is open.
    fn dialog_open(app: &App, id: &str) -> bool {
        let m = &app.ui.modals;
        match id {
            "prompt" => m.prompt.is_some(),
            "confirm" => m.confirm.is_some(),
            "jump" => m.jump.is_some(),
            "info" => m.info.is_some(),
            "tags" => m.tags.is_some(),
            "jobs" => m.jobs_open,
            "about" => m.about_open,
            "settings" => m.settings_open,
            other => panic!("unknown dialog {other}"),
        }
    }

    /// The open dialog of `case`: its title and controls are inside the window, and no text passes
    /// its right edge. Returns its area.
    #[track_caller]
    fn check_dialog(
        ctx: &egui::Context,
        size: Vec2,
        case: &DialogCase,
        found: &[(String, Rect)],
        state: &str,
    ) -> Rect {
        let window = Rect::from_min_size(Pos2::ZERO, size);
        // The dialog is painted last: its texts run from its title on. A button can bear the words
        // of the title, so the title is the last such text that every control follows.
        let from = (0..found.len())
            .rev()
            .find(|&at| {
                let after = &found[at + 1..];
                found[at].0 == case.title
                    && case
                        .inside
                        .iter()
                        .all(|name| after.iter().any(|(t, _)| t == name))
            })
            .unwrap_or_else(|| panic!("no title with its controls at {state}: {found:?}"));
        let found = &found[from..];
        let title = (case.title, found[0].1);
        let controls = case
            .inside
            .iter()
            .map(|&name| (name, rect_of(&found[1..], name)));
        for (name, r) in std::iter::once(title).chain(controls) {
            assert!(window.contains_rect(r), "{name:?} at {r:?}, {state}");
        }
        if case.id == "info" {
            let tops = case.inside.iter().map(|&n| rect_of(&found[1..], n).top());
            let tops: Vec<f32> = tops.collect();
            assert!(
                tops.iter().all(|t| (t - tops[0]).abs() < 0.5),
                "the buttons are not on one line: {tops:?}, {state}"
            );
        }
        if case.id == "confirm" {
            let cancel = rect_of(found, "Cancel");
            let verb = rect_of(&found[1..], "Clear playlist");
            assert!(
                verb.left() > cancel.right(),
                "{verb:?} is not right of {cancel:?}, {state}"
            );
        }
        let area = ctx
            .memory(|m| m.area_rect(Id::new(case.id)))
            .expect("the dialog has an area");
        let edge = area.right().min(window.right());
        for (t, r) in found {
            assert!(r.right() <= edge, "{t:?} passes {edge}: {r:?}, {state}");
        }
        area
    }

    /// Frames after which a scrolled dialog has stopped moving: the room of its bar is animated.
    const SETTLED: usize = 20;

    #[test]
    fn dialogs_fit_every_window() {
        let large = vec2(1000.0, 900.0);
        let sizes = [
            vec2(MAIN_W, MAIN_H),
            vec2(MAIN_W, 406.0),
            vec2(340.0, 406.0),
            vec2(280.0, MAIN_H),
            large,
        ];
        let art = crate::config::test_dir("window-dialogs-art").join("cover.png");
        image::RgbaImage::new(256, 256).save(&art).unwrap();

        for (case, cover) in dialog_cases()
            .iter()
            .map(|c| (c, false))
            .chain([(&dialog_cases()[1], true)])
        {
            for (size, zoom) in sizes.iter().flat_map(|&s| [0.75, 1.0, 2.0].map(|z| (s, z))) {
                let state = format!("{} cover {cover}, {size:?}, zoom {zoom}", case.title);
                let (mut app, _ports) = strip_app(false, false, "window-dialogs-dl");
                app.update_cfg(|c| c.playlist_text_size = case.text_size);
                let ctx = themed(&mut app, large, zoom);
                let open = |app: &mut App, at: Vec2| match cover {
                    true => open_info_with_cover(app, &ctx, at, &art),
                    false => (case.open)(app),
                };

                // Opened in a large window, then shrunk; then closed and opened again.
                open(&mut app, large);
                let found = settle(&mut app, &ctx, large, Vec::new(), SETTLED);
                let area = check_dialog(&ctx, large, case, &found, &format!("large, {state}"));
                let frame = egui::Frame::popup(&ctx.global_style()).total_margin();
                assert_eq!(area.width(), case.width + frame.sum().x, "{state}");

                let found = settle(&mut app, &ctx, size, Vec::new(), SETTLED);
                let shrunk = check_dialog(&ctx, size, case, &found, &state);
                app.ui.modals = Default::default();
                settle(&mut app, &ctx, size, Vec::new(), 2);
                open(&mut app, size);
                let found = settle(&mut app, &ctx, size, Vec::new(), SETTLED);
                let again = check_dialog(&ctx, size, case, &found, &format!("reopened, {state}"));
                assert!(
                    (again.size() - shrunk.size()).length() <= 0.5,
                    "{shrunk:?} and {again:?}, {state}"
                );
            }
        }
    }

    #[test]
    fn a_long_playlist_name_keeps_the_buttons() {
        use crate::app::Confirm;

        let size = vec2(560.0, 206.0);
        for (kind, title) in [
            (Confirm::DeletePlaylist(0), "Delete playlist"),
            (Confirm::ClearPlaylist(0), "Clear playlist"),
        ] {
            for zoom in [0.75, 1.0, 2.0] {
                let (mut app, _ports) = strip_app(false, false, "long-playlist-name-dl");
                app.playlists[0].name = "word ".repeat(600);
                app.playlists[0].add(some_tracks(3));
                app.request_confirm(kind);
                let ctx = themed(&mut app, size, zoom);
                let found = settle(&mut app, &ctx, size, Vec::new(), SETTLED);
                let window = Rect::from_min_size(Pos2::ZERO, size);
                for (text, least) in [(title, 2), ("Cancel", 1)] {
                    let rects: Vec<Rect> = found
                        .iter()
                        .filter(|(t, _)| t == text)
                        .map(|(_, r)| *r)
                        .collect();
                    assert!(
                        rects.len() >= least,
                        "{title}, zoom {zoom}: {text:?} painted {} times: {rects:?}",
                        rects.len()
                    );
                    for r in rects {
                        assert!(
                            window.contains_rect(r),
                            "{title}, zoom {zoom}: {text:?} at {r:?} is outside {window:?}"
                        );
                    }
                }
            }
        }
    }

    fn wheel_down(app: &mut App, ctx: &egui::Context, size: Vec2) -> Vec<(String, Rect)> {
        let over = (size / 2.0).to_pos2();
        texts(app, ctx, size, vec![Event::PointerMoved(over)]);
        let wheel = Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, -5000.0),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
        };
        settle(app, ctx, size, vec![wheel], 40)
    }

    #[test]
    fn dialog_bodies_scroll_in_a_low_window() {
        let size = vec2(MAIN_W, MAIN_H);
        let art = crate::config::test_dir("window-dialog-scroll-art").join("cover.png");
        image::RgbaImage::new(256, 256).save(&art).unwrap();

        let (mut app, _ports) = strip_app(false, false, "window-dialog-scroll-info-dl");
        let ctx = themed(&mut app, size, 1.0);
        open_info_with_cover(&mut app, &ctx, size, &art);
        let found = settle(&mut app, &ctx, size, Vec::new(), 5);
        assert!(!has(&found, "ReplayGain"), "{found:?}");
        let found = wheel_down(&mut app, &ctx, size);
        let (last, close) = (rect_of(&found, "ReplayGain"), rect_of(&found, "Close"));
        assert!(last.bottom() <= close.top(), "{last:?} under {close:?}");

        let (mut app, _ports) = strip_app(false, true, "window-dialog-scroll-jobs-dl");
        let ctx = themed(&mut app, size, 1.0);
        for i in 0..3 {
            app.start_download(&format!("https://e/{i}"), false);
        }
        open_downloads(&mut app);
        let found = settle(&mut app, &ctx, size, Vec::new(), 5);
        assert!(!has(&found, "https://e/x"), "{found:?}");
        let found = wheel_down(&mut app, &ctx, size);
        let (last, close) = (rect_of(&found, "https://e/x"), rect_of(&found, "Close"));
        assert!(last.bottom() <= close.top(), "{last:?} under {close:?}");
    }

    #[test]
    fn downloads_show_the_newest_first() {
        let size = vec2(1000.0, 900.0);
        let (mut app, _ports) = strip_app(false, false, "window-dialog-newest-dl");
        let ctx = themed(&mut app, size, 1.0);
        // The heights of the horizontal lines of the dialog and of the addresses in it.
        let painted = |app: &mut App| {
            settle(app, &ctx, size, Vec::new(), 5);
            with_output(app, &ctx, size, |out| {
                let (mut lines, mut addresses) = (Vec::new(), Vec::new());
                for (shape, _) in dialog_shapes(out, "Downloads") {
                    match shape {
                        egui::Shape::LineSegment { points, .. } if points[0].y == points[1].y => {
                            lines.push(points[0].y);
                        }
                        egui::Shape::Text(t) if t.galley.text().starts_with("https://e/") => {
                            addresses.push((t.galley.text().to_owned(), t.pos.y));
                        }
                        _ => {}
                    }
                }
                addresses.sort_by(|a, b| a.1.total_cmp(&b.1));
                (lines, addresses)
            })
        };
        app.start_download("https://e/0", false);
        open_downloads(&mut app);
        let (lines, _) = painted(&mut app);
        assert_eq!(lines.len(), 1, "one row: {lines:?}");

        for i in 1..3 {
            app.start_download(&format!("https://e/{i}"), false);
        }
        app.fail_download("x");
        app.fail_download("x");
        let newest_first = |app: &mut App| {
            let (lines, addresses) = painted(app);
            let order: Vec<&str> = addresses.iter().map(|a| a.0.as_str()).collect();
            assert_eq!(order, ["https://e/2", "https://e/1", "https://e/0"]);
            for pair in addresses.windows(2) {
                let between = lines.iter().filter(|&&y| y > pair[0].1 && y < pair[1].1);
                assert_eq!(between.count(), 1, "{pair:?}: {lines:?}");
            }
            let ids: Vec<u64> = app.downloads().iter().map(|r| r.id).collect();
            assert_eq!(ids, [1, 2, 3]);
        };
        newest_first(&mut app);
        app.retry_download(1);
        newest_first(&mut app);
    }

    #[test]
    fn clear_empties_the_downloads_list() {
        let size = vec2(1000.0, 900.0);
        let (mut app, _ports) = strip_app(false, false, "window-dialog-clear-dl");
        let ctx = themed(&mut app, size, 1.0);
        // How the labels of "Clear" and "Close" are painted: a disabled button is faded.
        let paint = |app: &mut App| {
            settle(app, &ctx, size, Vec::new(), 20);
            with_output(app, &ctx, size, |out| {
                let shapes = dialog_shapes(out, "Downloads");
                ["Clear", "Close"].map(|name| {
                    shapes
                        .iter()
                        .find_map(|(s, _)| match s {
                            egui::Shape::Text(t) if t.galley.text() == name => {
                                Some((t.fallback_color, t.override_text_color, t.opacity_factor))
                            }
                            _ => None,
                        })
                        .unwrap_or_else(|| panic!("no button {name:?}"))
                })
            })
        };
        let clear = |app: &mut App| {
            let found = settle(app, &ctx, size, Vec::new(), 5);
            let at = rect_of(&dialog_texts(found, "Downloads"), "Clear").center();
            click(app, &ctx, size, at)
        };
        let urls = |app: &App| {
            let rows = app.downloads().iter();
            rows.map(|r| r.url.clone()).collect::<Vec<_>>()
        };

        open_downloads(&mut app);
        let found = settle(&mut app, &ctx, size, Vec::new(), 5);
        assert!(has(&found, "No downloads."), "{found:?}");
        let [off, close] = paint(&mut app);
        assert_ne!(off, close, "Clear is enabled on an empty list");

        for i in 0..4 {
            app.start_download(&format!("https://e/{i}"), false);
        }
        app.fail_download("HTTP Error 502");
        app.cancel_download(4);
        let [on, close] = paint(&mut app);
        assert_eq!(on, close, "Clear is disabled beside ended rows");
        let messages = app.ui.toasts.len();
        assert_eq!(messages, 1);

        let found = clear(&mut app);
        assert_eq!(urls(&app), ["https://e/1", "https://e/2"]);
        assert!(app.ui.modals.jobs_open);
        assert!(!has(&found, "https://e/0") && !has(&found, "https://e/3"));
        assert_eq!(app.ui.toasts.len(), messages);
        assert_eq!(paint(&mut app)[0], off, "Clear beside active rows only");

        app.fail_download("x");
        app.fail_download("x");
        let found = clear(&mut app);
        assert!(app.downloads().is_empty());
        assert!(has(&found, "No downloads."), "{found:?}");
        assert!(app.ui.modals.jobs_open);
    }

    #[test]
    fn downloads_open_at_a_new_download() {
        let (mut app, _ports, ctx, size) = ten_failures(1.0, "ui-jobs-top");
        app.open_jobs();
        let first = settle(&mut app, &ctx, size, Vec::new(), 20);
        let top = rect_of(&dialog_texts(first, "Downloads"), "yt-dlp").top();
        let found = dialog_texts(wheel_down(&mut app, &ctx, size), "Downloads");
        assert!(
            found.iter().all(|(t, r)| t != "yt-dlp" || r.top() < top),
            "the wheel did not move the list"
        );
        // "DL" of an open list moves nothing.
        app.open_jobs();
        let found = dialog_texts(settle(&mut app, &ctx, size, Vec::new(), 5), "Downloads");
        assert!(found.iter().all(|(t, r)| t != "yt-dlp" || r.top() < top));

        app.ui.modals.jobs_open = false;
        settle(&mut app, &ctx, size, Vec::new(), 5);
        app.start_download("https://e/new", false);
        app.open_jobs();
        let found = dialog_texts(settle(&mut app, &ctx, size, Vec::new(), 20), "Downloads");
        assert!(
            (rect_of(&found, "yt-dlp").top() - top).abs() < 0.5,
            "{found:?}"
        );
        assert!(has(&found, "https://e/new"), "{found:?}");
    }

    #[test]
    fn clear_leaves_no_scroll_behind() {
        let (mut app, _ports, ctx, size) = ten_failures(1.0, "ui-clear-scroll");
        app.open_jobs();
        settle(&mut app, &ctx, size, Vec::new(), 20);
        let found = dialog_texts(wheel_down(&mut app, &ctx, size), "Downloads");
        let at = rect_of(&found, "Clear").center();
        click(&mut app, &ctx, size, at);
        let found = settle(&mut app, &ctx, size, Vec::new(), 20);
        let dialog = dialog_texts(found, "Downloads");
        let (title, close) = (rect_of(&dialog, "Downloads"), rect_of(&dialog, "Close"));
        let empty = rect_of(&dialog, "No downloads.");
        assert!(
            empty.top() >= title.bottom() && empty.bottom() <= close.top(),
            "{empty:?} is not between {title:?} and {close:?}"
        );

        // "Details" of a cleared download opens the list and scrolls nowhere.
        app.ui.modals.jobs_open = false;
        settle(&mut app, &ctx, size, Vec::new(), 5);
        let boxes = details_boxes(&mut app, &ctx, size);
        click(&mut app, &ctx, size, boxes[0].center());
        assert!(app.ui.modals.jobs_open);
        assert_eq!(app.ui.modals.jobs_row, None);

        // Cleared before the list could scroll to the row.
        let (mut app, _ports, ctx, size) = ten_failures(1.0, "ui-clear-early");
        app.open_jobs_at(1);
        assert_eq!(app.ui.modals.jobs_row, Some(1));
        app.clear_downloads();
        settle(&mut app, &ctx, size, Vec::new(), 20);
        assert_eq!(app.ui.modals.jobs_row, None);
    }

    #[test]
    fn downloads_body_grows_with_its_rows() {
        let size = vec2(1000.0, 900.0);
        let (mut app, _ports) = strip_app(false, false, "window-dialog-grow-dl");
        let ctx = themed(&mut app, size, 1.0);
        open_downloads(&mut app);
        let height = |app: &mut App| {
            settle(app, &ctx, size, Vec::new(), 5);
            let area = ctx.memory(|m| m.area_rect(Id::new("jobs")));
            area.expect("the dialog").height()
        };
        let empty = height(&mut app);
        app.start_download("https://e/0", false);
        let one = height(&mut app);
        assert!(one > empty, "{empty} then {one}");
        for i in 1..20 {
            app.start_download(&format!("https://e/{i}"), false);
        }
        let full = height(&mut app);
        assert!(full > one && full < 450.0, "{one} then {full}");
    }

    /// The shapes of the dialog titled `title`: the dialog is painted last, from its title on.
    #[track_caller]
    fn dialog_shapes<'a>(out: &'a egui::FullOutput, title: &str) -> Vec<(&'a egui::Shape, Rect)> {
        let mut shapes = leaf_shapes(out);
        let from = shapes
            .iter()
            .rposition(|(s, _)| matches!(s, egui::Shape::Text(t) if t.galley.text() == title))
            .unwrap_or_else(|| panic!("no dialog {title:?}"));
        shapes.split_off(from)
    }

    /// The track and the handle of every scroll bar across `axis` (1: a vertical bar, 0: a
    /// horizontal one): filled rects 6 points thick that start at the same place, first the
    /// track, last the handle.
    fn bars(
        shapes: &[(&egui::Shape, Rect)],
        axis: usize,
    ) -> Vec<(egui::epaint::RectShape, egui::epaint::RectShape)> {
        let across = 1 - axis;
        let thin: Vec<&egui::epaint::RectShape> = shapes
            .iter()
            .filter_map(|(s, _)| match s {
                egui::Shape::Rect(r)
                    if r.fill != egui::Color32::TRANSPARENT
                        && (r.rect.size()[across] - 6.0).abs() < 0.01 =>
                {
                    Some(r)
                }
                _ => None,
            })
            .collect();
        let mut found = Vec::new();
        for (i, track) in thin.iter().enumerate() {
            let same = |r: &&&egui::epaint::RectShape| {
                (r.rect.min[across] - track.rect.min[across]).abs() < 0.01
            };
            if thin[..i].iter().any(|r| same(&r)) {
                continue;
            }
            if let Some(handle) = thin[i + 1..].iter().rfind(same) {
                found.push(((*track).clone(), (*handle).clone()));
            }
        }
        found
    }

    /// The one vertical bar of the dialog, its handle shorter than its track.
    #[track_caller]
    fn bar(
        out: &egui::FullOutput,
        title: &str,
        what: &str,
    ) -> (egui::epaint::RectShape, egui::epaint::RectShape) {
        let mut found = bars(&dialog_shapes(out, title), 1);
        assert_eq!(found.len(), 1, "{what}: {found:?}");
        let (track, handle) = found.remove(0);
        assert!(
            handle.rect.height() < track.rect.height(),
            "{what}: {track:?}, {handle:?}"
        );
        (track, handle)
    }

    /// The shapes of one more frame, for `check`.
    fn with_output<R>(
        app: &mut App,
        ctx: &egui::Context,
        size: Vec2,
        check: impl FnOnce(&egui::FullOutput) -> R,
    ) -> R {
        let out = output(app, ctx, size);
        let r = check(&out);
        out.drop_without_applying_deltas();
        r
    }

    /// The handle of the dialog's bar stands out from its track and from the dialog.
    #[track_caller]
    fn handle_stands_out(
        app: &mut App,
        ctx: &egui::Context,
        size: Vec2,
        title: &str,
        what: &str,
    ) -> Rect {
        with_output(app, ctx, size, |out| {
            let (track, handle) = bar(out, title, what);
            stands_out(handle.fill, track.fill, &format!("{what}, on the track"));
            let beside = pos2(track.rect.left() - 2.0, handle.rect.center().y);
            stands_out(
                handle.fill,
                ground_at(out, beside),
                &format!("{what}, on the dialog"),
            );
            handle.rect
        })
    }

    fn some_tracks(n: usize) -> impl Iterator<Item = Track> {
        (0..n).map(|i| Track::from_path(format!("/nonexistent/khz/{i}.mp3").into()))
    }

    /// A dialog's title and what opens it.
    type Opened = (&'static str, fn(&mut App));

    /// The six dialogs with a scroll area, each with more in it than a low window holds.
    fn scroll_dialogs() -> [Opened; 6] {
        [
            ("About kHz player", |a| a.open_about()),
            ("File info", |a| a.open_info(long_track())),
            ("Downloads", |a| {
                for i in 0..3 {
                    a.start_download(&format!("https://e/{i}"), false);
                }
                open_downloads(a);
            }),
            ("Jump to file", |a| {
                a.playlists[a.active].add(some_tracks(100));
                a.open_jump();
            }),
            ("Settings", |a| a.ui.modals.settings_open = true),
            ("Edit tags", open_tags),
        ]
    }

    /// Opens Settings at `section`.
    fn settings_section(section: crate::ui::settings::Section) -> impl Fn(&mut App) + 'static {
        move |app: &mut App| app.open_settings_at(section)
    }

    /// One dialog of `key_check_every_dialog_in_the_smallest_window`.
    struct SmallDialog {
        name: String,
        title: &'static str,
        /// The label of the last control: a button, or the hint under the buttons of "Jump to
        /// file".
        last: &'static str,
        scrolls: bool,
        /// The id of the dialog's area.
        modal: &'static str,
        /// Whether the padding around the last control follows the playlist text size.
        scaled_padding: bool,
        open: Box<dyn Fn(&mut App)>,
    }

    fn small_dialogs() -> Vec<SmallDialog> {
        use crate::app::{Confirm, PromptKind};
        use crate::ui::settings::Section;

        let mut dialogs = Vec::new();
        for (title, open) in scroll_dialogs() {
            if title == "Settings" {
                continue;
            }
            let last = if title == "Jump to file" {
                JUMP_HINT
            } else {
                "Close"
            };
            let modal = match title {
                "About kHz player" => "about",
                "File info" => "info",
                "Downloads" => "jobs",
                "Jump to file" => "jump",
                "Edit tags" => "tags",
                other => panic!("unknown dialog {other}"),
            };
            dialogs.push(SmallDialog {
                name: title.to_string(),
                title,
                last,
                scrolls: true,
                modal,
                scaled_padding: false,
                open: Box::new(open),
            });
        }
        for (label, section) in [
            ("Library", Section::Library),
            ("Playback", Section::Playback),
            ("Audio", Section::Audio),
            ("Appearance", Section::Appearance),
            ("Downloads", Section::Downloads),
        ] {
            dialogs.push(SmallDialog {
                name: format!("Settings, {label}"),
                title: "Settings",
                last: "Close",
                scrolls: true,
                modal: "settings",
                scaled_padding: false,
                open: Box::new(settings_section(section)),
            });
        }
        for (title, kind, scaled_padding) in [
            ("New playlist name", PromptKind::NewPlaylist, true),
            ("Download URL (yt-dlp)", PromptKind::Download, true),
            ("Save EQ preset as", PromptKind::SavePreset, false),
        ] {
            dialogs.push(SmallDialog {
                name: title.to_string(),
                title,
                last: "Cancel",
                scrolls: false,
                modal: "prompt",
                scaled_padding,
                open: Box::new(move |app: &mut App| app.open_prompt(kind.clone(), "")),
            });
        }
        for (kind, title) in [
            (Confirm::DeletePlaylist(0), "Delete playlist"),
            (Confirm::ClearPlaylist(0), "Clear playlist"),
        ] {
            for (name, scrolls) in [("Rock!".to_string(), false), ("word ".repeat(600), true)] {
                let len = name.chars().count();
                let played = name.clone();
                dialogs.push(SmallDialog {
                    name: format!("{title}, name of {len} characters"),
                    title,
                    last: title,
                    scrolls,
                    modal: "confirm",
                    scaled_padding: false,
                    open: Box::new(move |app: &mut App| {
                        app.playlists[0].name = played.clone();
                        app.playlists[0].add(some_tracks(3));
                        app.request_confirm(kind);
                    }),
                });
            }
        }
        dialogs
    }

    #[test]
    fn key_check_every_dialog_in_the_smallest_window() {
        let size = vec2(MAIN_W, MAIN_H);
        let window = Rect::from_min_size(Pos2::ZERO, size);
        for case in small_dialogs() {
            for zoom in [0.75, 1.0, 2.0] {
                let state = format!("{}, zoom {zoom}", case.name);
                let (mut app, _ports) = strip_app(false, false, "window-key-check-dl");
                app.update_cfg(|c| c.playlist_text_size = 24.0);
                let ctx = themed(&mut app, size, zoom);
                (case.open)(&mut app);
                let found = settle(&mut app, &ctx, size, vec![Event::PointerGone], SETTLED);

                let titles: Vec<Rect> = found
                    .iter()
                    .filter(|(t, _)| t == case.title)
                    .map(|(_, r)| *r)
                    .collect();
                if case.title == case.last {
                    assert!(
                        titles.len() >= 2,
                        "{state}: {:?} is painted {} time(s), not as title and button: {found:?}",
                        case.title,
                        titles.len()
                    );
                }
                let title = *titles
                    .first()
                    .unwrap_or_else(|| panic!("{state}: no title {:?}: {found:?}", case.title));
                assert!(window.contains_rect(title), "{state}: title at {title:?}");
                let pad = ctx.global_style().spacing.button_padding
                    * if case.scaled_padding {
                        app.cfg.playlist_text_size / crate::config::PLAYLIST_TEXT_DEFAULT
                    } else {
                        1.0
                    };
                let last = found
                    .iter()
                    .rfind(|(t, _)| t == case.last)
                    .unwrap_or_else(|| panic!("{state}: no {:?}: {found:?}", case.last))
                    .1;
                let button = last.expand2(pad);
                assert!(
                    window.contains_rect(button),
                    "{state}: {:?} at {button:?} is cut by {size:?}",
                    case.last
                );

                let frame_bars = |app: &mut App| {
                    with_output(app, &ctx, size, |out| {
                        bars(&leaf_shapes(out), 1)
                            .into_iter()
                            .map(|(track, handle)| (track.rect, handle.rect))
                            .collect::<Vec<_>>()
                    })
                };
                let before_bars = frame_bars(&mut app);
                let before = before_bars.last().copied();
                wheel_down(&mut app, &ctx, size);
                let after = frame_bars(&mut app).last().copied();
                if case.scrolls {
                    let (track, handle) =
                        after.unwrap_or_else(|| panic!("{state}: no bar after the wheel"));
                    assert!(
                        (handle.bottom() - track.bottom()).abs() <= 1.0,
                        "{state}: the handle stopped short: {handle:?}, {track:?}"
                    );
                    let (_, was) =
                        before.unwrap_or_else(|| panic!("{state}: no bar before the wheel"));
                    assert!(
                        (handle.min - was.min).length() > 0.5,
                        "{state}: the handle did not move: {was:?} then {handle:?}"
                    );
                } else if !before_bars.is_empty() {
                    // A bar of a panel under the dialog shows; none lies inside the dialog.
                    let area = ctx
                        .memory(|m| m.area_rect(Id::new(case.modal)))
                        .unwrap_or_else(|| panic!("{state}: no dialog area"));
                    let inside = before_bars
                        .iter()
                        .filter(|(track, handle)| {
                            area.intersects(*track) || area.intersects(*handle)
                        })
                        .count();
                    assert_eq!(
                        inside, 0,
                        "{state}: a bar lies inside the dialog {area:?}: {before_bars:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn dialog_scroll_bars_are_visible() {
        let size = vec2(MAIN_W, MAIN_H);
        for theme in crate::theme::Theme::test_palettes() {
            for (title, open) in scroll_dialogs() {
                let at = format!("{}, {title}", theme.name);
                let (mut app, _ports) = strip_app(false, false, "window-dialog-bars-dl");
                app.theme = theme.clone();
                let ctx = themed(&mut app, size, 1.0);
                open(&mut app);
                settle(&mut app, &ctx, size, vec![Event::PointerGone], 20);
                let handle = handle_stands_out(&mut app, &ctx, size, title, &at);

                let over = handle.center();
                let button = |pos, pressed| Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                };
                settle(&mut app, &ctx, size, vec![Event::PointerMoved(over)], 5);
                handle_stands_out(&mut app, &ctx, size, title, &format!("{at}, hovered"));
                settle(&mut app, &ctx, size, vec![button(over, true)], 3);
                handle_stands_out(&mut app, &ctx, size, title, &format!("{at}, pressed"));
                let to = over + vec2(0.0, 5.0);
                settle(&mut app, &ctx, size, vec![Event::PointerMoved(to)], 5);
                let dragged =
                    handle_stands_out(&mut app, &ctx, size, title, &format!("{at}, dragged"));
                assert!(
                    dragged.top() > handle.top(),
                    "{at}: {handle:?}, {dragged:?}"
                );
                settle(&mut app, &ctx, size, vec![button(to, false)], 2);
            }
        }
    }

    /// The texts of the dialog titled `title`.
    fn dialog_texts(found: Vec<(String, Rect)>, title: &str) -> Vec<(String, Rect)> {
        let from = found
            .iter()
            .rposition(|(t, _)| t == title)
            .unwrap_or_else(|| panic!("no dialog {title:?}: {found:?}"));
        found[from..].to_vec()
    }

    fn has_bar(app: &mut App, ctx: &egui::Context, size: Vec2, title: &str) -> bool {
        with_output(app, ctx, size, |out| {
            !bars(&dialog_shapes(out, title), 1).is_empty()
        })
    }

    #[test]
    fn dialog_scroll_bars_take_their_own_room() {
        let large = vec2(1000.0, 900.0);
        let low = vec2(MAIN_W, MAIN_H);
        let thin_rects = |out: &egui::FullOutput, title: &str| {
            dialog_shapes(out, title)
                .iter()
                .filter(|(s, _)| {
                    matches!(s, egui::Shape::Rect(r)
                        if r.fill != egui::Color32::TRANSPARENT
                            && (r.rect.width() - 6.0).abs() < 0.01)
                })
                .count()
        };

        // (a) Nothing to scroll: no bar.
        let fits: [Opened; 4] = [
            ("About kHz player", |a| a.open_about()),
            ("File info", |a| a.open_info(long_track())),
            ("Downloads", |a| {
                a.start_download("https://e/0", false);
                open_downloads(a);
            }),
            ("Jump to file", |a| {
                a.playlists[a.active].add(some_tracks(3));
                a.open_jump();
            }),
        ];
        for (title, open) in fits {
            let (mut app, _ports) = strip_app(false, false, "window-dialog-nobar-dl");
            let ctx = themed(&mut app, large, 1.0);
            open(&mut app);
            settle(&mut app, &ctx, large, vec![Event::PointerGone], 20);
            let n = with_output(&mut app, &ctx, large, |out| thin_rects(out, title));
            assert_eq!(n, 0, "{title}");
        }
        // A section of Settings has a bar only if there is something to scroll.
        for section in ["Library", "Playback", "Audio", "Appearance", "Downloads"] {
            let (mut app, _ports) = strip_app(false, false, "window-dialog-nobar-settings-dl");
            let ctx = themed(&mut app, large, 1.0);
            app.ui.modals.settings_open = true;
            let found = dialog_texts(settle(&mut app, &ctx, large, Vec::new(), 20), "Settings");
            click(&mut app, &ctx, large, rect_of(&found, section).center());
            let rest = dialog_texts(settle(&mut app, &ctx, large, Vec::new(), 20), "Settings");
            let bar = has_bar(&mut app, &ctx, large, "Settings");
            let scrolled = dialog_texts(wheel_down(&mut app, &ctx, large), "Settings");
            let places =
                |f: &[(String, Rect)]| f.iter().map(|(_, r)| r.min.round()).collect::<Vec<_>>();
            assert_eq!(bar, places(&rest) != places(&scrolled), "{section}");
        }

        // (b) With a bar, no text lies under it.
        for (title, open) in scroll_dialogs() {
            let (mut app, _ports) = strip_app(false, false, "window-dialog-under-dl");
            let ctx = themed(&mut app, low, 1.0);
            open(&mut app);
            settle(&mut app, &ctx, low, vec![Event::PointerGone], 20);
            with_output(&mut app, &ctx, low, |out| {
                let track = bar(out, title, title).0.rect;
                for (s, clip) in dialog_shapes(out, title) {
                    let egui::Shape::Text(t) = s else { continue };
                    let seen = t.visual_bounding_rect().intersect(clip);
                    assert!(
                        !seen.intersect(track).is_positive(),
                        "{title}: {:?} at {seen:?} under {track:?}",
                        t.galley.text()
                    );
                }
            });
        }

        // (c) The bar comes and goes while the dialog is open.
        let (mut app, _ports) = strip_app(false, false, "window-dialog-comes-dl");
        let ctx = themed(&mut app, large, 1.0);
        for i in 0..3 {
            app.start_download(&format!("https://e/{i}"), false);
        }
        open_downloads(&mut app);
        let texts_of = |app: &mut App, size: Vec2| {
            dialog_texts(settle(app, &ctx, size, Vec::new(), 1), "Downloads")
        };
        // The width of the body: that of its first horizontal line.
        let line = |app: &mut App, size: Vec2| {
            with_output(app, &ctx, size, |out| {
                dialog_shapes(out, "Downloads")
                    .iter()
                    .find_map(|(s, _)| match s {
                        egui::Shape::LineSegment { points, .. } if points[0].y == points[1].y => {
                            Some(points[1].x - points[0].x)
                        }
                        _ => None,
                    })
                    .expect("a separator")
            })
        };
        settle(&mut app, &ctx, large, vec![Event::PointerGone], 20);
        assert!(!has_bar(&mut app, &ctx, large, "Downloads"));
        let first = texts_of(&mut app, large);
        let wide = line(&mut app, large);

        settle(&mut app, &ctx, low, Vec::new(), 20);
        assert!(has_bar(&mut app, &ctx, low, "Downloads"));
        let a = texts_of(&mut app, low);
        let b = texts_of(&mut app, low);
        assert_eq!(a, b, "the bar's room flickers");

        settle(&mut app, &ctx, large, Vec::new(), 20);
        assert!(!has_bar(&mut app, &ctx, large, "Downloads"));
        assert_eq!(texts_of(&mut app, large), first);

        for i in 3..20 {
            app.start_download(&format!("https://e/{i}"), false);
        }
        settle(&mut app, &ctx, large, Vec::new(), 20);
        assert!(has_bar(&mut app, &ctx, large, "Downloads"));
        let narrow = line(&mut app, large);
        assert!((wide - narrow - 10.0).abs() < 0.01, "{wide} then {narrow}");
        let a = texts_of(&mut app, large);
        assert_eq!(a, texts_of(&mut app, large), "the bar's room flickers");
    }

    #[test]
    fn settings_scrolls_down_only_at_560() {
        let open = |size: Vec2, section: &str, dir: &str| {
            let (mut app, ports) = strip_app(false, false, dir);
            let ctx = themed(&mut app, size, 1.0);
            app.ui.modals.settings_open = true;
            let found = dialog_texts(settle(&mut app, &ctx, size, Vec::new(), 20), "Settings");
            click(&mut app, &ctx, size, rect_of(&found, section).center());
            settle(&mut app, &ctx, size, Vec::new(), 20);
            (app, ports, ctx)
        };
        for section in ["Library", "Playback", "Audio", "Appearance", "Downloads"] {
            for size in [vec2(MAIN_W, 400.0), vec2(MAIN_W, MAIN_H)] {
                let (mut app, _ports, ctx) = open(size, section, "window-settings-axis-dl");
                let across = with_output(&mut app, &ctx, size, |out| {
                    bars(&dialog_shapes(out, "Settings"), 0)
                });
                assert!(across.is_empty(), "{section}, {size:?}: {across:?}");
            }
        }

        // Narrower, it scrolls both ways and the end is reached.
        let size = vec2(280.0, MAIN_H);
        let (mut app, _ports, ctx) = open(size, "Appearance", "window-settings-both-dl");
        let both = |out: &egui::FullOutput| {
            let shapes = dialog_shapes(out, "Settings");
            (bars(&shapes, 0).len(), bars(&shapes, 1).len())
        };
        assert_eq!(with_output(&mut app, &ctx, size, both), (1, 1));
        let over = pos2(200.0, size.y / 2.0);
        texts(&mut app, &ctx, size, vec![Event::PointerMoved(over)]);
        let wheel = |delta| Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta,
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
        };
        let events = vec![wheel(vec2(0.0, -5000.0))];
        settle(&mut app, &ctx, size, events, 40);
        let events = vec![wheel(vec2(-5000.0, 0.0))];
        let found = dialog_texts(settle(&mut app, &ctx, size, events, 40), "Settings");
        let last = rect_of(
            &found,
            "Empty = automatic Nerd Font. Applies after restart.",
        );
        let close = rect_of(&found, "Close");
        assert!(last.bottom() <= close.top(), "{last:?} under {close:?}");
        assert!(
            Rect::from_min_size(Pos2::ZERO, size).contains_rect(close),
            "{close:?}"
        );
        with_output(&mut app, &ctx, size, |out| {
            let shapes = dialog_shapes(out, "Settings");
            let (across, down) = (bars(&shapes, 0), bars(&shapes, 1));
            let (h_track, h_handle) = &across[0];
            let (v_track, v_handle) = &down[0];
            assert!((h_handle.rect.right() - h_track.rect.right()).abs() < 1.0);
            assert!((v_handle.rect.bottom() - v_track.rect.bottom()).abs() < 1.0);
            assert!(last.right() <= v_track.rect.left(), "{last:?}, {v_track:?}");
        });

        // The bar of About is inside the window at every zoom.
        let size = vec2(MAIN_W, MAIN_H);
        for zoom in [0.75, 2.0] {
            let (mut app, _ports) = strip_app(false, false, "window-about-bar-dl");
            let ctx = themed(&mut app, size, zoom);
            app.open_about();
            settle(&mut app, &ctx, size, vec![Event::PointerGone], 20);
            let at = format!("zoom {zoom}");
            handle_stands_out(&mut app, &ctx, size, "About kHz player", &at);
            let track = with_output(&mut app, &ctx, size, |out| {
                bar(out, "About kHz player", &at).0.rect
            });
            let window = Rect::from_min_size(Pos2::ZERO, size);
            assert!(window.contains_rect(track), "{at}: {track:?}");
        }
    }

    /// A smallest window of `controls_stay_inside_the_smallest_window`, at text sizes up to 15.
    #[derive(Debug, Clone, Copy)]
    struct SmallWindow {
        w: f32,
        h: f32,
        eq: bool,
        playlist: bool,
        library: bool,
    }

    impl SmallWindow {
        fn size(self, text_size: f32) -> Vec2 {
            let more = super::playlist_panel::min_height(text_size) - PLAYLIST_MIN_H;
            vec2(self.w, self.h + if self.playlist { more } else { 0.0 })
        }

        /// What the library, here always at its least width, leaves the panels.
        fn main_w(self) -> f32 {
            self.w - if self.library { 260.0 } else { 0.0 }
        }

        fn app(self, dir: &str, text_size: f32) -> (App, crate::app::TestPorts) {
            let (mut app, ports) = strip_app(self.library, true, dir);
            app.update_cfg(|c| {
                c.show_eq = self.eq;
                c.show_playlist = self.playlist;
                c.playlist_text_size = text_size;
                // The library is empty: with a folder, the longer hint and its two buttons.
                c.library_roots = vec!["/nonexistent/khz-music".into()];
            });
            (app, ports)
        }
    }

    fn small_windows() -> [SmallWindow; 7] {
        let window = |w, h, eq, playlist, library| SmallWindow {
            w,
            h,
            eq,
            playlist,
            library,
        };
        [
            window(MAIN_W, MAIN_H, false, false, false),
            window(MAIN_W, MAIN_H, false, false, true),
            window(MAIN_W, 406.0, true, false, false),
            window(MAIN_W, 406.0, false, true, false),
            window(MAIN_W, 606.0, true, true, false),
            window(820.0, 606.0, true, true, true),
            // Narrower than the equalizer is drawn for: a tiled window.
            window(400.0, 406.0, true, false, false),
        ]
    }

    /// The box of the control that shows the text at `text`: the smallest painted rectangle of a
    /// control's size around it, or the text alone for a bare label.
    fn box_of(rects: &[Rect], text: Rect) -> Rect {
        rects
            .iter()
            .filter(|r| r.contains_rect(text) && r.height() <= 40.0 && r.width() <= 160.0)
            .min_by(|a, b| a.area().total_cmp(&b.area()))
            .map_or(text, |r| *r)
    }

    /// The smallest rectangle around all of `boxes`.
    fn around(boxes: impl IntoIterator<Item = Rect>) -> Rect {
        let all = boxes.into_iter().fold(Rect::NOTHING, Rect::union);
        assert!(all.is_positive(), "nothing to compare");
        all
    }

    /// Every control of the shown panels is inside its panel, and the panels' rows follow each
    /// other.
    fn check_panels(
        app: &mut App,
        ctx: &egui::Context,
        window: SmallWindow,
        size: Vec2,
        state: &str,
    ) {
        settle(app, ctx, size, Vec::new(), 5);
        let out = output(app, ctx, size);
        let found = painted_texts(&out);
        let rects = painted_rects(&out);
        out.drop_without_applying_deltas();

        let main_w = window.main_w();
        if window.library {
            assert_eq!(library_width(ctx), size.x - main_w, "{state}");
        }
        let bounds = Rect::from_min_size(Pos2::ZERO, size);
        let main = Rect::from_min_size(Pos2::ZERO, vec2(main_w, MAIN_H));
        // The boxes of the controls `names` of `panel`, each painted `times` times in the window.
        let controls = |panel: Rect, names: &[&str], times: usize| -> Vec<Rect> {
            let mut boxes = Vec::new();
            for name in names {
                let shown: Vec<_> = found.iter().filter(|(t, _)| t == name).collect();
                assert_eq!(shown.len(), times, "{name:?} at {state}: {found:?}");
                for (_, r) in shown {
                    let b = box_of(&rects, *r);
                    assert!(
                        bounds.contains_rect(b) && panel.contains_rect(b),
                        "{name:?} at {b:?} leaves {panel:?}, {state}"
                    );
                    boxes.push(b);
                }
            }
            boxes
        };

        let icons = icons(app.nerd_font);
        let transport_icons = [icons.prev, icons.play, icons.pause, icons.next, icons.eject];
        let mut transport = controls(main, &transport_icons, 1);
        // The stop glyph also shows the state, in the corner of the time readout.
        let stops = controls(main, &[icons.stop], 2);
        transport.extend(stops.into_iter().max_by(|a, b| a.top().total_cmp(&b.top())));
        // Words from 400 points up; in the narrowest panel symbols above the volume row.
        let words = main_w >= 400.0;
        let (shuffle, repeat) = if words {
            (
                format!("{} SHUF", icons.shuffle),
                format!("{} REP", icons.repeat),
            )
        } else {
            (icons.shuffle.to_owned(), icons.repeat.to_owned())
        };
        let toggles = controls(main, &[&shuffle, &repeat], 1);
        let mut strip = Vec::new();
        if words {
            transport.extend(toggles);
        } else {
            strip = toggles;
        }

        // A bar is its groove, six points high, with a knob of fourteen on it.
        let mut grooves: Vec<Rect> = rects
            .iter()
            .filter(|r| (r.height() - 6.0).abs() <= 0.5 && r.width() > 20.0)
            .filter(|r| r.center().x < main_w && r.center().y < MAIN_H)
            .map(|r| Rect::from_center_size(r.center(), vec2(r.width(), 14.0)))
            .collect();
        // Each is painted twice: the fill and the stroke.
        grooves.dedup();
        for bar in &grooves {
            assert!(main.contains_rect(*bar), "a bar at {bar:?}, {state}");
        }
        let (seek, sliders): (Vec<Rect>, Vec<Rect>) =
            grooves.into_iter().partition(|r| r.width() > main_w - 40.0);
        assert_eq!((seek.len(), sliders.len()), (1, 2), "bars at {state}");

        let readout = controls(main, &[" --- kbps", "-- kHz", "stereo"], 1);
        let mut volume = controls(main, &["VOL", "EQ", "PL", "LIB"], 1);
        volume.extend(sliders);
        for toggle in strip {
            let top = around(volume.clone()).top();
            assert!(toggle.bottom() <= top, "{toggle:?} below {top}, {state}");
        }
        let rows = [around(readout), around(volume), seek[0], around(transport)];
        for pair in rows.windows(2) {
            assert!(
                pair[0].bottom() <= pair[1].top(),
                "main rows {:?} and {:?} overlap, {state}",
                pair[0],
                pair[1]
            );
        }

        let mut top = MAIN_H;
        if window.eq {
            let eq = Rect::from_min_size(pos2(0.0, top), vec2(main_w, EQ_H));
            top += EQ_H;
            let header = ["ON", "AUTO", "Reset", "Save…", "Delete"];
            let header = around(controls(eq, &header, 1));
            let mut bands = vec!["PRE"];
            bands.extend(crate::audio::dsp::BAND_LABELS);
            controls(eq, &bands, 1);
            let body = around(controls(eq, &["+12", "0", "-12"], 1));
            assert!(
                header.bottom() <= body.top(),
                "header {header:?}, body {body:?}, {state}"
            );
        }
        if window.playlist {
            let playlist = Rect::from_min_max(pos2(0.0, top), pos2(main_w, size.y));
            let row = [&app.playlists[0].name, "+", icons.search];
            let tabs = around(controls(playlist, &row, 1));
            let menus = ["ADD", "REM", "SEL", "MISC", "LIST"];
            let mut footer = controls(playlist, &menus, 1);
            // The list's background: painted before its rows, from margin to margin.
            let list = rects
                .iter()
                .find(|r| {
                    r.top() > playlist.top() + 1.0
                        && r.height() >= 30.0
                        && (r.left() - 9.0).abs() <= 0.5
                        && (r.right() - (main_w - 9.0)).abs() <= 0.5
                })
                .expect("the list");
            // The title strip has a download label of its own.
            let info: Vec<Rect> = found
                .iter()
                .filter(|(t, r)| (t.contains("tracks") || t == "DL 1") && r.top() > top)
                .map(|(_, r)| *r)
                .collect();
            assert_eq!(info.len(), 2, "totals and label at {state}: {found:?}");
            for r in &info {
                assert!(playlist.contains_rect(*r), "footer text at {r:?}, {state}");
            }
            footer.extend(info);
            let footer = around(footer);
            assert!(
                tabs.bottom() <= list.top() && list.bottom() <= footer.top(),
                "tabs {tabs:?}, list {list:?}, footer {footer:?}, {state}"
            );
        }
        if window.library {
            let library = Rect::from_min_max(pos2(main_w, 0.0), size.to_pos2());
            // The header's Rescan and the empty library's, one under the other.
            controls(library, &["Rescan"], 2);
            controls(library, &["Music folders…"], 1);
        }
    }

    #[test]
    fn controls_stay_inside_the_smallest_window() {
        for window in small_windows() {
            for zoom in [0.75, 1.0, 2.0] {
                let text_sizes: &[f32] = if window.main_w() == MAIN_W {
                    &[9.0, 12.0, 24.0]
                } else {
                    &[9.0, 12.0]
                };
                for &text_size in text_sizes {
                    for tracks in [0, 2000] {
                        let state =
                            format!("{window:?}, zoom {zoom}, text {text_size}, {tracks} tracks");
                        let size = window.size(text_size);
                        let (mut app, _ports) = window.app("window-smallest-dl", text_size);
                        app.playlists[app.active].add((0..tracks).map(|i| Track {
                            title: Some(format!("{i} {}", "long title ".repeat(20))),
                            ..Track::from_path(format!("/nonexistent/khz/{i}.mp3").into())
                        }));
                        let ctx = themed(&mut app, size, zoom);
                        check_panels(&mut app, &ctx, window, size, &state);
                    }
                }

                for case in dialog_cases() {
                    let state = format!("{} over {window:?}, zoom {zoom}", case.title);
                    let size = window.size(case.text_size);
                    let (mut app, _ports) = window.app("window-smallest-dl", case.text_size);
                    let ctx = themed(&mut app, size, zoom);
                    (case.open)(&mut app);
                    let found = settle(&mut app, &ctx, size, Vec::new(), 5);
                    check_dialog(&ctx, size, &case, &found, &state);
                }
            }
        }
    }

    /// The text shapes of the Jump dialog that read `text`, each with its clip rect.
    fn galleys(
        app: &mut App,
        ctx: &egui::Context,
        size: Vec2,
        text: &str,
    ) -> Vec<(egui::epaint::TextShape, Rect)> {
        with_output(app, ctx, size, |out| {
            dialog_shapes(out, "Jump to file")
                .into_iter()
                .filter_map(|(s, clip)| match s {
                    egui::Shape::Text(t) if t.galley.text() == text => Some((t.clone(), clip)),
                    _ => None,
                })
                .collect()
        })
    }

    /// The only text shape that reads `text`: the rect of its glyphs, its clip rect and itself.
    #[track_caller]
    fn galley(
        app: &mut App,
        ctx: &egui::Context,
        size: Vec2,
        text: &str,
    ) -> (Rect, Rect, egui::epaint::TextShape) {
        let mut found = galleys(app, ctx, size, text);
        assert_eq!(found.len(), 1, "{text:?}");
        let (t, clip) = found.remove(0);
        (t.visual_bounding_rect(), clip, t)
    }

    fn ctrl_key(key: egui::Key) -> Event {
        Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::CTRL,
        }
    }

    #[test]
    fn jump_rows_span_the_list() {
        let size = vec2(1000.0, 900.0);
        let (mut app, _ports) = strip_app(false, false, "window-jump-rows-dl");
        let long = "Ж".repeat(200);
        let mut tracks: Vec<Track> = some_tracks(100).collect();
        tracks[1].title = Some(long.clone());
        tracks[2].title = Some("a\nb\tc".into());
        app.playlists[app.active].add(tracks);
        let ctx = themed(&mut app, size, 1.0);
        app.open_jump();
        settle(&mut app, &ctx, size, vec![Event::PointerGone], SETTLED);
        // Queued while the dialog is open.
        app.enqueue_row(1);
        settle(&mut app, &ctx, size, Vec::new(), SETTLED);

        let (first, clip, short) = galley(&mut app, &ctx, size, "1. 0");
        assert!(!short.galley.elided);
        let (title, ..) = galley(&mut app, &ctx, size, "Jump to file");
        let (track, fill) = with_output(&mut app, &ctx, size, |out| {
            let fill = leaf_shapes(out)
                .into_iter()
                .filter_map(|(s, _)| match s {
                    egui::Shape::Rect(r)
                        if r.fill != egui::Color32::TRANSPARENT
                            && r.rect.contains(first.center()) =>
                    {
                        Some(r.rect)
                    }
                    _ => None,
                })
                .next_back()
                .expect("the fill of the marked row");
            (bar(out, "Jump to file", "rows").0.rect, fill)
        });
        let gap = egui::style::ScrollStyle::solid().bar_inner_margin;
        assert!(
            (track.left() - gap - fill.right()).abs() <= 1.0,
            "{fill:?} and the bar {track:?}"
        );
        assert!((fill.left() - title.left()).abs() <= 1.0, "{fill:?}");

        let long_row = format!("2. {long}");
        let (row, _, cut) = galley(&mut app, &ctx, size, &long_row);
        assert!(cut.galley.elided);
        assert_eq!(cut.galley.rows.len(), 1);
        let (tag, ..) = galley(&mut app, &ctx, size, "[1]");
        assert!(row.right() <= tag.left(), "{row:?} and {tag:?}");
        assert!(clip.contains_rect(tag), "{tag:?} in {clip:?}");
        let padding = ctx.global_style().spacing.button_padding.x;
        assert!(
            (fill.right() - padding - tag.right()).abs() <= 2.0,
            "{tag:?} at the right edge of {fill:?}"
        );

        let (_, _, flat) = galley(&mut app, &ctx, size, "3. a b c");
        assert_eq!(flat.galley.rows.len(), 1);
        assert!(!flat.galley.elided);
        assert_eq!(flat.galley.size().y, short.galley.size().y);
        let (.., next) = galley(&mut app, &ctx, size, "4. 3");
        assert_eq!(flat.pos.y - cut.pos.y, next.pos.y - flat.pos.y);

        // The whole title shows on hover, once, and only for a cut one.
        let hover = |p: Pos2| vec![Event::PointerMoved(p)];
        // The playlist behind paints the same titles.
        let found = settle(&mut app, &ctx, size, hover(row.center()), 60);
        let found = dialog_texts(found, "Jump to file");
        let shown = found.iter().filter(|(t, _)| *t == long).count();
        assert_eq!(shown, 1, "{found:?}");
        settle(&mut app, &ctx, size, vec![Event::PointerGone], SETTLED);
        let found = settle(&mut app, &ctx, size, hover(first.center()), 60);
        let found = dialog_texts(found, "Jump to file");
        assert!(!has(&found, "0"), "{found:?}");
        assert!(!has(&found, &long), "{found:?}");
    }

    #[test]
    fn tooltips_fit_a_narrow_window() {
        let long = "a very long invented title ".repeat(5).trim().to_owned();
        let track = || {
            let mut t = Track::from_path("/m/a.mp3".into());
            t.title = Some(long.clone());
            t
        };
        // In turn: widened, the tooltip takes its usual width again.
        let (mut app, _ports) = strip_app(true, false, "window-narrow-tips-dl");
        app.update_cfg(|c| c.library_view = LibraryView::TrackList);
        app.library = vec![track()];
        app.playlists[app.active].add(vec![track()]);
        let ctx = themed(&mut app, vec2(1000.0, 706.0), 1.0);
        for (width, jump) in [
            (1000.0, false),
            (400.0, false),
            (400.0, true),
            (1000.0, true),
        ] {
            let size = vec2(width, 706.0);
            settle(&mut app, &ctx, size, vec![Event::PointerGone], SETTLED);
            if jump {
                app.open_jump();
                settle(&mut app, &ctx, size, Vec::new(), SETTLED);
            }
            let texts = |app: &mut App, events, frames| {
                let found = settle(app, &ctx, size, events, frames);
                if jump {
                    dialog_texts(found, "Jump to file")
                } else {
                    found
                }
            };
            let rows = texts(&mut app, Vec::new(), 1);
            // The library stands below or right of the playlist, so its row is the last.
            let row = rows.iter().rfind(|(t, _)| t.contains(&long));
            let at = row.unwrap_or_else(|| panic!("{width}, {jump}: {rows:?}")).1;
            let to = pos2(at.left() + 20.0, at.center().y);
            let found = texts(&mut app, vec![Event::PointerMoved(to)], 60);
            let tip = found
                .iter()
                .find(|(t, r)| t.contains(&long) && r.height() > 1.5 * at.height())
                .unwrap_or_else(|| panic!("{width}, {jump}: no tooltip in {found:?}"));
            assert!(
                tip.1.left() >= 0.0 && tip.1.right() <= width,
                "{width}, {jump}: {:?}",
                tip.1
            );
            assert_eq!(tip.1.width() > 400.0, width > 400.0, "{:?}", tip.1);
        }
    }

    #[test]
    fn jump_says_how_many_hits_are_hidden() {
        for size in [vec2(MAIN_W, MAIN_H), vec2(280.0, MAIN_H)] {
            let (mut app, _ports) = strip_app(false, false, "window-jump-count-dl");
            app.playlists[app.active].add(some_tracks(1340).enumerate().map(|(i, mut t)| {
                t.title = Some(if i < 200 {
                    format!("zz {i}")
                } else {
                    format!("{i}")
                });
                t
            }));
            let ctx = themed(&mut app, size, 1.0);
            app.open_jump();
            let area = || {
                ctx.memory(|m| m.area_rect(Id::new("jump")))
                    .expect("the dialog has an area")
            };

            settle(&mut app, &ctx, size, Vec::new(), SETTLED);
            let (all, _, text) = galley(&mut app, &ctx, size, "200 of 1340 shown");
            let color = text.galley.job.sections[0].format.color;
            assert_eq!(color, app.theme.text_dim);
            let (enqueue, ..) = galley(&mut app, &ctx, size, "Enqueue");
            assert!(enqueue.right() < all.left(), "{enqueue:?} and {all:?}");
            assert!(
                (enqueue.center().y - all.center().y).abs() <= 2.0,
                "{all:?}"
            );
            let with_count = area();
            assert!(with_count.contains_rect(all), "{all:?} in {with_count:?}");

            // Exactly as many hits as are shown.
            let typed = vec![Event::Text("zz".into())];
            let found = settle(&mut app, &ctx, size, typed, SETTLED);
            let found = dialog_texts(found, "Jump to file");
            assert!(has(&found, "1. zz 0"), "{found:?}");
            assert!(
                !found.iter().any(|(t, _)| t.contains(" shown")),
                "{found:?}"
            );
            assert_eq!(area().height(), with_count.height(), "{size:?}");

            let typed = vec![Event::Text("zzz".into())];
            let found = settle(&mut app, &ctx, size, typed, SETTLED);
            let found = dialog_texts(found, "Jump to file");
            assert!(
                !found.iter().any(|(t, _)| t.contains(" shown")),
                "{found:?}"
            );
        }
    }

    #[test]
    fn search_button_stays_beside_the_tabs() {
        let size = vec2(MAIN_W, 700.0);
        for lists in [1, 30] {
            let mut right = None;
            for text_size in [9.0, 12.0, 24.0] {
                let at = format!("{lists} lists, text {text_size}");
                let (mut app, _ports) = strip_app(false, false, "window-search-button-dl");
                app.playlists = (0..lists)
                    .map(|i| Playlist::new(format!("list {i:02}")))
                    .collect();
                app.active = 0;
                app.update_cfg(|c| c.playlist_text_size = text_size);
                let ctx = themed(&mut app, size, 1.0);
                settle(&mut app, &ctx, size, Vec::new(), SETTLED);
                let icon = icons(app.nerd_font).search;

                let out = output(&mut app, &ctx, size);
                let found = painted_texts(&out);
                let button = box_of(&painted_rects(&out), rect_of(&found, icon));
                let tab = box_of(&painted_rects(&out), rect_of(&found, "list 00"));
                let clips: Vec<Rect> = leaf_shapes(&out)
                    .into_iter()
                    .filter_map(|(s, clip)| match s {
                        egui::Shape::Text(t) if t.galley.text().starts_with("list ") => Some(clip),
                        _ => None,
                    })
                    .collect();
                out.drop_without_applying_deltas();

                assert!(!clips.is_empty(), "{at}");
                for clip in clips {
                    assert!(
                        clip.right() <= button.left(),
                        "{clip:?} under {button:?}, {at}"
                    );
                }
                assert!(button.right() <= size.x - 8.0, "{button:?}, {at}");
                let right = *right.get_or_insert(button.right());
                assert!((button.right() - right).abs() <= 0.5, "{button:?}, {at}");
                assert!(button.height() <= tab.height() + 0.5, "{button:?}, {at}");

                let hover = vec![Event::PointerMoved(button.center())];
                let found = settle(&mut app, &ctx, size, hover, 60);
                assert!(has(&found, "Jump to file (J)"), "{found:?}, {at}");

                assert!(app.ui.modals.jump.is_none(), "{at}");
                click(&mut app, &ctx, size, button.center());
                settle(&mut app, &ctx, size, vec![Event::Text("ab".into())], 2);
                let jump = app.ui.modals.jump.as_ref().expect("the dialog opened");
                assert_eq!(jump.query, "ab", "{at}");
            }
        }
        let ctx = egui::Context::default();
        let (app, _ports) = strip_app(false, false, "window-search-glyph-dl");
        app.theme.apply(&ctx);
        ctx.run_ui(Default::default(), |_| {})
            .drop_without_applying_deltas();
        let font = egui::FontId::monospace(12.0);
        assert!(ctx.fonts_mut(|f| f.has_glyphs(&font, icons(false).search)));
    }

    #[test]
    fn a_key_on_the_search_button_only_opens_jump() {
        let size = vec2(MAIN_W, 700.0);
        use egui::{Key, Modifiers};
        for (opener, modifiers) in [
            (Key::Enter, Modifiers::NONE),
            (Key::Enter, Modifiers::CTRL),
            (Key::Space, Modifiers::NONE),
        ] {
            let at = format!("{modifiers:?} {opener:?}");
            let press = |pressed| Event::Key {
                key: opener,
                physical_key: Some(opener),
                pressed,
                repeat: false,
                modifiers,
            };
            let (mut app, ports) = App::for_test(Config::default(), None);
            app.playlists[app.active].add(some_tracks(3));
            app.playlists[app.active].current = Some(2);
            let ctx = themed(&mut app, size, 1.0);
            settle(&mut app, &ctx, size, Vec::new(), SETTLED);
            let icon = icons(app.nerd_font).search;
            let (_, icon_at) = settle(&mut app, &ctx, size, Vec::new(), 1)
                .into_iter()
                .find(|(t, _)| t == icon)
                .expect("the search button is painted");
            let on_button = |ctx: &egui::Context| {
                ctx.memory(|m| m.focused())
                    .and_then(|id| ctx.read_response(id))
                    .is_some_and(|r| r.rect.contains(icon_at.center()))
            };
            for _ in 0..100 {
                if on_button(&ctx) {
                    break;
                }
                settle(
                    &mut app,
                    &ctx,
                    size,
                    vec![key(egui::Key::Tab, true, false)],
                    2,
                );
            }
            assert!(on_button(&ctx), "Tab reaches the button, {at}");
            while ports.commands.try_recv().is_ok() {}

            settle(&mut app, &ctx, size, vec![press(true)], 1);
            // Held until it repeats.
            let repeat = Event::Key {
                key: opener,
                physical_key: Some(opener),
                pressed: true,
                repeat: true,
                modifiers,
            };
            for _ in 0..5 {
                settle(&mut app, &ctx, size, vec![repeat.clone()], 1);
            }
            settle(&mut app, &ctx, size, vec![press(false)], 2);
            assert!(app.ui.modals.jump.is_some(), "the dialog is open, {at}");
            assert!(ports.commands.try_recv().is_err(), "{at}");
            assert_eq!(app.playlists[app.active].current, Some(2), "{at}");
            assert_eq!(app.playlists[app.active].queue_pos(0), None, "{at}");

            let enter = |pressed, modifiers| Event::Key {
                key: Key::Enter,
                physical_key: Some(Key::Enter),
                pressed,
                repeat: false,
                modifiers,
            };
            let queue = vec![enter(true, Modifiers::CTRL)];
            settle(&mut app, &ctx, size, queue, 2);
            assert_eq!(app.playlists[app.active].queue_pos(0), Some(0), "{at}");
            let release = vec![enter(false, Modifiers::CTRL)];
            settle(&mut app, &ctx, size, release, 1);

            let choose = vec![enter(true, Modifiers::NONE)];
            settle(&mut app, &ctx, size, choose, 2);
            assert!(app.ui.modals.jump.is_none(), "a later Enter chooses, {at}");
            assert_eq!(app.playlists[app.active].current, Some(0), "{at}");
        }
    }

    #[test]
    fn jump_hint_has_the_normal_size() {
        for size in [
            vec2(1000.0, 900.0),
            vec2(MAIN_W, MAIN_H),
            vec2(280.0, MAIN_H),
        ] {
            for zoom in [0.75, 1.0, 2.0] {
                let at = format!("{size:?}, zoom {zoom}");
                let (mut app, _ports) = strip_app(false, false, "window-jump-hint-dl");
                app.playlists[app.active].add(some_tracks(100));
                let ctx = themed(&mut app, size, zoom);
                app.open_jump();
                settle(&mut app, &ctx, size, Vec::new(), SETTLED);

                let (hint, _, text) = galley(&mut app, &ctx, size, JUMP_HINT);
                let body = egui::TextStyle::Body.resolve(&ctx.global_style());
                assert_eq!(text.galley.job.sections[0].format.font_id, body, "{at}");
                let window = Rect::from_min_size(Pos2::ZERO, size);
                let area = ctx
                    .memory(|m| m.area_rect(Id::new("jump")))
                    .expect("the dialog has an area");
                assert!(window.contains_rect(area), "{area:?}, {at}");
                let (enqueue, ..) = galley(&mut app, &ctx, size, "Enqueue");
                for r in [hint, enqueue] {
                    assert!(area.contains_rect(r), "{r:?} in {area:?}, {at}");
                }

                // The dialog is as high as with a small hint: the list gave up the rest.
                let room = super::dialog_frame::room(&ctx);
                let small = egui::TextStyle::Small.resolve(&ctx.global_style());
                let small_h = ctx.fonts_mut(|f| {
                    let wide = 480f32.min(room.x);
                    let galley = f.layout(JUMP_HINT.into(), small, egui::Color32::WHITE, wide);
                    galley.size().y
                });
                let (_, list, _) = galley(&mut app, &ctx, size, "1. 0");
                let taken = list.height() + text.galley.size().y;
                let before = room.y.min(360.0) + small_h;
                assert!((taken - before).abs() <= 1.0, "{taken} and {before}, {at}");
            }
        }
    }

    #[test]
    fn jump_keeps_the_marked_row_in_view() {
        let size = vec2(MAIN_W, MAIN_H);
        let (mut app, _ports) = strip_app(false, false, "window-jump-view-dl");
        let mut tracks: Vec<Track> = some_tracks(100).collect();
        for (i, t) in tracks.iter_mut().enumerate() {
            t.title = Some(format!("a{i}"));
        }
        app.playlists[app.active].add(tracks);
        let ctx = themed(&mut app, size, 1.0);
        app.open_jump();
        settle(&mut app, &ctx, size, Vec::new(), SETTLED);
        #[track_caller]
        fn in_view(app: &mut App, ctx: &egui::Context, size: Vec2, row: &str) {
            let (r, clip, _) = galley(app, ctx, size, row);
            assert!(clip.contains_rect(r), "{row:?} at {r:?} in {clip:?}");
        }

        let end = vec![ctrl_key(egui::Key::End)];
        settle(&mut app, &ctx, size, end, SETTLED);
        in_view(&mut app, &ctx, size, "100. a99");
        let up = vec![key(egui::Key::ArrowUp, true, false)];
        settle(&mut app, &ctx, size, up, SETTLED);
        in_view(&mut app, &ctx, size, "99. a98");

        let home = vec![ctrl_key(egui::Key::Home)];
        settle(&mut app, &ctx, size, home, SETTLED);
        in_view(&mut app, &ctx, size, "1. a0");
        let found = wheel_down(&mut app, &ctx, size);
        assert!(!has(&found, "1. a0"), "{found:?}");
        let at = rect_of(&found, "100. a99");
        let later = settle(&mut app, &ctx, size, Vec::new(), 3);
        assert_eq!(rect_of(&later, "100. a99"), at);

        let typed = vec![Event::Text("a".into())];
        settle(&mut app, &ctx, size, typed, SETTLED);
        in_view(&mut app, &ctx, size, "1. a0");

        let typed = vec![Event::Text("zzz".into())];
        settle(&mut app, &ctx, size, typed, 2);
        let enter = vec![key(egui::Key::Enter, true, false)];
        settle(&mut app, &ctx, size, enter, 2);
        let jump = app.ui.modals.jump.as_ref().expect("still open");
        assert_eq!(jump.query, "azzz");
        assert!(jump.hits.is_empty(), "{:?}", jump.hits);
    }

    #[test]
    fn jump_pages_by_the_visible_rows() {
        for mono in [None, Some(20.0)] {
            // Over one row pitch of heights, so the list ends at every place in a row.
            let mut gap_only = false;
            let pitch_max = 32.0;
            for extra in 0..32u8 {
                let size = vec2(MAIN_W, MAIN_H + f32::from(extra));
                let (mut app, _ports) = strip_app(false, false, "window-jump-page-dl");
                app.playlists[app.active].add(some_tracks(100));
                let ctx = themed(&mut app, size, 1.0);
                if let Some(points) = mono {
                    ctx.all_styles_mut(|s| {
                        let font = egui::FontId::monospace(points);
                        s.text_styles.insert(egui::TextStyle::Monospace, font);
                    });
                }
                app.open_jump();
                settle(&mut app, &ctx, size, Vec::new(), SETTLED);

                let out = output(&mut app, &ctx, size);
                let found = painted_texts(&out);
                // The marked row is the one with a ground, as high as every row.
                let text = rect_of(&found, "1. 0");
                let marked = painted_rects(&out)
                    .into_iter()
                    .filter(|r| r.contains_rect(text))
                    .min_by(|a, b| a.area().total_cmp(&b.area()))
                    .expect("the marked row is painted");
                assert!(
                    marked.height() < pitch_max,
                    "the row, not the list: {marked:?}"
                );
                out.drop_without_applying_deltas();
                let (first, clip, _) = galley(&mut app, &ctx, size, "1. 0");
                let (second, ..) = galley(&mut app, &ctx, size, "2. 1");
                let pitch = second.top() - first.top();
                assert!(pitch < pitch_max, "the heights cover a pitch: {pitch}");
                assert!(clip.height() < 360.0, "a low window: {clip:?}");
                let whole = found
                    .iter()
                    .filter(|(t, r)| {
                        let row = (1..=100).any(|n| *t == format!("{n}. {}", n - 1));
                        row && r.center().y + marked.height() / 2.0 <= clip.bottom() + 0.1
                    })
                    .count();
                gap_only |= whole > (clip.height() / pitch) as usize;

                let down = vec![key(egui::Key::PageDown, true, false)];
                settle(&mut app, &ctx, size, down, 2);
                let cursor = app.ui.modals.jump.as_ref().expect("still open").cursor;
                let want = crate::playlist::Move::Page(1).target(Some(0), 100, whole);
                let at = format!("{whole} rows of {pitch} in {clip:?}, {mono:?}");
                assert_eq!(Some(cursor), want, "{at}");
            }
            assert!(
                gap_only,
                "a height with a last row and no gap below it, {mono:?}"
            );
        }
    }

    #[test]
    fn about_link_reports_a_failure() {
        let size = vec2(1000.0, 900.0);
        let url = env!("CARGO_PKG_REPOSITORY");
        let (mut app, _ports) = strip_app(false, false, "window-about-link-dl");
        let ctx = themed(&mut app, size, 1.0);
        app.open_about();
        let found = settle(&mut app, &ctx, size, Vec::new(), 5);

        click(&mut app, &ctx, size, rect_of(&found, url).center());

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while app.ui.toasts.is_empty() {
            assert!(std::time::Instant::now() < deadline, "no message");
            std::thread::sleep(std::time::Duration::from_millis(10));
            app.handle_opener();
        }
        let toasts: Vec<&str> = app.ui.toasts.iter().map(|(m, ..)| m.as_str()).collect();
        assert!(
            matches!(toasts[..], [m] if m.starts_with(&format!("Cannot open {url}: "))),
            "{toasts:?}"
        );
        assert!(app.ui.modals.about_open);
    }

    /// The frame of the toast that reads `text`: the smallest stroked rect around it, cut to its
    /// clip rect, and its stroke colour.
    fn frame_of(out: &egui::FullOutput, text: &str) -> Option<(Rect, egui::Color32)> {
        let shapes = leaf_shapes(out);
        let at = shapes.iter().find_map(|(s, _)| match s {
            egui::Shape::Text(t) if t.galley.text() == text => Some(t.visual_bounding_rect()),
            _ => None,
        })?;
        shapes
            .iter()
            .filter_map(|(s, clip)| match s {
                egui::Shape::Rect(r) if r.stroke.width > 0.0 && r.rect.contains_rect(at) => {
                    Some((r, *clip))
                }
                _ => None,
            })
            .min_by(|a, b| a.0.rect.area().total_cmp(&b.0.rect.area()))
            .map(|(r, clip)| (r.rect.intersect(clip), r.stroke.color))
    }

    /// One more frame, as `texts` draws it, with the whole output.
    fn output(app: &mut App, ctx: &egui::Context, size: Vec2) -> egui::FullOutput {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            ..Default::default()
        };
        ctx.run_ui(input, |ui| show(app, ui))
    }

    /// The frames of those of `texts` that are painted, in the order of `texts`.
    fn frames_of(out: &egui::FullOutput, texts: &[String]) -> Vec<Option<Rect>> {
        texts
            .iter()
            .map(|t| frame_of(out, t).map(|(r, _)| r))
            .collect()
    }

    /// The frames of the messages `app` holds, once settled, oldest first.
    fn message_frames(app: &mut App, ctx: &egui::Context, size: Vec2) -> Vec<Option<Rect>> {
        let messages: Vec<String> = app.ui.toasts.iter().map(|t| t.0.clone()).collect();
        settle(app, ctx, size, Vec::new(), 20);
        let out = output(app, ctx, size);
        let frames = frames_of(&out, &messages);
        out.drop_without_applying_deltas();
        frames
    }

    #[test]
    fn toasts_sit_at_the_bottom() {
        const FAILURE: &str = "Cannot save";
        const NOTICE: &str = "Saved list";
        let top = main_panel::TITLE_H + 8.0;
        let large = SmallWindow {
            w: 980.0,
            h: 736.0,
            eq: true,
            playlist: true,
            library: true,
        };
        for window in small_windows().into_iter().chain([large]) {
            for zoom in [0.75, 1.0, 2.0] {
                let size = window.size(12.0);
                let (mut app, _ports) = window.app("window-toasts-dl", 12.0);
                let ctx = themed(&mut app, size, zoom);
                app.toast(FAILURE);
                app.notice(NOTICE);
                settle(&mut app, &ctx, size, Vec::new(), 20);
                let out = output(&mut app, &ctx, size);
                let state = format!("{window:?}, zoom {zoom}");
                let corner =
                    Rect::from_min_max(Pos2::ZERO + size - vec2(12.0, 12.0), Pos2::ZERO + size);
                let [older, newest] =
                    [(FAILURE, app.theme.warn), (NOTICE, app.theme.frame)].map(|(text, color)| {
                        let (r, stroke) = frame_of(&out, text).expect(text);
                        assert_eq!(stroke, color, "{state}: {text}");
                        assert!(
                            (r.right() - (size.x - 12.0)).abs() <= 1.0
                                && r.top() >= top
                                && r.left() >= 8.0
                                && r.height() <= 19.0,
                            "{state}: {text} at {r:?}"
                        );
                        assert!(!r.intersect(corner).is_positive(), "{state}: {r:?}");
                        r
                    });
                assert!(
                    (newest.bottom() - (size.y - 8.0)).abs() <= 1.0,
                    "{state}: {newest:?}"
                );
                assert!(
                    older.bottom() <= newest.top(),
                    "{state}: {older:?} {newest:?}"
                );
                let found = painted_texts(&out);
                assert!(has(&found, "x") && has(&found, "_"), "{state}: {found:?}");
                out.drop_without_applying_deltas();
            }
        }

        let small = vec2(MAIN_W, MAIN_H);
        let new_app = || {
            let (mut app, ports) = App::for_test(Config::default(), None);
            let ctx = themed(&mut app, small, 1.0);
            (app, ports, ctx)
        };

        // No message, no area.
        let (mut app, _ports, ctx) = new_app();
        settle(&mut app, &ctx, small, Vec::new(), 3);
        assert_eq!(ctx.memory(|m| m.area_rect(Id::new("toasts"))), None);

        // Two one-line messages leave the title, the time, the volume and the seek bar free.
        app.download_failed(0, "Network is unreachable");
        app.notice("Saved list");
        let frames = message_frames(&mut app, &ctx, small);
        for r in &frames {
            let r = r.expect("painted");
            assert!(r.top() >= 159.0 && r.height() <= 19.0, "{r:?}");
        }

        let (mut app, _ports, ctx) = new_app();
        for i in 0..6 {
            app.notice(format!("message {i}"));
        }
        let frames = message_frames(&mut app, &ctx, small);
        assert_eq!(frames[..2], [None, None]);
        let shown: Vec<Rect> = frames[2..].iter().map(|r| r.expect("painted")).collect();
        assert!(
            shown.windows(2).all(|w| w[0].bottom() <= w[1].top()),
            "{shown:?}"
        );

        // Too tall together: the newest that fit, none of the older ones.
        let (mut app, _ports, ctx) = new_app();
        for i in 0..4 {
            app.toast(format!("{i} {}", "word ".repeat(60)));
        }
        let frames = message_frames(&mut app, &ctx, small);
        let left_out = frames.iter().take_while(|r| r.is_none()).count();
        assert!((1..4).contains(&left_out), "{frames:?}");
        for r in &frames[left_out..] {
            let r = r.expect("no gap among the shown");
            assert!(
                r.top() >= top && r.left() >= 8.0 && r.right() <= small.x - 11.0,
                "{r:?}"
            );
        }

        // The newest alone is too tall.
        let narrow = vec2(240.0, MAIN_H);
        let long = "word ".repeat(600);
        let (mut app, _ports, ctx) = new_app();
        app.toast("older");
        app.toast(long.clone());
        settle(&mut app, &ctx, narrow, Vec::new(), 20);
        let out = output(&mut app, &ctx, narrow);
        let (r, _) = frame_of(&out, &long).expect("painted");
        assert!(r.top() >= top && r.bottom() <= MAIN_H - 7.0, "{r:?}");
        assert_eq!(frame_of(&out, "older"), None);
        let last_char = leaf_shapes(&out).iter().find_map(|(s, _)| match s {
            egui::Shape::Text(t) if t.galley.text() == long => {
                t.galley.rows.last()?.glyphs.last().map(|g| g.chr)
            }
            _ => None,
        });
        assert_eq!(last_char, Some('…'));
        out.drop_without_applying_deltas();

        // A minimised window has no room.
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::ZERO)),
            ..Default::default()
        };
        ctx.run_ui(input, |ui| {
            toasts(&app, ui.ctx());
        })
        .drop_without_applying_deltas();
    }

    #[test]
    fn details_opens_downloads() {
        let size = vec2(MAIN_W, MAIN_H);
        let (mut app, _ports) = App::for_test(Config::default(), None);
        let ctx = themed(&mut app, size, 1.0);
        let buttons = |found: &[(String, Rect)]| -> Vec<Rect> {
            found
                .iter()
                .filter(|(t, _)| t == "Details")
                .map(|(_, r)| *r)
                .collect()
        };
        app.toast("Cannot save");
        app.notice("Saved list");
        let found = settle(&mut app, &ctx, size, Vec::new(), 20);
        assert_eq!(buttons(&found), []);

        app.ui.toasts.clear();
        app.download_failed(0, "HTTP Error 502");
        let found = settle(&mut app, &ctx, size, Vec::new(), 20);
        assert_eq!(buttons(&found).len(), 1);
        // The button lies on its message and is painted over it.
        let out = output(&mut app, &ctx, size);
        let message = "Download failed: the server did not answer";
        let (frame, _) = frame_of(&out, message).expect("painted");
        assert!(frame.contains_rect(buttons(&found)[0]), "{frame:?}");
        let shapes = leaf_shapes(&out);
        let under = shapes.iter().position(
            |(s, _)| matches!(s, egui::Shape::Rect(r) if r.rect == frame && r.stroke.width > 0.0),
        );
        let over = shapes
            .iter()
            .position(|(s, _)| matches!(s, egui::Shape::Text(t) if t.galley.text() == "Details"));
        assert!(under.is_some() && under < over, "{under:?} {over:?}");
        out.drop_without_applying_deltas();
        click(&mut app, &ctx, size, buttons(&found)[0].center());
        assert!(app.ui.modals.jobs_open);

        app.ui.modals.jobs_open = false;
        app.download_failed(0, "Unsupported URL: x");
        for moved in [false, true] {
            if moved {
                app.notice("Saved list");
            }
            for k in 0..2 {
                let found = settle(&mut app, &ctx, size, Vec::new(), 20);
                assert_eq!(buttons(&found).len(), 2, "moved {moved}: {found:?}");
                click(&mut app, &ctx, size, buttons(&found)[k].center());
                assert!(app.ui.modals.jobs_open, "button {k}, moved {moved}");
                app.ui.modals.jobs_open = false;
            }
        }
    }

    #[test]
    fn too_small_notice_wraps_in_a_narrow_window() {
        let size = vec2(240.0, 270.0);
        let (mut app, _ports) = App::for_test(Config::default(), None);
        let ctx = themed(&mut app, size, 1.0);
        app.notice(crate::app::TOO_SMALL);
        settle(&mut app, &ctx, size, Vec::new(), 20);
        let out = output(&mut app, &ctx, size);
        let (r, _) = frame_of(&out, crate::app::TOO_SMALL).expect("the notice is painted");
        out.drop_without_applying_deltas();
        let window = Rect::from_min_size(Pos2::ZERO, size);
        assert!(window.contains_rect(r), "{r:?}");
        assert!(r.height() > 20.0, "one line, cut: {r:?}");
    }

    #[test]
    fn toasts_let_clicks_through() {
        let size = vec2(MAIN_W, MAIN_H);
        let (mut app, _ports) = App::for_test(Config::default(), None);
        let ctx = themed(&mut app, size, 1.0);
        let found = settle(&mut app, &ctx, size, Vec::new(), 3);
        let shuffle = rect_of(&found, &format!("{} SHUF", icons(false).shuffle)).center();
        let long = "Saved the playlist to the music folder as an M3U file. ".repeat(3);
        app.notice(long.clone());
        settle(&mut app, &ctx, size, Vec::new(), 20);
        let out = output(&mut app, &ctx, size);
        let (r, _) = frame_of(&out, &long).expect("the message is painted");
        out.drop_without_applying_deltas();
        assert!(r.contains(shuffle), "{shuffle:?} is not under {r:?}");
        let before = app.cfg.shuffle;
        click(&mut app, &ctx, size, shuffle);
        assert_ne!(app.cfg.shuffle, before);
    }

    /// Puts `messages`, oldest first, into the list, each with a time of its own.
    fn push_messages(app: &mut App, messages: &[(String, Severity)]) {
        let now = std::time::Instant::now();
        app.ui.toasts = messages
            .iter()
            .zip((0..messages.len() as u64).rev())
            .map(|((text, severity), age)| {
                let at = now - std::time::Duration::from_millis(age);
                (text.clone(), at, *severity)
            })
            .collect();
    }

    /// Four messages of one line each, the newest of `severity` and reaching left of x 44, over
    /// the transport of the smallest window. The play, pause and stop buttons are under it.
    fn messages_over_the_transport(zoom: f32, severity: Severity) -> Vec<(String, Severity)> {
        let (mut app, _ports, ctx, size) = transport_app(zoom, crate::audio::PlayerState::Playing);
        let found = settle(&mut app, &ctx, size, Vec::new(), 3);
        let buttons = transport_buttons(&found);
        for n in 40..200 {
            let newest = "n".repeat(n);
            let messages: Vec<(String, Severity)> = ["first", "second", "third", newest.as_str()]
                .into_iter()
                .map(|t| (t.to_owned(), severity))
                .collect();
            push_messages(&mut app, &messages);
            let frames = message_frames(&mut app, &ctx, size);
            let newest = frames[3].expect("the newest is painted");
            assert!(newest.height() <= 19.0, "more than a line: {newest:?}");
            if newest.left() < 44.0 {
                assert!(frames.iter().all(Option::is_some), "{frames:?}");
                for at in buttons {
                    assert!(newest.contains(at), "{at:?} is not under {newest:?}");
                }
                return messages;
            }
        }
        panic!("no message reaches the play button");
    }

    /// The smallest window with the player alone, in `state` on a track of 200 s.
    fn transport_app(
        zoom: f32,
        state: crate::audio::PlayerState,
    ) -> (App, crate::app::TestPorts, egui::Context, Vec2) {
        let (mut app, ports, _, size) = playing_200s();
        app.update_cfg(|c| {
            c.show_eq = false;
            c.show_playlist = false;
        });
        app.playlists[app.active].add(some_tracks(3));
        app.state = state;
        let ctx = themed(&mut app, size, zoom);
        (app, ports, ctx, size)
    }

    /// The centres of play, pause and stop. The state glyph of the time readout is higher up.
    fn transport_buttons(found: &[(String, Rect)]) -> [Pos2; 3] {
        let icons = icons(false);
        [icons.play, icons.pause, icons.stop].map(|glyph| {
            found
                .iter()
                .filter(|(t, _)| t == glyph)
                .max_by(|a, b| a.1.top().total_cmp(&b.1.top()))
                .expect("the button is painted")
                .1
                .center()
        })
    }

    /// The commands sent to the engine since the last call. The announced next track is left
    /// out: under shuffle it is a random one.
    fn sent(ports: &crate::app::TestPorts) -> Vec<String> {
        ports
            .commands
            .try_iter()
            .filter(|c| !matches!(c, crate::audio::Command::PrefetchNext(_)))
            .map(|c| format!("{c:?}"))
            .collect()
    }

    #[test]
    fn key_check_messages_let_the_transport_work() {
        use crate::audio::PlayerState::{Paused, Playing};
        for zoom in [0.75, 1.0, 2.0] {
            for severity in [Severity::Notice, Severity::DownloadFailed(0)] {
                let messages = messages_over_the_transport(zoom, severity);
                for (button, state) in [Paused, Playing, Playing].into_iter().enumerate() {
                    // What the clicks send and leave behind, with `messages` over the button or
                    // without any. `early`: one click as soon as egui can hit the messages. A new
                    // area takes no pointer in its first frame, and a click is hit-tested against
                    // the frame before it, so two frames go first.
                    let run = |messages: &[(String, Severity)], early: bool| {
                        let (mut app, ports, ctx, size) = transport_app(zoom, state);
                        let found = settle(&mut app, &ctx, size, Vec::new(), 3);
                        let at = transport_buttons(&found)[button];
                        sent(&ports);
                        push_messages(&mut app, messages);
                        if early {
                            settle(&mut app, &ctx, size, Vec::new(), 2);
                            let press = |pressed| Event::PointerButton {
                                pos: at,
                                button: PointerButton::Primary,
                                pressed,
                                modifiers: egui::Modifiers::NONE,
                            };
                            let events = vec![Event::PointerMoved(at), press(true), press(false)];
                            settle(&mut app, &ctx, size, events, 5);
                        } else {
                            settle(&mut app, &ctx, size, Vec::new(), 20);
                            click(&mut app, &ctx, size, at);
                            click(&mut app, &ctx, size, at);
                        }
                        assert!(!app.ui.modals.jobs_open);
                        (sent(&ports), app.state)
                    };
                    for early in [false, true] {
                        let case =
                            format!("zoom {zoom}, {severity:?}, button {button}, early {early}");
                        let bare = run(&[], early);
                        assert!(!bare.0.is_empty(), "{case}: the click sends nothing");
                        assert_eq!(run(&messages, early), bare, "{case}");
                    }
                }
            }
        }
    }

    /// Four messages about failed downloads.
    fn four_failures() -> Vec<(String, Severity)> {
        let text = "Download failed: the server did not answer";
        vec![(text.to_owned(), Severity::DownloadFailed(0)); 4]
    }

    /// A window of `small_windows` that plays a track of its playlist, settled.
    fn playing_window(
        window: SmallWindow,
        zoom: f32,
    ) -> (App, crate::app::TestPorts, egui::Context, Vec2) {
        let size = window.size(12.0);
        let (mut app, ports) = window.app("window-details-click-dl", 12.0);
        app.update_cfg(|c| c.video.enabled = false);
        app.playlists[app.active].add(some_tracks(40));
        // An artist per track: the rows of the library tree fill its height.
        app.library = (0..100)
            .map(|i| crate::library::Track {
                path: format!("/nonexistent/khz/{i}.flac").into(),
                artist: Some(format!("Artist {i:03}")),
                ..Default::default()
            })
            .collect();
        app.now = Some(crate::audio::TrackInfo {
            path: "/nonexistent/khz/a.flac".into(),
            sample_rate: Some(48_000),
            channels: Some(2),
            duration: Some(std::time::Duration::from_secs(200)),
            kbps: None,
            codec: String::new(),
        });
        app.state = crate::audio::PlayerState::Playing;
        let ctx = themed(&mut app, size, zoom);
        settle(&mut app, &ctx, size, Vec::new(), 5);
        sent(&ports);
        (app, ports, ctx, size)
    }

    /// The boxes of the painted "Details" buttons, the highest first.
    fn details_boxes(app: &mut App, ctx: &egui::Context, size: Vec2) -> Vec<Rect> {
        let out = output(app, ctx, size);
        let rects = painted_rects(&out);
        let mut boxes: Vec<Rect> = painted_texts(&out)
            .into_iter()
            .filter(|(t, _)| t == "Details")
            .map(|(_, text)| {
                let b = box_of(&rects, text);
                assert!(
                    b.width() > text.width() && b.width() < 80.0 && b.height() <= 19.0,
                    "not the button: {b:?} around {text:?}"
                );
                b
            })
            .collect();
        out.drop_without_applying_deltas();
        boxes.sort_by(|a, b| a.top().total_cmp(&b.top()));
        boxes
    }

    /// What a stray click or drag could have changed, the engine commands since the last call
    /// included.
    fn untouched(app: &mut App, ports: &crate::app::TestPorts, ctx: &egui::Context) -> String {
        // The lines of the library tree tell which groups are expanded.
        let lines = app.ui.library_cache.lines(false).to_vec();
        let playlist = &app.playlists[app.active];
        format!(
            "{:?} {:?} {:?} {:?} {:?} {:?} {:?} {lines:?} {} {} {} {}",
            sent(ports),
            app.cfg,
            playlist.current,
            playlist.selected,
            app.ui.library_cache.sel,
            app.state,
            app.ui.seek_drag,
            app.ui.toasts.len(),
            app.ui.modals.about_open,
            app.ui.modals.settings_open,
            egui::Popup::is_any_open(ctx),
        )
    }

    /// Ten failed downloads in the lowest window, with a message each. The rows are taller than
    /// the list and their reasons wrap anew when the scroll bar takes its room.
    fn ten_failures(zoom: f32, dir: &str) -> (App, crate::app::TestPorts, egui::Context, Vec2) {
        let size = vec2(MAIN_W, MAIN_H);
        let (mut app, ports) = strip_app(false, false, dir);
        for i in 0..10 {
            app.start_download(&format!("https://e/{i}"), false);
            app.fail_download(&format!("HTTP Error 502 {}", "word ".repeat(40 + i)));
        }
        let ctx = themed(&mut app, size, zoom);
        settle(&mut app, &ctx, size, Vec::new(), 20);
        (app, ports, ctx, size)
    }

    /// Clicks the "Details" at `button`, the highest first; the four are of rows 6 to 9.
    fn open_details(
        app: &mut App,
        ctx: &egui::Context,
        size: Vec2,
        button: usize,
    ) -> Vec<(String, Rect)> {
        let boxes = details_boxes(app, ctx, size);
        assert_eq!(boxes.len(), 4);
        click(app, ctx, size, boxes[button].center());
        settle(app, ctx, size, Vec::new(), 20)
    }

    /// How far below the title of Downloads the address of download `row` is, inside its list.
    fn row_place(app: &App, found: Vec<(String, Rect)>, row: usize) -> f32 {
        assert_eq!(app.ui.modals.jobs_row, None, "row {row}: still scrolling");
        let dialog = dialog_texts(found, "Downloads");
        let (title, close) = (rect_of(&dialog, "Downloads"), rect_of(&dialog, "Close"));
        let address = rect_of(&dialog, &format!("https://e/{row}"));
        assert!(
            address.top() >= title.bottom() && address.bottom() <= close.top(),
            "row {row} at {address:?} is not between {title:?} and {close:?}"
        );
        address.top() - title.top()
    }

    #[test]
    fn details_shows_its_download() {
        for zoom in [1.0, 2.0] {
            let mut places = Vec::new();
            for button in 0..4 {
                let (mut app, _ports, ctx, size) = ten_failures(zoom, "ui-details-row");
                let found = open_details(&mut app, &ctx, size, button);
                places.push(row_place(&app, found, 6 + button));
            }
            assert!(
                places.iter().all(|p| (p - places[0]).abs() <= 1.0),
                "zoom {zoom}: {places:?}"
            );
        }

        // Opened again in the same window: up and down from where the list was left.
        let (mut app, _ports, ctx, size) = ten_failures(1.0, "ui-details-again");
        let mut places = Vec::new();
        for button in [3, 0, 3] {
            let found = open_details(&mut app, &ctx, size, button);
            places.push(row_place(&app, found, 6 + button));
            app.ui.modals.jobs_open = false;
            settle(&mut app, &ctx, size, Vec::new(), 20);
        }
        assert!(
            places.iter().all(|p| (p - places[0]).abs() <= 1.0),
            "{places:?}"
        );

        // The oldest download is the last row.
        let (mut app, _ports, ctx, size) = ten_failures(1.0, "ui-details-oldest");
        app.open_jobs_at(1);
        let found = settle(&mut app, &ctx, size, Vec::new(), 20);
        row_place(&app, found, 0);

        // All rows fit: nothing to scroll.
        let size = vec2(1000.0, 900.0);
        let (mut app, _ports) = strip_app(false, false, "ui-details-fit");
        for i in 0..2 {
            app.start_download(&format!("https://e/{i}"), false);
            app.fail_download("HTTP Error 502");
        }
        let ctx = themed(&mut app, size, 1.0);
        settle(&mut app, &ctx, size, Vec::new(), 20);
        let boxes = details_boxes(&mut app, &ctx, size);
        click(&mut app, &ctx, size, boxes[1].center());
        let found = settle(&mut app, &ctx, size, Vec::new(), 20);
        let dialog = dialog_texts(found, "Downloads");
        for text in ["https://e/0", "https://e/1", "yt-dlp"] {
            assert!(has(&dialog, text), "{text}: {dialog:?}");
        }
        assert_eq!(app.ui.modals.jobs_row, None);
    }

    #[test]
    fn downloads_scroll_stays_with_the_user() {
        let (mut app, _ports, ctx, size) = ten_failures(1.0, "ui-details-wheel");
        let found = open_details(&mut app, &ctx, size, 0);
        row_place(&app, found, 6);
        let shown = |found: &[(String, Rect)]| has(found, "https://e/6");
        let found = wheel_down(&mut app, &ctx, size);
        assert!(!shown(&found), "the wheel did nothing: {found:?}");
        let found = settle(&mut app, &ctx, size, Vec::new(), 20);
        assert!(!shown(&found), "the list went back: {found:?}");

        // The end of the list: its last text and where that is.
        let last = |found: Vec<(String, Rect)>| {
            let dialog = dialog_texts(found, "Downloads");
            let clear = dialog.iter().position(|(t, _)| t == "Clear").unwrap();
            dialog[clear - 1].clone()
        };
        let left = last(found);
        app.ui.modals.jobs_open = false;
        settle(&mut app, &ctx, size, Vec::new(), 5);
        app.open_jobs();
        let again = last(settle(&mut app, &ctx, size, Vec::new(), 20));
        assert_eq!(again.0, left.0);
        assert!(
            (again.1.min - left.1.min).length() <= 0.5,
            "{left:?} is now at {:?}",
            again.1
        );
    }

    /// The box of the "Details" of the newest message, also while the dialog is open and its rows
    /// paint headers of the same name.
    fn newest_details(app: &App, ctx: &egui::Context) -> Rect {
        let at = app.ui.toasts.last().expect("a message").1;
        ctx.memory(|m| m.area_rect(Id::new(("toast-details", at))))
            .expect("its button")
    }

    #[test]
    fn details_moves_open_downloads() {
        for zoom in [0.75, 1.0, 2.0] {
            for large in [true, false] {
                let (mut app, _ports, ctx, low) = ten_failures(zoom, "ui-details-open");
                let size = if large { vec2(1000.0, 900.0) } else { low };
                let case = format!("zoom {zoom}, {size:?}");
                settle(&mut app, &ctx, size, Vec::new(), 20);
                let boxes = details_boxes(&mut app, &ctx, size);
                assert_eq!(boxes.len(), 4, "{case}");
                app.open_jobs();
                let found = settle(&mut app, &ctx, size, Vec::new(), 20);
                let title = rect_of(&dialog_texts(found, "Downloads"), "Downloads");
                // A press inside the dialog lifts the modal within its order.
                click(&mut app, &ctx, size, title.center());

                // The list moves by whole pixels, which below zoom 1 are larger than a point.
                let pixel = (1.0_f32 / zoom).max(1.0);
                let mut places = Vec::new();
                for button in [0, 3, 0] {
                    wheel_down(&mut app, &ctx, size);
                    click(&mut app, &ctx, size, boxes[button].center());
                    assert!(app.ui.modals.jobs_open, "{case}, button {button}");
                    let found = settle(&mut app, &ctx, size, Vec::new(), 20);
                    places.push(row_place(&app, found, 6 + button));
                }
                assert!(
                    places.iter().all(|p| (p - places[0]).abs() <= pixel),
                    "{case}: {places:?}"
                );

                let inner = boxes[1].shrink(1.0);
                let corners = [
                    inner.left_top(),
                    inner.right_top(),
                    inner.left_bottom(),
                    inner.right_bottom(),
                ];
                for at in corners {
                    press_and_release(&mut app, &ctx, size, at, at);
                    assert!(app.ui.modals.jobs_open, "{case}: {at:?}");
                    settle(&mut app, &ctx, size, vec![Event::PointerGone], 20);
                }
                assert_eq!(app.ui.modals.jobs_row, None, "{case}");
                let from = boxes[2].center();
                press_and_release(&mut app, &ctx, size, from, from - vec2(40.0, 0.0));
                assert!(app.ui.modals.jobs_open, "{case}: drag");
                assert_eq!(app.ui.modals.jobs_row, None, "{case}: drag");

                // The messages are painted over the dialog.
                let found = settle(&mut app, &ctx, size, vec![Event::PointerGone], 20);
                let close = found.iter().rposition(|(t, _)| t == "Close");
                let message = found
                    .iter()
                    .rposition(|(t, _)| t.starts_with("Download failed"));
                assert!(
                    close.is_some() && close < message,
                    "{case}: {close:?} {message:?}"
                );
            }
        }
    }

    #[test]
    fn details_after_a_retry_in_the_open_dialog() {
        let (mut app, _ports, ctx, size) = ten_failures(1.0, "ui-details-retry");
        app.open_jobs();
        settle(&mut app, &ctx, size, Vec::new(), 20);
        // The list stands at its top, so the oldest row is out of view until the click.
        app.retry_download(1);
        app.fail_download(&"word ".repeat(40));
        settle(&mut app, &ctx, size, Vec::new(), 20);
        let at = newest_details(&app, &ctx).center();
        click(&mut app, &ctx, size, at);
        assert!(app.ui.modals.jobs_open);
        let found = settle(&mut app, &ctx, size, Vec::new(), 20);
        row_place(&app, found, 0);
    }

    #[test]
    fn messages_show_above_every_dialog() {
        let size = vec2(1000.0, 900.0);
        for zoom in [0.75, 1.0, 2.0] {
            for (id, open) in eight_dialogs() {
                let at = format!("{id}, zoom {zoom}");
                let (mut app, _ports) = strip_app(false, false, "ui-messages-above-dialog");
                let ctx = themed(&mut app, size, zoom);
                open(&mut app);
                let found = settle(&mut app, &ctx, size, Vec::new(), 3);
                let dialog_last = found.last().expect("the dialog paints a text").0.clone();
                app.notice("Saved list");
                app.start_download("https://e/0", false);
                app.fail_download("HTTP Error 502");
                let messages: Vec<String> = app.ui.toasts.iter().map(|t| t.0.clone()).collect();
                let found = settle(&mut app, &ctx, size, Vec::new(), 3);
                let order = ctx
                    .layer_id_at(newest_details(&app, &ctx).center())
                    .unwrap_or_else(|| panic!("{at}: no layer at Details"))
                    .order;
                assert_eq!(
                    order,
                    Order::Tooltip,
                    "{at}: the message is under the dialog's backdrop"
                );
                let last = found
                    .iter()
                    .rposition(|(t, _)| *t == dialog_last)
                    .unwrap_or_else(|| panic!("{at}: {dialog_last:?} is gone"));
                for msg in &messages {
                    let at_msg = found
                        .iter()
                        .rposition(|(t, _)| t == msg)
                        .unwrap_or_else(|| panic!("{at}: {msg:?} is not painted"));
                    assert!(at_msg > last, "{at}: {msg:?} is painted before the dialog");
                }
                let button = newest_details(&app, &ctx);
                let click_at = pos2(button.left() - 20.0, button.center().y);
                click(&mut app, &ctx, size, click_at);
                assert!(
                    dialog_open(&app, id),
                    "{at}: click on the message closed {id}"
                );
                app.ui.toasts.clear();
                settle(&mut app, &ctx, size, Vec::new(), 2);
                click(&mut app, &ctx, size, click_at);
                assert_eq!(
                    dialog_open(&app, id),
                    matches!(id, "prompt" | "tags"),
                    "{at}: click beside the dialog, after the message has gone"
                );
            }
        }

        // A new message asks for the frame that adds its click areas.
        let (mut app, _ports) = strip_app(false, false, "ui-messages-above-dialog");
        let ctx = themed(&mut app, size, 1.0);
        app.open_prompt(crate::app::PromptKind::NewPlaylist, "");
        settle(&mut app, &ctx, size, Vec::new(), 30);
        let idle = {
            let out = output(&mut app, &ctx, size);
            let delay = out.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
            out.drop_without_applying_deltas();
            delay
        };
        assert!(idle > std::time::Duration::ZERO, "{idle:?}");
        app.notice("Saved list");
        let out = output(&mut app, &ctx, size);
        let delay = out.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        out.drop_without_applying_deltas();
        assert_eq!(
            delay,
            std::time::Duration::ZERO,
            "the message asks for a frame"
        );
    }

    #[test]
    fn a_message_over_the_buttons_takes_the_click() {
        let size = vec2(MAIN_W, MAIN_H);
        for zoom in [0.75, 1.0, 2.0] {
            for (id, open) in eight_dialogs() {
                let at = format!("{id}, zoom {zoom}");
                let (mut app, _ports) = strip_app(false, false, "ui-message-over-button");
                app.playlists[app.active].add(some_tracks(3));
                let ctx = themed(&mut app, size, zoom);
                open(&mut app);
                let found = settle(&mut app, &ctx, size, Vec::new(), SETTLED);
                let title = match id {
                    "prompt" => "New playlist name",
                    "confirm" => "Clear playlist",
                    "jump" => "Jump to file",
                    "info" => "File info",
                    "tags" => "Edit tags",
                    "jobs" => "Downloads",
                    "about" => "About kHz player",
                    "settings" => "Settings",
                    other => panic!("unknown dialog {other}"),
                };
                let label = match id {
                    "prompt" => "Cancel",
                    "confirm" => "Clear playlist",
                    "jump" => "Enqueue",
                    _ => "Close",
                };
                let inside = dialog_texts(found, title);
                let button = inside
                    .iter()
                    .rev()
                    .find(|(t, _)| t == label)
                    .unwrap_or_else(|| panic!("{at}: no {label:?} in {inside:?}"))
                    .1;
                let button_at = button.center();
                let tracks = app.playlists[app.active].len();

                app.notice("word ".repeat(300));
                settle(&mut app, &ctx, size, Vec::new(), 3);
                click(&mut app, &ctx, size, button_at);
                assert!(dialog_open(&app, id), "{at}: the click closed the dialog");
                assert_eq!(
                    app.playlists[app.active].len(),
                    tracks,
                    "{at}: the playlist changed under the message"
                );
                assert_eq!(
                    app.playlists[app.active].queue_pos(0),
                    None,
                    "{at}: the button under the message acted"
                );

                app.ui.toasts.clear();
                settle(&mut app, &ctx, size, Vec::new(), 2);
                click(&mut app, &ctx, size, button_at);
                match id {
                    "jump" => {
                        assert!(dialog_open(&app, id), "{at}: Enqueue closed the dialog");
                        assert_eq!(
                            app.playlists[app.active].queue_pos(0),
                            Some(0),
                            "{at}: Enqueue did nothing"
                        );
                    }
                    "confirm" => {
                        assert!(!dialog_open(&app, id), "{at}: Clear playlist did not close");
                        assert!(
                            app.playlists[app.active].is_empty(),
                            "{at}: Clear playlist did nothing"
                        );
                    }
                    _ => assert!(!dialog_open(&app, id), "{at}: the button did nothing"),
                }
            }
        }
    }

    #[test]
    fn a_message_over_an_open_list_takes_the_click() {
        use crate::audio::SpeedMode;
        let size = vec2(MAIN_W, MAIN_H);
        for zoom in [0.75, 1.0, 2.0] {
            let at = format!("zoom {zoom}");
            let (mut app, _ports) = strip_app(false, false, "ui-message-over-list");
            let ctx = themed(&mut app, size, zoom);
            app.open_settings_at(settings::Section::Playback);
            let found = settle(&mut app, &ctx, size, Vec::new(), SETTLED);
            let boxed = rect_of(&found, "Varispeed (pitch follows)").center();
            let found = click(&mut app, &ctx, size, boxed);
            assert!(
                egui::Popup::is_any_open(&ctx),
                "{at}: the list did not open"
            );
            let row = rect_of(&found, "Tempo (keeps pitch)").center();
            let msg = "word ".repeat(300);
            app.notice(msg.clone());
            let found = settle(&mut app, &ctx, size, Vec::new(), 3);
            let out = output(&mut app, &ctx, size);
            let (frame, _) = frame_of(&out, &msg).expect("the message is painted");
            out.drop_without_applying_deltas();
            assert!(
                frame.contains(row),
                "{at}: row at {row:?} is not under the message {frame:?}: {found:?}"
            );
            click(&mut app, &ctx, size, row);
            assert_eq!(
                app.cfg.speed_mode,
                SpeedMode::Varispeed,
                "{at}: the covered row changed the setting"
            );
            assert!(
                app.ui.modals.settings_open,
                "{at}: the click on the message closed Settings"
            );

            // The same row changes the setting once the message has gone.
            app.ui.toasts.clear();
            let found = settle(&mut app, &ctx, size, Vec::new(), 2);
            let found = if egui::Popup::is_any_open(&ctx) {
                found
            } else {
                let boxed = rect_of(&found, "Varispeed (pitch follows)").center();
                click(&mut app, &ctx, size, boxed)
            };
            let row = rect_of(&found, "Tempo (keeps pitch)").center();
            click(&mut app, &ctx, size, row);
            assert_eq!(
                app.cfg.speed_mode,
                SpeedMode::Tempo,
                "{at}: the uncovered row did not change the setting"
            );

            // "Details" of a failed download opens Downloads over the open list.
            let (mut app, _ports) = strip_app(false, false, "ui-message-over-list");
            let ctx = themed(&mut app, size, zoom);
            app.open_settings_at(settings::Section::Playback);
            let found = settle(&mut app, &ctx, size, Vec::new(), SETTLED);
            let boxed = rect_of(&found, "Varispeed (pitch follows)").center();
            click(&mut app, &ctx, size, boxed);
            assert!(
                egui::Popup::is_any_open(&ctx),
                "{at}: the list did not open"
            );
            app.start_download("https://e/0", false);
            app.fail_download("HTTP Error 502");
            settle(&mut app, &ctx, size, Vec::new(), 3);
            let details = newest_details(&app, &ctx).center();
            click(&mut app, &ctx, size, details);
            assert!(
                app.ui.modals.jobs_open,
                "{at}: Details under an open list did not open Downloads"
            );
        }
    }

    #[test]
    fn messages_over_downloads_take_clicks() {
        let low = vec2(MAIN_W, MAIN_H);
        let (mut app, _ports) = strip_app(false, false, "window-details-through-dl");
        app.start_download("https://e/0", false);
        app.fail_download("HTTP Error 502");
        app.start_download("https://e/1", false);
        let ctx = themed(&mut app, low, 1.0);
        app.open_jobs();
        let long = "word ".repeat(200);
        app.notice(long.clone());
        let found = settle(&mut app, &ctx, low, Vec::new(), 20);
        let clear = rect_of(&dialog_texts(found, "Downloads"), "Clear").center();
        let out = output(&mut app, &ctx, low);
        let (frame, _) = frame_of(&out, &long).expect("the message is painted");
        out.drop_without_applying_deltas();
        assert!(frame.contains(clear), "{clear:?} is not under {frame:?}");
        click(&mut app, &ctx, low, clear);
        assert_eq!(app.downloads().len(), 2);
        assert!(app.ui.modals.jobs_open);

        // Beside the button, over the message: the click leaves the dialog open.
        let size = vec2(1000.0, 900.0);
        app.ui.toasts.clear();
        app.fail_download("HTTP Error 502");
        settle(&mut app, &ctx, size, Vec::new(), 20);
        let button = newest_details(&app, &ctx);
        let beside = pos2(button.left() - 3.0, button.center().y);
        let out = output(&mut app, &ctx, size);
        let (frame, _) = frame_of(&out, &app.ui.toasts[0].0).expect("the message is painted");
        out.drop_without_applying_deltas();
        assert!(frame.contains(beside), "{beside:?} is not under {frame:?}");
        click(&mut app, &ctx, size, beside);
        assert!(app.ui.modals.jobs_open);
    }

    #[test]
    fn key_check_details_takes_only_its_own_clicks() {
        let mut reached = Vec::new();
        // The controls that lie under a button somewhere.
        let mut under = std::collections::BTreeSet::new();
        // In a tiled window the footer of the playlist reaches under the button of a one-line
        // message.
        let tiled = SmallWindow {
            w: 240.0,
            h: 406.0,
            eq: false,
            playlist: true,
            library: false,
        };
        for window in small_windows().into_iter().chain([tiled]) {
            let messages = if window.w < 300.0 {
                vec![("failed".to_owned(), Severity::DownloadFailed(0)); 4]
            } else {
                four_failures()
            };
            for zoom in [0.75, 1.0, 2.0] {
                let (mut app, ports, ctx, size) = playing_window(window, zoom);
                push_messages(&mut app, &messages);
                settle(&mut app, &ctx, size, Vec::new(), 20);
                let boxes = details_boxes(&mut app, &ctx, size);
                assert_eq!(boxes.len(), 4, "{window:?}, zoom {zoom}");
                for (i, b) in boxes.iter().enumerate() {
                    let case = format!("{window:?}, zoom {zoom}, button {i} at {b:?}");
                    let inner = b.shrink(1.0);
                    let points = [
                        b.center(),
                        inner.left_top(),
                        inner.right_top(),
                        inner.left_bottom(),
                        inner.right_bottom(),
                    ];
                    for at in points {
                        let before = untouched(&mut app, &ports, &ctx);
                        press_and_release(&mut app, &ctx, size, at, at);
                        assert!(app.ui.modals.jobs_open, "{case}: {at:?}");
                        app.ui.modals.jobs_open = false;
                        assert_eq!(untouched(&mut app, &ports, &ctx), before, "{case}: {at:?}");
                        settle(&mut app, &ctx, size, vec![Event::PointerGone], 5);
                    }

                    // Drags, also from the corners: deep inside the button egui offers nothing
                    // below it a drag, near its edge it does.
                    for from in points {
                        let before = untouched(&mut app, &ports, &ctx);
                        let to = from - vec2(40.0, 0.0);
                        let commands = press_and_release(&mut app, &ctx, size, from, to);
                        settle(&mut app, &ctx, size, vec![Event::PointerGone], 5);
                        let case = format!("{case}: drag from {from:?}");
                        assert_eq!(commands, [], "{case}");
                        assert!(!app.ui.modals.jobs_open, "{case}");
                        assert_eq!(untouched(&mut app, &ports, &ctx), before, "{case}");
                    }

                    // A click at `at` of a fresh window, under or beside `messages`, and the
                    // control it reached.
                    let run = |messages: &[(String, Severity)], at: Pos2| {
                        let (mut app, ports, ctx, size) = playing_window(window, zoom);
                        let idle = untouched(&mut app, &ports, &ctx);
                        let cfg = format!("{:?}", app.cfg);
                        push_messages(&mut app, messages);
                        settle(&mut app, &ctx, size, Vec::new(), 20);
                        let commands = press_and_release(&mut app, &ctx, size, at, at);
                        // The volume row stands at these heights in every window.
                        let control =
                            if (114.0..=130.0).contains(&at.y) && format!("{:?}", app.cfg) != cfg {
                                Some("volume row")
                            } else if !app.ui.library_cache.sel.is_empty() {
                                Some("library")
                            } else if egui::Popup::is_any_open(&ctx)
                                && window.playlist
                                && at.y > size.y - 30.0
                            {
                                Some("playlist footer")
                            } else {
                                None
                            };
                        app.ui.toasts.clear();
                        let after = untouched(&mut app, &ports, &ctx);
                        let jobs = app.ui.modals.jobs_open;
                        let acted = after != idle || jobs || !commands.is_empty();
                        (acted, after, jobs, commands, control)
                    };
                    let (_, after, _, _, control) = run(&[], b.center());
                    under.extend(control);
                    if after.contains("Seek(") {
                        under.insert("seek bar");
                    }

                    // Beside the button: the same as without messages, where that does anything.
                    let beside = pos2(b.left() - 3.0, b.center().y);
                    let bare = run(&[], beside);
                    if bare.0 {
                        assert_eq!(run(&messages, beside), bare, "{case}: beside");
                        reached.push((size.y == MAIN_H && !window.library, bare.1));
                    }
                }
            }
        }
        // The seek bar of the player alone is among the controls reached beside a button.
        assert!(
            reached
                .iter()
                .any(|(alone, r)| *alone && r.contains("Seek(")),
            "{} controls",
            reached.len()
        );
        // The buttons lie over each of these, so a leak through them would be seen above.
        assert_eq!(
            Vec::from_iter(under),
            ["library", "playlist footer", "seek bar", "volume row"]
        );
    }

    #[test]
    fn details_keeps_the_dialog_under_it() {
        let size = vec2(1000.0, 900.0);

        let (mut app, _ports) = strip_app(false, false, "ui-details-keeps-prompt");
        let ctx = themed(&mut app, size, 1.0);
        push_messages(&mut app, &[four_failures().remove(0)]);
        app.open_prompt(crate::app::PromptKind::NewPlaylist, "typed");
        settle(&mut app, &ctx, size, Vec::new(), 20);
        let boxes = details_boxes(&mut app, &ctx, size);
        assert_eq!(boxes.len(), 1);
        click(&mut app, &ctx, size, boxes[0].center());
        settle(&mut app, &ctx, size, Vec::new(), 5);
        assert!(app.ui.modals.jobs_open, "Details opens Downloads");
        assert!(app.ui.modals.prompt.is_some(), "the prompt stays open");

        let typed = vec![key(egui::Key::Enter, true, false), Event::Text("X".into())];
        settle(&mut app, &ctx, size, typed, 3);
        settle(
            &mut app,
            &ctx,
            size,
            vec![key(egui::Key::Enter, false, false)],
            1,
        );
        assert!(app.ui.modals.jobs_open, "Downloads stays open");
        let prompt = app
            .ui
            .modals
            .prompt
            .as_ref()
            .expect("the prompt stays open");
        assert_eq!(
            prompt.text, "typed",
            "typing reached the prompt under Downloads"
        );
        assert_eq!(
            app.playlists.len(),
            1,
            "Enter submitted the prompt under Downloads"
        );

        settle(
            &mut app,
            &ctx,
            size,
            vec![key(egui::Key::Escape, true, false)],
            2,
        );
        settle(
            &mut app,
            &ctx,
            size,
            vec![key(egui::Key::Escape, false, false)],
            1,
        );
        assert!(!app.ui.modals.jobs_open, "Escape closes Downloads");
        assert!(
            app.ui.modals.prompt.is_some(),
            "the prompt stays under Details"
        );
        settle(
            &mut app,
            &ctx,
            size,
            vec![key(egui::Key::Escape, true, false)],
            2,
        );
        settle(
            &mut app,
            &ctx,
            size,
            vec![key(egui::Key::Escape, false, false)],
            1,
        );
        assert!(
            app.ui.modals.prompt.is_none(),
            "the next Escape closes the prompt"
        );

        let (mut app, ports) = strip_app(false, false, "ui-details-keeps-jump");
        app.playlists[app.active].add(some_tracks(10));
        let ctx = themed(&mut app, size, 1.0);
        push_messages(&mut app, &[four_failures().remove(0)]);
        app.open_jump();
        settle(&mut app, &ctx, size, Vec::new(), 20);
        sent(&ports);
        let boxes = details_boxes(&mut app, &ctx, size);
        assert_eq!(boxes.len(), 1);
        click(&mut app, &ctx, size, boxes[0].center());
        settle(&mut app, &ctx, size, Vec::new(), 5);
        assert!(app.ui.modals.jobs_open, "Details opens Downloads");
        assert!(app.ui.modals.jump.is_some(), "the jump dialog stays open");

        settle(
            &mut app,
            &ctx,
            size,
            vec![key(egui::Key::ArrowDown, true, false)],
            2,
        );
        settle(
            &mut app,
            &ctx,
            size,
            vec![key(egui::Key::ArrowDown, false, false)],
            1,
        );
        settle(
            &mut app,
            &ctx,
            size,
            vec![key(egui::Key::Enter, true, false)],
            2,
        );
        settle(
            &mut app,
            &ctx,
            size,
            vec![key(egui::Key::Enter, false, false)],
            1,
        );
        let jump = app
            .ui
            .modals
            .jump
            .as_ref()
            .expect("the jump dialog stays open");
        assert_eq!(
            jump.cursor, 0,
            "Down reached the jump dialog under Downloads"
        );
        assert_eq!(
            sent(&ports),
            Vec::<String>::new(),
            "Enter reached the player"
        );
    }

    #[test]
    fn key_check_details_under_a_dialog_or_menu() {
        // Wider than any dialog, so the button is outside it.
        let size = vec2(1000.0, 900.0);
        let new_app = || {
            let (mut app, ports) = strip_app(false, false, "window-details-dialog-dl");
            app.playlists[app.active].add(some_tracks(40));
            let ctx = themed(&mut app, size, 1.0);
            push_messages(&mut app, &[four_failures().remove(0)]);
            settle(&mut app, &ctx, size, Vec::new(), 20);
            sent(&ports);
            (app, ports, ctx)
        };
        let button = |app: &mut App, ctx: &egui::Context| {
            let boxes = details_boxes(app, ctx, size);
            assert_eq!(boxes.len(), 1);
            boxes[0]
        };

        for downloads in [false, true] {
            let (mut app, ports, ctx) = new_app();
            if downloads {
                app.open_jobs();
            } else {
                app.open_about();
            }
            settle(&mut app, &ctx, size, Vec::new(), 20);
            let at = button(&mut app, &ctx).center();
            click(&mut app, &ctx, size, at);
            settle(&mut app, &ctx, size, Vec::new(), 5);
            // Downloads stays open, and there is no row 0 to move to. About stays under it.
            assert!(app.ui.modals.jobs_open, "downloads {downloads}");
            assert_eq!(app.ui.modals.jobs_row, None, "downloads {downloads}");
            assert_eq!(
                app.ui.modals.about_open, !downloads,
                "downloads {downloads}"
            );
            assert_eq!(sent(&ports), Vec::<String>::new(), "downloads {downloads}");
        }

        // A footer menu that leaves the button free.
        let (mut app, _ports, ctx) = new_app();
        let found = settle(&mut app, &ctx, size, Vec::new(), 3);
        let found = click(&mut app, &ctx, size, rect_of(&found, "ADD").center());
        assert!(egui::Popup::is_any_open(&ctx));
        let item = rect_of(&found, "Add files…");
        let b = button(&mut app, &ctx);
        assert!(item.right() < b.left(), "{item:?}, {b:?}");
        click(&mut app, &ctx, size, b.center());
        assert!(app.ui.modals.jobs_open);
        assert!(!egui::Popup::is_any_open(&ctx));

        // In a narrow window the menu LIST opens over a button, and wins.
        let size = vec2(240.0, 406.0);
        let (mut app, _ports) = strip_app(false, false, "window-details-menu-dl");
        app.update_cfg(|c| c.show_eq = false);
        let ctx = themed(&mut app, size, 1.0);
        push_messages(&mut app, &four_failures());
        let found = settle(&mut app, &ctx, size, Vec::new(), 20);
        let list = rect_of(&found, "LIST").center();
        let boxes = details_boxes(&mut app, &ctx, size);
        click(&mut app, &ctx, size, list);
        assert!(egui::Popup::is_any_open(&ctx));
        let covered = |at: Pos2| {
            ctx.layer_id_at(at)
                .is_some_and(|l| l.order == egui::Order::Foreground)
        };
        let at = boxes
            .iter()
            .map(|b| b.center())
            .find(|at| covered(*at))
            .unwrap_or_else(|| panic!("the menu covers none of {boxes:?}"));
        click(&mut app, &ctx, size, at);
        assert!(!app.ui.modals.jobs_open);
    }

    /// The colour the text `text` of `out` is painted in and the ground under it: the fills
    /// painted before it around its centre. The last such text, so a popup wins over what it
    /// covers.
    #[track_caller]
    fn painted(out: &egui::FullOutput, text: &str) -> (egui::Color32, egui::Color32, Rect) {
        let shapes = leaf_shapes(out);
        let (at, t) = shapes
            .iter()
            .enumerate()
            .filter_map(|(at, (s, _))| match s {
                egui::Shape::Text(t) if t.galley.text() == text => Some((at, t)),
                _ => None,
            })
            .next_back()
            .unwrap_or_else(|| panic!("no text {text}"));
        let color =
            t.override_text_color
                .unwrap_or_else(|| match t.galley.job.sections[0].format.color {
                    egui::Color32::PLACEHOLDER => t.fallback_color,
                    color => color,
                });
        let rect = t.visual_bounding_rect();
        let centre = rect.center();
        let ground = fills_at(&shapes[..at], centre).unwrap_or(egui::Color32::BLACK);
        (color, ground, rect)
    }

    /// The shapes of `out` in paint order, groups flattened, each with its clip rect.
    fn leaf_shapes(out: &egui::FullOutput) -> Vec<(&egui::Shape, Rect)> {
        fn leaves<'a>(s: &'a egui::Shape, clip: Rect, out: &mut Vec<(&'a egui::Shape, Rect)>) {
            match s {
                egui::Shape::Vec(v) => v.iter().for_each(|s| leaves(s, clip, out)),
                _ => out.push((s, clip)),
            }
        }
        let mut shapes = Vec::new();
        for c in &out.shapes {
            leaves(&c.shape, c.clip_rect, &mut shapes);
        }
        shapes
    }

    /// The rect fills of `shapes` at `at`, in paint order over black; `None` when there is none.
    fn fills_at(shapes: &[(&egui::Shape, Rect)], at: Pos2) -> Option<egui::Color32> {
        let mut fills = shapes
            .iter()
            .filter_map(|(s, clip)| match s {
                egui::Shape::Rect(r)
                    if r.fill != egui::Color32::TRANSPARENT
                        && r.rect.contains(at)
                        && clip.contains(at) =>
                {
                    Some(r.fill)
                }
                _ => None,
            })
            .peekable();
        fills.peek()?;
        Some(fills.fold(egui::Color32::BLACK, |under, fill| under.blend(fill)))
    }

    /// The colour painted at `at`, from the rect fills only: images, meshes and circles are not
    /// counted. It includes the control at `at` itself and anything painted later, so sample
    /// beside a mark such as a scroll handle, not on it. Panics when no rect is filled there.
    #[track_caller]
    fn ground_at(out: &egui::FullOutput, at: Pos2) -> egui::Color32 {
        fills_at(&leaf_shapes(out), at).unwrap_or_else(|| panic!("no fill at {at:?}"))
    }

    #[test]
    #[should_panic(expected = "no fill at")]
    fn ground_at_refuses_a_point_without_a_fill() {
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(10.0, 10.0));
        let out = egui::FullOutput {
            shapes: vec![egui::epaint::ClippedShape {
                clip_rect: rect,
                shape: egui::Shape::rect_filled(rect, 0, egui::Color32::WHITE),
            }],
            ..Default::default()
        };
        assert_eq!(ground_at(&out, pos2(5.0, 5.0)), egui::Color32::WHITE);
        ground_at(&out, pos2(50.0, 50.0));
    }

    /// `color`, painted on `ground`, is a visible mark there.
    #[track_caller]
    fn stands_out(color: egui::Color32, ground: egui::Color32, what: &str) {
        let ratio = crate::theme::contrast(ground.blend(color), ground);
        assert!(
            ratio >= crate::theme::Theme::MARK_CONTRAST,
            "{what}: {color:?} on {ground:?} is {ratio}"
        );
    }

    /// The window of `size` with `theme` and one empty playlist, settled.
    fn painted_window(
        theme: &crate::theme::Theme,
        cfg: Config,
        size: Vec2,
    ) -> (App, crate::app::TestPorts, egui::Context) {
        let (mut app, ports) = App::for_test(cfg, None);
        app.playlists = vec![Playlist::new("Default")];
        app.active = 0;
        app.theme = theme.clone();
        let ctx = themed(&mut app, size, 1.0);
        settle(&mut app, &ctx, size, Vec::new(), 3);
        (app, ports, ctx)
    }

    /// A painted slider rail: its fill, the ground beside it and the fill of each knob on it.
    struct Rail {
        fill: egui::Color32,
        ground: egui::Color32,
        knobs: Vec<egui::Color32>,
    }

    /// The knob of each rail is told from the rail and from the ground.
    #[track_caller]
    fn knobs_stand_out(rail: &Rail, what: &str) {
        let [knob] = rail.knobs[..] else {
            panic!("{what}: knobs {:?}", rail.knobs);
        };
        let ratio = crate::theme::contrast(knob, rail.fill);
        assert!(
            ratio >= 1.5,
            "{what}: knob {knob:?} on rail {:?} is {ratio}",
            rail.fill
        );
        stands_out(knob, rail.ground, &format!("{what}: knob"));
    }

    /// The slider rails painted inside `area`: equalizer rails when `vertical`, else those of
    /// Settings.
    fn rails(
        out: &egui::FullOutput,
        theme: &crate::theme::Theme,
        area: Rect,
        vertical: bool,
    ) -> Vec<Rail> {
        // The filled part of the seek and volume bars is as thin as a rail.
        let bar_fill = theme.accent.gamma_multiply(0.7);
        let shapes = leaf_shapes(out);
        shapes
            .iter()
            .filter_map(|&(s, clip)| {
                let egui::Shape::Rect(r) = s else { return None };
                let size = r.rect.size();
                let (thick, long) = if vertical {
                    (size.x, size.y)
                } else {
                    (size.y, size.x)
                };
                let rail = r.stroke.width == 0.0
                    && r.fill != bar_fill
                    && (thick - 4.0).abs() < 0.1
                    && long > 50.0
                    && area.contains_rect(r.rect)
                    && clip.contains_rect(r.rect);
                // Three quarters along: the knobs of the default values are left of it.
                let beside = if vertical {
                    pos2(r.rect.left() - 1.5, r.rect.top() + size.y * 0.75)
                } else {
                    pos2(r.rect.left() + size.x * 0.75, r.rect.top() - 1.5)
                };
                rail.then(|| Rail {
                    fill: r.fill,
                    ground: ground_at(out, beside),
                    knobs: shapes
                        .iter()
                        .filter_map(|(s, _)| match s {
                            // Small, so no box around a rail counts.
                            egui::Shape::Rect(k)
                                if !k.stroke.is_empty()
                                    && k.rect.width() < 20.0
                                    && k.rect.height() < 20.0
                                    && r.rect.contains(k.rect.center()) =>
                            {
                                Some(k.fill)
                            }
                            _ => None,
                        })
                        .collect(),
                })
            })
            .collect()
    }

    #[test]
    fn the_deleting_button_is_readable_as_painted() {
        use crate::app::Confirm;
        use crate::theme::{Theme, contrast};
        const SIZE: Vec2 = Vec2::new(900.0, 700.0);
        let questions = [
            (Confirm::DeletePlaylist(0), "Delete playlist"),
            (Confirm::ClearPlaylist(0), "Clear playlist"),
        ];
        for theme in Theme::test_palettes() {
            for (question, verb) in questions {
                let (mut app, _ports, ctx) = painted_window(&theme, Config::default(), SIZE);
                app.playlists[0].add([Track::from_path("/nonexistent/khz/a.mp3".into())]);
                app.request_confirm(question);
                settle(&mut app, &ctx, SIZE, Vec::new(), 20);
                // Text and fill of the button, the fill of Cancel and the outline of the button.
                let look = |app: &mut App, state: &str| {
                    settle(app, &ctx, SIZE, Vec::new(), 3);
                    let out = output(app, &ctx, SIZE);
                    let (text, ground, at) = painted(&out, verb);
                    let (_, cancel, _) = painted(&out, "Cancel");
                    // The smallest stroked rect around the text. `frame_of` would take the
                    // title, which has the same words.
                    let outline = leaf_shapes(&out)
                        .iter()
                        .filter_map(|(s, _)| match s {
                            egui::Shape::Rect(r)
                                if !r.stroke.is_empty() && r.rect.contains_rect(at) =>
                            {
                                Some((r.rect.area(), r.stroke.color))
                            }
                            _ => None,
                        })
                        .min_by(|a, b| a.0.total_cmp(&b.0))
                        .expect("the button has an outline")
                        .1;
                    out.drop_without_applying_deltas();
                    let what = format!("{}, {verb}, {state}", theme.name);
                    let ratio = contrast(ground.blend(text), ground);
                    assert!(
                        ratio >= Theme::TEXT_CONTRAST,
                        "{what}: {text:?} on {ground:?} is {ratio}"
                    );
                    (ground, cancel, outline)
                };
                // The button is a mark on the dialog, and not one more button like Cancel.
                let warns = |ground: egui::Color32, cancel, state: &str| {
                    let what = format!("{}, {verb}, {state}", theme.name);
                    stands_out(ground, theme.bg_dark, &what);
                    assert_ne!(ground, cancel, "{what}");
                };

                let (ground, cancel, rest) = look(&mut app, "at rest");
                warns(ground, cancel, "at rest");

                let out = output(&mut app, &ctx, SIZE);
                let at = painted(&out, verb).2.center();
                out.drop_without_applying_deltas();
                texts(&mut app, &ctx, SIZE, vec![Event::PointerMoved(at)]);
                let (ground, cancel, outline) = look(&mut app, "hovered");
                assert_ne!(outline, rest, "{}: not hovered", theme.name);
                warns(ground, cancel, "hovered");

                texts(&mut app, &ctx, SIZE, vec![Event::PointerGone]);
                for _ in 0..2 {
                    let tab = [true, false].map(|pressed| Event::Key {
                        key: egui::Key::Tab,
                        physical_key: Some(egui::Key::Tab),
                        pressed,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    });
                    texts(&mut app, &ctx, SIZE, tab.to_vec());
                }
                let (ground, _, _) = look(&mut app, "focused");
                // The focus fill of every button, so that focus shows.
                assert_eq!(ground, theme.bg_dark.blend(theme.accent), "{}", theme.name);
            }
        }
    }

    #[test]
    fn the_open_question_follows_a_theme_change() {
        use crate::theme::Theme;
        const SIZE: Vec2 = Vec2::new(900.0, 700.0);
        const VERB: &str = "Delete playlist";
        let ask = |theme: &Theme| {
            let (mut app, ports, ctx) = painted_window(theme, Config::default(), SIZE);
            // An empty list is deleted without a question.
            app.playlists[0].add([Track::from_path("/nonexistent/khz/a.mp3".into())]);
            app.request_confirm(crate::app::Confirm::DeletePlaylist(0));
            settle(&mut app, &ctx, SIZE, Vec::new(), 20);
            (app, ports, ctx)
        };
        // Text and fill of the deleting button in the next frame.
        let look = |app: &mut App, ctx: &egui::Context| {
            let out = output(app, ctx, SIZE);
            let (text, ground, _) = painted(&out, VERB);
            out.drop_without_applying_deltas();
            (text, ground)
        };
        let themes = Theme::test_palettes();
        for (old, new) in themes.iter().zip(themes.iter().cycle().skip(1)) {
            let what = format!("{} to {}", old.name, new.name);
            let (mut fresh, _ports, ctx) = ask(new);
            let want = look(&mut fresh, &ctx);
            let (mut app, _ports, ctx) = ask(old);
            assert_ne!(look(&mut app, &ctx), want, "{what}: same colours");
            // As `App::handle_theme` does.
            new.apply(&ctx);
            app.theme = new.clone();
            assert_eq!(look(&mut app, &ctx), want, "{what}");
        }
    }

    #[test]
    fn rails_stand_out_as_painted() {
        use crate::config::ReplayGainMode;
        const SIZE: Vec2 = Vec2::new(900.0, 700.0);
        for theme in crate::theme::Theme::test_palettes() {
            let mut cfg = Config {
                show_eq: true,
                ..Config::default()
            };
            cfg.replaygain.mode = ReplayGainMode::Track;
            let (mut app, _ports, ctx) = painted_window(&theme, cfg, SIZE);
            let out = output(&mut app, &ctx, SIZE);
            let found = rails(&out, &theme, Rect::from_min_size(Pos2::ZERO, SIZE), true);
            out.drop_without_applying_deltas();
            assert_eq!(found.len(), 11, "{}: equalizer", theme.name);
            for rail in found {
                let what = format!("{}: equalizer rail", theme.name);
                stands_out(rail.fill, rail.ground, &what);
                knobs_stand_out(&rail, &what);
            }

            app.ui.modals.settings_open = true;
            settle(&mut app, &ctx, SIZE, Vec::new(), 20);
            for (section, count) in [("Playback", 1), ("Audio", 2), ("Appearance", 3)] {
                let out = output(&mut app, &ctx, SIZE);
                let at = painted(&out, section).2.center();
                out.drop_without_applying_deltas();
                click(&mut app, &ctx, SIZE, at);
                settle(&mut app, &ctx, SIZE, Vec::new(), 20);
                let out = output(&mut app, &ctx, SIZE);
                let dialog = ctx
                    .memory(|m| m.area_rect(Id::new("settings")))
                    .expect("the dialog");
                let found = rails(&out, &theme, dialog, false);
                out.drop_without_applying_deltas();
                assert_eq!(found.len(), count, "{}: {section}", theme.name);
                for rail in found {
                    let what = format!("{}: {section} rail", theme.name);
                    stands_out(rail.fill, rail.ground, &what);
                    knobs_stand_out(&rail, &what);
                }
            }
        }
    }

    #[test]
    fn bar_outlines_stand_out_as_painted() {
        const SIZE: Vec2 = Vec2::new(900.0, 700.0);
        for theme in crate::theme::Theme::test_palettes() {
            let (mut app, _ports, ctx) = painted_window(&theme, Config::default(), SIZE);
            let out = output(&mut app, &ctx, SIZE);
            // The seek, volume and balance tracks: the stroked rects 6 points high.
            let tracks: Vec<_> = leaf_shapes(&out)
                .into_iter()
                .filter_map(|(s, _)| match s {
                    egui::Shape::Rect(r)
                        if r.stroke.width > 0.0 && (r.rect.height() - 6.0).abs() < 0.1 =>
                    {
                        Some((r.rect, r.fill, r.stroke.color))
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(tracks.len(), 3, "{}", theme.name);
            for (rect, fill, stroke) in tracks {
                let at = pos2(rect.left() + rect.width() / 4.0, rect.top() - 1.0);
                let outside = ground_at(&out, at);
                let what = format!("{}: track at {rect:?}", theme.name);
                stands_out(stroke, outside, &what);
                stands_out(stroke, outside.blend(fill), &what);
            }
            out.drop_without_applying_deltas();
        }
    }

    /// The outline of each switch of `labels` against the ground inside and outside it. Returns
    /// the inside grounds.
    #[track_caller]
    fn switches(out: &egui::FullOutput, labels: &[&str], state: &str) -> Vec<egui::Color32> {
        labels
            .iter()
            .map(|label| {
                let (rect, stroke) =
                    frame_of(out, label).unwrap_or_else(|| panic!("{state}: no switch {label}"));
                let inside = ground_at(out, rect.left_top() + vec2(2.0, 2.0));
                let outside = ground_at(out, rect.left_top() + vec2(2.0, -1.0));
                stands_out(stroke, inside, &format!("{state}: {label}, inside"));
                stands_out(stroke, outside, &format!("{state}: {label}, outside"));
                inside
            })
            .collect()
    }

    #[test]
    fn switches_stand_out_as_painted() {
        use crate::playlist::Repeat;
        for theme in crate::theme::Theme::test_palettes() {
            // Every switch off or on; EQ and PL, whose panels they hide, as `panels` says.
            let cfg = |on: bool, panels: bool| {
                let mut cfg = Config {
                    show_eq: panels,
                    show_playlist: panels,
                    show_library: on,
                    shuffle: on,
                    repeat: if on { Repeat::All } else { Repeat::Off },
                    ..Config::default()
                };
                cfg.eq.enabled = on;
                cfg.eq.auto = on;
                cfg
            };
            for (on, panels, width) in [
                (false, true, 900.0),
                (true, true, 1100.0),
                (false, false, 900.0),
            ] {
                let size = vec2(width, 700.0);
                let (mut app, _ports, ctx) = painted_window(&theme, cfg(on, panels), size);
                let icons = icons(app.nerd_font);
                let shuffle = format!("{} SHUF", icons.shuffle);
                let repeat = format!("{} {}", icons.repeat, app.cfg.repeat.label());
                let mut labels = vec!["EQ", "PL", "LIB", &shuffle, &repeat];
                if panels {
                    labels.extend(["ON", "AUTO"]);
                }
                let out = output(&mut app, &ctx, size);
                let state = format!("{}, on {on}, panels {panels}", theme.name);
                switches(&out, &labels, &state);
                out.drop_without_applying_deltas();
            }

            // A narrow player: SHUF and REP are symbols.
            let size = vec2(300.0, 700.0);
            for on in [false, true] {
                let (mut app, _ports, ctx) = painted_window(&theme, cfg(false, true), size);
                app.update_cfg(|c| c.shuffle = on);
                settle(&mut app, &ctx, size, Vec::new(), 3);
                let icons = icons(app.nerd_font);
                let out = output(&mut app, &ctx, size);
                let labels = ["EQ", "PL", "LIB", icons.shuffle, icons.repeat];
                switches(&out, &labels, &format!("{}, narrow", theme.name));
                out.drop_without_applying_deltas();
            }

            // The pointer on LIB, before its tooltip opens.
            let size = vec2(900.0, 700.0);
            let (mut app, _ports, ctx) = painted_window(&theme, cfg(false, true), size);
            let out = output(&mut app, &ctx, size);
            let at = painted(&out, "LIB").2.center();
            out.drop_without_applying_deltas();
            settle(&mut app, &ctx, size, vec![Event::PointerMoved(at)], 3);
            let out = output(&mut app, &ctx, size);
            let state = format!("{}, pointer on LIB", theme.name);
            assert_eq!(switches(&out, &["LIB"], &state), [theme.panel], "{state}");
            out.drop_without_applying_deltas();
        }
    }

    #[test]
    fn focused_buttons_are_readable_as_painted() {
        use crate::theme::{Theme, contrast};
        const SIZE: Vec2 = Vec2::new(1100.0, 700.0);
        let tab = Event::Key {
            key: egui::Key::Tab,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        };
        for theme in Theme::test_palettes() {
            let (mut app, ports) = strip_app(true, false, "focus-walk");
            app.theme = theme.clone();
            app.update_cfg(|c| {
                c.show_eq = true;
                c.show_playlist = true;
                c.library_view = LibraryView::TrackList;
                c.speed = 1.25;
                c.repeat = crate::playlist::Repeat::All;
            });
            ports.shared.speed.store(1.25);
            app.playlists = vec![Playlist::new("Default")];
            app.active = 0;
            app.playlists[0].add(some_tracks(3));
            app.library = some_tracks(3).collect();
            let ctx = themed(&mut app, SIZE, 1.0);
            resize(&mut app, &ctx, SIZE.x, 3);
            settle(&mut app, &ctx, SIZE, Vec::new(), 4);

            let base = output(&mut app, &ctx, SIZE);
            let baseline: Vec<egui::Shape> = leaf_shapes(&base)
                .into_iter()
                .map(|(s, _)| s.clone())
                .collect();
            let base_texts = painted_texts(&base);
            let icons = icons(app.nerd_font);
            let play_at = base_texts
                .iter()
                .filter(|(t, _)| *t == icons.play)
                .map(|(_, r)| r.center())
                .max_by(|a, b| a.y.total_cmp(&b.y))
                .expect("the play glyph is painted");
            let shuffle_at = base_texts
                .iter()
                .find(|(t, _)| *t == format!("{} SHUF", icons.shuffle))
                .expect("the SHUF toggle is painted")
                .1
                .center();
            let track_centers: Vec<Pos2> = leaf_shapes(&base)
                .into_iter()
                .filter_map(|(s, _)| match s {
                    egui::Shape::Rect(r)
                        if r.stroke.width > 0.0 && (r.rect.height() - 6.0).abs() < 0.1 =>
                    {
                        Some(r.rect.center())
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(
                track_centers.len(),
                3,
                "{}: the three bars are painted",
                theme.name
            );
            let list = egui::Id::new(("pl-view", app.playlists[0].view_key));
            let playlist_rows: Vec<egui::Id> = (0..3).map(|i| list.with(("row", i))).collect();
            let library_rows: Vec<egui::Id> = app
                .library
                .iter()
                .map(|t| egui::Id::new(("lib-track", &t.path)))
                .collect();
            base.drop_without_applying_deltas();

            let mut read = std::collections::HashSet::new();
            let mut reached: Vec<(egui::Id, Rect)> = Vec::new();
            let mut first: Option<egui::Id> = None;
            let mut cycled = false;
            let mut edge_line_checked = false;
            for _ in 0..200 {
                texts(&mut app, &ctx, SIZE, vec![tab.clone()]);
                let out = output(&mut app, &ctx, SIZE);
                let id = ctx
                    .memory(|m| m.focused())
                    .unwrap_or_else(|| panic!("{}: nothing has the focus after Tab", theme.name));
                let focused = ctx.read_response(id).unwrap_or_else(|| {
                    panic!("{}: focused response {id:?} is missing", theme.name)
                });
                let rect = focused.rect;
                if first == Some(id) {
                    cycled = true;
                }
                first.get_or_insert(id);
                let marked = leaf_shapes(&out).into_iter().any(|(s, clip)| {
                    !baseline.contains(s)
                        && s.visual_bounding_rect().intersect(clip).intersects(rect)
                });
                assert!(
                    marked,
                    "{}: stop {id:?} at {rect:?} shows no new shape",
                    theme.name
                );
                if id == egui::Id::new("library").with("__resize") {
                    let library = egui::PanelState::load(&ctx, egui::Id::new("library"))
                        .expect("the library panel")
                        .outer_rect;
                    let line = leaf_shapes(&out)
                        .into_iter()
                        .find_map(|(s, _)| match s {
                            egui::Shape::LineSegment { points, stroke }
                                if stroke.width == 2.0
                                    && (points[0].x - points[1].x).abs() < 0.01 =>
                            {
                                Some(s.visual_bounding_rect())
                            }
                            _ => None,
                        })
                        .expect("the focus line of the library edge");
                    let shown = line.intersect(library);
                    assert!(
                        (shown.width() - 2.0).abs() <= 1e-3,
                        "{}: library edge focus line {line:?} shows {} points inside the library {library:?}",
                        theme.name,
                        shown.width()
                    );
                    edge_line_checked = true;
                }
                reached.push((id, rect));
                for (text, at) in painted_texts(&out) {
                    if !rect.contains(at.center()) {
                        continue;
                    }
                    let (color, ground, _) = painted(&out, &text);
                    if ground != theme.bg.blend(theme.accent) {
                        continue;
                    }
                    let ratio = contrast(color, ground);
                    assert!(
                        ratio >= Theme::TEXT_CONTRAST,
                        "{}: {text} focused: {color:?} on {ground:?} is {ratio}",
                        theme.name
                    );
                    read.insert(text);
                }
                out.drop_without_applying_deltas();
                if cycled {
                    break;
                }
            }
            assert!(
                cycled,
                "{}: the first focused id {first:?} never came again",
                theme.name
            );
            assert!(
                edge_line_checked,
                "{}: the library edge was not reached",
                theme.name
            );
            for text in ["Save…", "ADD", "+"] {
                assert!(
                    read.contains(text),
                    "{}: {text} not reached: {read:?}",
                    theme.name
                );
            }
            let touched = |at: Pos2| reached.iter().any(|(_, r)| r.contains(at));
            assert!(touched(play_at), "{}: Play not reached", theme.name);
            assert!(touched(shuffle_at), "{}: SHUF not reached", theme.name);
            for at in &track_centers {
                assert!(
                    touched(*at),
                    "{}: the bar at {at:?} not reached",
                    theme.name
                );
            }
            assert!(
                playlist_rows
                    .iter()
                    .any(|row| reached.iter().any(|(id, _)| id == row)),
                "{}: no playlist row reached",
                theme.name
            );
            assert!(
                library_rows
                    .iter()
                    .any(|row| reached.iter().any(|(id, _)| id == row)),
                "{}: no library row reached",
                theme.name
            );
            assert!(
                !reached
                    .iter()
                    .any(|(id, _)| *id == egui::Id::new("title-drag")),
                "{}: title-drag is a Tab stop",
                theme.name
            );
            let corner = Rect::from_min_size(pos2(SIZE.x - 12.0, SIZE.y - 12.0), vec2(12.0, 12.0));
            assert!(
                reached.iter().all(|(_, r)| !r.intersects(corner)),
                "{}: a Tab stop lies in the resize corner",
                theme.name
            );
        }
    }

    #[test]
    fn pressed_buttons_are_readable() {
        use crate::audio::PlayerState;
        use crate::theme::{Theme, contrast};
        const SIZE: Vec2 = Vec2::new(900.0, 700.0);
        for theme in Theme::test_palettes() {
            let (mut app, _ports) = App::for_test(Config::default(), None);
            app.update_cfg(|c| c.show_playlist = true);
            app.playlists = vec![Playlist::new("Default")];
            app.active = 0;
            app.theme = theme.clone();
            let ctx = egui::Context::default();
            theme.apply(&ctx);
            texts(&mut app, &ctx, SIZE, vec![]);
            texts(&mut app, &ctx, SIZE, vec![]);
            let icons = icons(app.nerd_font);
            let out = output(&mut app, &ctx, SIZE);
            let buttons = [icons.stop, "ADD", "+"].map(|t| (t, painted(&out, t).2.center()));
            out.drop_without_applying_deltas();

            // Each button held down, then released away from it, so nothing opens.
            for (text, pos) in buttons {
                let button = |pos, pressed| Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                };
                texts(&mut app, &ctx, SIZE, vec![Event::PointerMoved(pos)]);
                texts(&mut app, &ctx, SIZE, vec![button(pos, true)]);
                let held = output(&mut app, &ctx, SIZE);
                let (color, ground, _) = painted(&held, text);
                held.drop_without_applying_deltas();
                assert_eq!(
                    ground,
                    theme.bg.blend(theme.accent),
                    "{}: {text} is not pressed",
                    theme.name
                );
                let ratio = contrast(color, ground);
                assert!(
                    ratio >= Theme::TEXT_CONTRAST,
                    "{}: {text} pressed: {color:?} on {ground:?} is {ratio}",
                    theme.name
                );
                let away = pos2(SIZE.x - 2.0, SIZE.y / 2.0);
                texts(&mut app, &ctx, SIZE, vec![Event::PointerMoved(away)]);
                let gone = vec![button(away, false), Event::PointerGone];
                settle(&mut app, &ctx, SIZE, gone, 5);
            }

            // The lit play and pause buttons, at rest.
            for (state, text) in [
                (PlayerState::Playing, icons.play),
                (PlayerState::Paused, icons.pause),
            ] {
                app.state = state;
                settle(&mut app, &ctx, SIZE, vec![], 2);
                let out = output(&mut app, &ctx, SIZE);
                let (color, ground, _) = painted(&out, text);
                out.drop_without_applying_deltas();
                assert_eq!(ground, theme.panel, "{}: {text}", theme.name);
                let ratio = contrast(color, ground);
                assert!(
                    ratio >= Theme::MARK_CONTRAST,
                    "{}: {text} lit: {color:?} on {ground:?} is {ratio}",
                    theme.name
                );
                if theme.dark {
                    assert_eq!(color, theme.accent, "{}: {text}", theme.name);
                }
            }
        }
    }

    #[test]
    fn text_on_the_selection_colour_is_readable() {
        use crate::app::PromptKind;
        use crate::theme::{Theme, contrast};
        use egui::Color32;
        const SIZE: Vec2 = Vec2::new(900.0, 700.0);
        // Frames with the pointer on `at`; the last one's output.
        fn hover(app: &mut App, ctx: &egui::Context, at: Pos2) -> egui::FullOutput {
            texts(app, ctx, SIZE, vec![Event::PointerMoved(at)]);
            // Past the fade-in of a menu or a dialog.
            settle(app, ctx, SIZE, vec![], 20);
            output(app, ctx, SIZE)
        }
        #[track_caller]
        fn reads(theme: &Theme, what: &str, (color, ground, _): (Color32, Color32, Rect)) {
            let ratio = contrast(color, ground);
            assert!(
                ratio >= Theme::TEXT_CONTRAST,
                "{}: {what}: {color:?} on {ground:?} is {ratio}",
                theme.name
            );
        }
        for theme in Theme::test_palettes() {
            let (mut app, _ports) = App::for_test(Config::default(), None);
            app.update_cfg(|c| c.show_playlist = true);
            app.playlists = vec![Playlist::new("Default")];
            app.active = 0;
            app.playlists[0].add((0..3).map(|i| Track {
                path: format!("/m/{i}.mp3").into(),
                title: Some(format!("t{i}")),
                ..Default::default()
            }));
            app.theme = theme.clone();
            let ctx = egui::Context::default();
            theme.apply(&ctx);
            texts(&mut app, &ctx, SIZE, vec![]);
            texts(&mut app, &ctx, SIZE, vec![]);
            let out = output(&mut app, &ctx, SIZE);
            reads(&theme, "active tab", painted(&out, "Default"));
            assert_eq!(painted(&out, "ADD").0, theme.text, "{}", theme.name);
            let (color, ground, _) = painted(&out, "+");
            assert_eq!(ground, theme.panel, "{}: +", theme.name);
            assert!(
                contrast(color, ground) >= Theme::MARK_CONTRAST,
                "{}: +: {color:?} on {ground:?} is {}",
                theme.name,
                contrast(color, ground)
            );
            if theme.dark {
                assert_eq!(color, theme.accent, "{}: +", theme.name);
            }

            // A hovered button of each kind: the transport one, a stock one, the "+" tab.
            for text in [icons(app.nerd_font).stop, "ADD", "+", "Default"] {
                let at = painted(&out, text).2.center();
                let shown = hover(&mut app, &ctx, at);
                let found = painted(&shown, text);
                assert_eq!(found.1, theme.bg.blend(theme.selection), "{text} hovered");
                reads(&theme, text, found);
                shown.drop_without_applying_deltas();
            }

            // A menu entry, hovered in the open menu.
            let at = painted(&out, "SEL").2.center();
            out.drop_without_applying_deltas();
            click(&mut app, &ctx, SIZE, at);
            texts(&mut app, &ctx, SIZE, vec![]);
            let menu = output(&mut app, &ctx, SIZE);
            let at = painted(&menu, "Select none").2.center();
            menu.drop_without_applying_deltas();
            let shown = hover(&mut app, &ctx, at);
            let found = painted(&shown, "Select none");
            assert_eq!(
                found.1,
                theme.bg.blend(theme.selection),
                "menu entry hovered"
            );
            reads(&theme, "menu entry", found);
            shown.drop_without_applying_deltas();
            click(&mut app, &ctx, SIZE, at);

            // The Jump dialog: its cursor row, then another row under the pointer.
            app.ui.modals.jump = Some(Default::default());
            settle(&mut app, &ctx, SIZE, vec![Event::PointerGone], 20);
            let out = output(&mut app, &ctx, SIZE);
            reads(&theme, "jump cursor row", painted(&out, "1. t0"));
            assert_eq!(painted(&out, "2. t1").0, theme.text, "{}", theme.name);
            let at = painted(&out, "2. t1").2.center();
            out.drop_without_applying_deltas();
            let shown = hover(&mut app, &ctx, at);
            reads(&theme, "jump hovered row", painted(&shown, "2. t1"));
            shown.drop_without_applying_deltas();
            app.ui.modals.jump = None;

            // An ordinary label, with no colour of its own.
            app.ui.modals.settings_open = true;
            settle(&mut app, &ctx, SIZE, vec![Event::PointerGone], 20);
            let out = output(&mut app, &ctx, SIZE);
            assert_eq!(painted(&out, "Folders").0, theme.text, "{}", theme.name);
            out.drop_without_applying_deltas();
            app.ui.modals.settings_open = false;

            // A checkbox label has no selection ground under it: it stays `text`.
            app.open_prompt(PromptKind::Download, "");
            settle(&mut app, &ctx, SIZE, vec![Event::PointerGone], 20);
            let out = output(&mut app, &ctx, SIZE);
            let label = format!("Keep video (mp4, up to {}p)", app.cfg.download.max_height);
            assert_eq!(painted(&out, &label).0, theme.text, "{}", theme.name);
            let at = painted(&out, &label).2.center();
            out.drop_without_applying_deltas();
            let shown = hover(&mut app, &ctx, at);
            assert_eq!(
                painted(&shown, &label).0,
                theme.text,
                "{} hovered",
                theme.name
            );
            shown.drop_without_applying_deltas();
            texts(
                &mut app,
                &ctx,
                SIZE,
                vec![Event::PointerButton {
                    pos: at,
                    button: PointerButton::Primary,
                    pressed: true,
                    modifiers: Default::default(),
                }],
            );
            let held = output(&mut app, &ctx, SIZE);
            assert_eq!(
                painted(&held, &label).0,
                theme.text,
                "{} pressed",
                theme.name
            );
            held.drop_without_applying_deltas();
        }
    }
}
