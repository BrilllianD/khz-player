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
pub mod search;
pub mod settings;
pub mod widgets;

use egui::{Align2, Frame, Id, Margin, Modal, Panel, RichText};

use crate::app::{App, PromptKind};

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

    prompt_modal(app, &ctx);
    confirm_dialog::show(app, &ctx);
    jump_dialog::show(app, &ctx);
    info_dialog::show(app, &ctx);
    jobs_dialog::show(app, &ctx);
    settings::show(app, &ctx);
    toasts(app, &ctx);
    resize_grip(&ctx, &app.theme);
}

fn prompt_modal(app: &mut App, ctx: &egui::Context) {
    let Some(prompt) = &mut app.ui.modals.prompt else {
        return;
    };
    let title = match prompt.kind {
        PromptKind::AddPath => "Add file, folder or playlist",
        PromptKind::ImportM3u => "Import M3U as new playlist",
        PromptKind::ExportM3u => "Export playlist to M3U",
        PromptKind::NewPlaylist => "New playlist name",
        PromptKind::RenamePlaylist(_) => "Rename playlist",
        PromptKind::SavePreset => "Save EQ preset as",
        PromptKind::Download => "Download URL (yt-dlp)",
    };
    let keep_label = format!("Keep video (mp4, up to {}p)", app.cfg.download.max_height);
    let mut submit = false;
    let mut cancel = false;
    let resp = Modal::new(Id::new("prompt")).show(ctx, |ui| {
        ui.set_width(420.0);
        ui.label(RichText::new(title).strong());
        let te = ui.add(
            egui::TextEdit::singleline(&mut prompt.text)
                .desired_width(f32::INFINITY)
                .id(Id::new("prompt-text")),
        );
        if prompt.focus {
            te.request_focus();
            prompt.focus = false;
        }
        if te.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            submit = true;
        }
        if matches!(prompt.kind, PromptKind::Download) {
            ui.checkbox(&mut app.ui.prompt_keep_video, keep_label.as_str());
        }
        ui.horizontal(|ui| {
            if ui.button("OK").clicked() {
                submit = true;
            }
            if ui.button("Cancel").clicked() {
                cancel = true;
            }
        });
    });
    if resp.should_close() {
        cancel = true;
    }
    if submit {
        let p = app.ui.modals.prompt.as_mut().expect("prompt");
        if p.text.trim().is_empty() {
            p.focus = true;
            return;
        }
        let p = app.ui.modals.prompt.take().expect("prompt");
        let text = p.text.trim().to_string();
        match p.kind {
            PromptKind::AddPath => app.add_paths(vec![std::path::PathBuf::from(&text)], false),
            PromptKind::ImportM3u => app.import_m3u_as_new(std::path::Path::new(&text)),
            PromptKind::ExportM3u => app.export_m3u(std::path::Path::new(&text)),
            PromptKind::NewPlaylist => {
                app.new_playlist(text);
            }
            PromptKind::RenamePlaylist(i) => app.rename_playlist(i, text),
            PromptKind::SavePreset => app.save_user_preset(text),
            PromptKind::Download => {
                let kv = app.ui.prompt_keep_video;
                app.start_download(&text, kv)
            }
        }
    } else if cancel {
        app.ui.modals.prompt = None;
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Pos2, Rect, vec2};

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
}
