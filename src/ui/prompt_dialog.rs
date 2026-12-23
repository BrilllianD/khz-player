//! The text prompt modal: one dialog for every `PromptKind`.

use egui::{Id, Modal, RichText};

use crate::app::{App, Prompt, PromptKind};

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
        let p = app.ui.modals.prompt.take().expect("prompt");
        let kv = app.ui.prompt_keep_video;
        if !app.submit_prompt(p.kind.clone(), &p.text, kv) {
            app.ui.modals.prompt = Some(Prompt { focus: true, ..p });
        }
    } else if cancel {
        app.ui.modals.prompt = None;
    }
}
