//! The text prompt modal: one dialog for every `PromptKind`.

use egui::{Id, Modal};

use super::playlist_panel::scale_style;
use crate::app::{App, Prompt, PromptKind};
use crate::config::PLAYLIST_TEXT_DEFAULT;

fn title(kind: &PromptKind) -> &'static str {
    match kind {
        PromptKind::AddPath => "Add file, folder or playlist",
        PromptKind::ImportM3u => "Import M3U as new playlist",
        PromptKind::ExportM3u => "Export playlist to M3U",
        PromptKind::NewPlaylist => "New playlist name",
        PromptKind::RenamePlaylist(_) => "Rename playlist",
        PromptKind::SavePreset => "Save EQ preset as",
        PromptKind::Download => "Download URL (yt-dlp)",
    }
}

pub fn show(app: &mut App, ctx: &egui::Context) {
    let Some(prompt) = &mut app.ui.modals.prompt else {
        return;
    };
    let title = title(&prompt.kind);
    // The playlist's prompts follow its text size; the equalizer opens "Save EQ preset as".
    let k = match prompt.kind {
        PromptKind::SavePreset => 1.0,
        PromptKind::AddPath
        | PromptKind::ImportM3u
        | PromptKind::ExportM3u
        | PromptKind::NewPlaylist
        | PromptKind::RenamePlaylist(_)
        | PromptKind::Download => app.cfg.playlist_text_size / PLAYLIST_TEXT_DEFAULT,
    };
    let keep_label = format!("Keep video (mp4, up to {}p)", app.cfg.download.max_height);
    let mut submit = false;
    let mut cancel = false;
    let resp = Modal::new(Id::new("prompt")).show(ctx, |ui| {
        scale_style(ui, k);
        let room = ui.ctx().content_rect().width() - 32.0;
        ui.set_width((420.0 * k).min(room.max(420.0)));
        super::widgets::title(ui, title);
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
            // Its own colour: a focused or pressed checkbox would take the text colour made
            // for the accent fill, and nothing is filled under the label.
            let label = egui::RichText::new(&keep_label).color(app.theme.text);
            ui.checkbox(&mut app.ui.prompt_keep_video, label);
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
        let p = app.ui.modals.prompt.take().expect("prompt");
        let kv = app.ui.prompt_keep_video;
        if !app.submit_prompt(p.kind.clone(), &p.text, kv) {
            app.ui.modals.prompt = Some(Prompt { focus: true, ..p });
        }
    } else if cancel {
        app.ui.modals.prompt = None;
    }
}

#[cfg(test)]
mod tests {
    use egui::{Rect, pos2, vec2};

    use super::*;

    const WINDOW: egui::Vec2 = vec2(560.0, 300.0);

    /// Line boxes of the texts and the width of the input of a `kind` prompt at a text size.
    fn shown(kind: PromptKind, size: f32) -> (Vec<(String, Rect)>, Rect) {
        let (mut app, _ports) = App::for_test(crate::config::Config::default(), None);
        app.update_cfg(|c| c.playlist_text_size = size);
        let ctx = egui::Context::default();
        app.theme.apply(&ctx);
        app.open_prompt(kind, "x");
        let before = ctx.global_style();
        let frame = |app: &mut App| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), WINDOW)),
                ..Default::default()
            };
            ctx.run_ui(input, |ui| show(app, ui.ctx()))
        };
        frame(&mut app).drop_without_applying_deltas();
        frame(&mut app).drop_without_applying_deltas();
        let out = frame(&mut app);
        let texts = out
            .shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::Shape::Text(t) => Some((
                    t.galley.text().to_owned(),
                    t.galley.rect.translate(t.pos.to_vec2()),
                )),
                _ => None,
            })
            .collect();
        out.drop_without_applying_deltas();
        assert!(ctx.global_style() == before, "the window's style changed");
        let input = ctx
            .read_response(Id::new("prompt-text"))
            .expect("the input")
            .rect;
        (texts, input)
    }

    #[test]
    fn playlist_prompts_scale() {
        let window = Rect::from_min_size(pos2(0.0, 0.0), WINDOW);
        let kinds = [
            PromptKind::AddPath,
            PromptKind::ImportM3u,
            PromptKind::ExportM3u,
            PromptKind::NewPlaylist,
            PromptKind::RenamePlaylist(0),
            PromptKind::SavePreset,
            PromptKind::Download,
        ];
        for kind in kinds {
            let (small, small_input) = shown(kind.clone(), 12.0);
            let (large, large_input) = shown(kind.clone(), 24.0);
            let own = kind == PromptKind::SavePreset;
            let factor = if own { 1.0 } else { 2.0 };
            let mut names = vec![title(&kind).to_owned(), "OK".into(), "Cancel".into()];
            if kind == PromptKind::Download {
                names.push("Keep video (mp4, up to 1080p)".into());
            }
            for name in names {
                let of = |texts: &[(String, Rect)]| {
                    let found = texts.iter().find(|(t, _)| *t == name);
                    found.unwrap_or_else(|| panic!("{name}: {texts:?}")).1
                };
                let (s, l) = (of(&small), of(&large));
                assert!(window.contains_rect(l), "{name} at {l:?}");
                assert!(
                    (l.height() - factor * s.height()).abs() <= 1.0,
                    "{name}: {s:?} and {l:?}"
                );
            }
            assert!(window.contains_rect(large_input), "{large_input:?}");
            // 420 at size 12, the window less 32 at 24.
            assert_eq!(small_input.width(), 420.0, "{kind:?}");
            let wide = if own { 420.0 } else { 528.0 };
            assert_eq!(large_input.width(), wide, "{kind:?}");
        }
    }
}
