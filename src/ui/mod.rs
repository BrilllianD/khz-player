pub mod confirm_dialog;
pub mod cover;
pub mod eq_panel;
pub mod info_dialog;
pub mod jobs_dialog;
pub mod jump_dialog;
pub mod library_panel;
pub mod library_select;
pub mod main_panel;
pub mod playlist_panel;
pub mod prompt_dialog;
pub mod search;
pub mod settings;
pub mod widgets;

use egui::{Align2, Frame, Id, Margin, Panel, RichText};

use crate::app::App;

pub const MAIN_W: f32 = 560.0;
pub const MAIN_H: f32 = 206.0;
pub const EQ_H: f32 = 200.0;
pub const PLAYLIST_H: f32 = 330.0;
pub const PLAYLIST_MIN_H: f32 = 200.0;
pub const LIBRARY_W: f32 = 420.0;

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
        }
    } else {
        Icons {
            prev: "⏮",
            play: "▶",
            pause: "⏸",
            stop: "⏹",
            next: "⏭",
            eject: "⏏",
            shuffle: "⤨",
            repeat: "⟳",
            music: "♪",
            settings: "⚙",
        }
    }
}

fn section_frame(app: &App) -> Frame {
    Frame::NONE
        .fill(app.theme.bg)
        .inner_margin(Margin::same(0))
        .stroke(egui::Stroke::new(1.0, app.theme.frame))
}

/// Pin while settling and one frame after: App::logic clears the settle before ui runs,
/// while egui still holds the panel rect of the previous (possibly squeezed) frame.
fn library_pinned(settling: bool, was_settling: bool) -> bool {
    settling || was_settling
}

/// Width to write to cfg.window.library_w, if any.
fn library_w_to_save(w: f32, saved: Option<f32>, pinned: bool) -> Option<f32> {
    (!pinned && w >= 260.0 && Some(w) != saved).then_some(w)
}

/// Applies the saved width: exact while pinned, default otherwise.
fn library_size(panel: Panel, saved: f32, pinned: bool) -> Panel {
    if pinned {
        panel.exact_size(saved)
    } else {
        panel.default_size(saved)
    }
}

pub fn show(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();

    let mut library_rect = None;
    if app.cfg.show_library {
        let settling_id = Id::new("khz.library.settling");
        let was_settling = ctx
            .data(|d| d.get_temp::<bool>(settling_id))
            .unwrap_or(false);
        let settling = app.window_settling();
        ctx.data_mut(|d| d.insert_temp(settling_id, settling));
        let pinned = library_pinned(settling, was_settling);
        let saved = app.cfg.window.library_w.unwrap_or(LIBRARY_W);
        let border = if app.ui.library_focus {
            app.theme.accent
        } else {
            app.theme.frame
        };
        let panel = Panel::right("library")
            .resizable(true)
            .min_size(260.0)
            .frame(
                section_frame(app)
                    .inner_margin(Margin::same(4))
                    .stroke(egui::Stroke::new(1.0, border)),
            );
        let resp = library_size(panel, saved, pinned).show(ui, |ui| library_panel::show(app, ui));
        library_rect = Some(resp.response.rect);
        let w = resp.response.rect.width().round();
        if let Some(w) = library_w_to_save(w, app.cfg.window.library_w, pinned) {
            app.update_cfg(|c| c.window.library_w = Some(w));
        }
    }

    Panel::top("main")
        .exact_size(MAIN_H)
        .resizable(false)
        .show_separator_line(false)
        .frame(section_frame(app))
        .show(ui, |ui| main_panel::show(app, ui));

    if app.cfg.show_eq {
        Panel::top("eq")
            .exact_size(EQ_H)
            .resizable(false)
            .show_separator_line(false)
            .frame(section_frame(app))
            .show(ui, |ui| eq_panel::show(app, ui));
    }

    let border = if app.ui.playlist_focus {
        app.theme.accent
    } else {
        app.theme.frame
    };
    let central = egui::CentralPanel::default()
        .frame(section_frame(app).stroke(egui::Stroke::new(1.0, border)))
        .show(ui, |ui| {
            if app.cfg.show_playlist {
                playlist_panel::show(app, ui);
            }
        });
    let press = ctx.input(|i| {
        i.pointer
            .primary_pressed()
            .then(|| i.pointer.interact_pos())
            .flatten()
    });
    if let Some(pos) = press {
        app.ui.playlist_focus = app.cfg.show_playlist && central.response.rect.contains(pos);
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
    jobs_dialog::show(app, &ctx);
    settings::show(app, &ctx);
    toasts(app, &ctx);
    resize_grip(&ctx, &app.theme);
}

fn toasts(app: &App, ctx: &egui::Context) {
    if app.ui.toasts.is_empty() {
        return;
    }
    egui::Area::new(Id::new("toasts"))
        .anchor(Align2::LEFT_BOTTOM, [8.0, -8.0])
        .interactable(false)
        .show(ctx, |ui| {
            for (msg, _) in app.ui.toasts.iter().rev().take(4) {
                Frame::NONE
                    .fill(app.theme.bg_darker)
                    .stroke(egui::Stroke::new(1.0, app.theme.warn))
                    .inner_margin(Margin::symmetric(6, 3))
                    .show(ui, |ui| {
                        ui.set_max_width(520.0);
                        ui.label(RichText::new(msg).color(app.theme.text_bright));
                    });
            }
        });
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
            let (resp, painter) = ui.allocate_painter(rect.size(), egui::Sense::drag());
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
    use crate::library::Track;
    use crate::playlist::Playlist;
    use egui::{Event, PointerButton, Pos2, Rect, Vec2, vec2};

    #[test]
    fn library_width_not_saved_while_pinned() {
        assert_eq!(library_w_to_save(350.0, Some(700.0), true), None);
        assert_eq!(library_w_to_save(700.0, Some(700.0), false), None);
        assert_eq!(library_w_to_save(520.0, Some(700.0), false), Some(520.0));
        assert_eq!(library_w_to_save(200.0, Some(700.0), false), None);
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
        for zoom in [1.0, 2.0] {
            // (tracks, each one's duration, whether all are selected)
            for (n, duration_ms, all) in [(12_345, 3_600_000, true), (3, 60_000, false)] {
                let mut cfg = Config {
                    show_library: false,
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
                let limit = list.right() + ctx.global_style().spacing.button_padding.x;
                let row: Vec<_> = found
                    .iter()
                    .filter(|(t, r)| {
                        (r.center().y - list.center().y).abs() <= 6.0 && !MENUS.contains(&&**t)
                    })
                    .collect();
                assert!(row.iter().any(|(t, _)| t.contains("tracks")), "{row:?}");
                for (t, r) in &row {
                    assert!(
                        r.left() >= limit && r.right() <= size.x,
                        "zoom {zoom}, {n} tracks: {t:?} at {r:?} leaves {limit}..{}",
                        size.x
                    );
                }
                if !all {
                    assert!(row.iter().any(|(t, _)| t.contains("1 sel")), "{row:?}");
                    assert!(row.iter().any(|(t, _)| t == "DL 1"), "{row:?}");
                }
            }
        }
    }
}
