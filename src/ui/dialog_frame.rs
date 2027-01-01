//! The frame every dialog uses: the modal with its width and title, the scrolled body of a
//! given height, and the controls several dialogs share.

use egui::{Id, Modal, ModalResponse, Rect, ScrollArea, Sense, Ui, Vec2};

use super::widgets;
use crate::theme::Theme;

/// Rows of the window around the body: title, two separators, Close and the modal margins.
const CHROME_ROWS: f32 = 5.0;

/// The space the window has for a dialog this frame: the width inside 16-point margins, and the
/// height left for the body under a title, two separators and Close, at least three rows.
pub(super) fn room(ctx: &egui::Context) -> Vec2 {
    let s = ctx.global_style();
    let row = s.spacing.interact_size.y + s.spacing.item_spacing.y;
    let window = ctx.content_rect().size();
    let height = window.y - (CHROME_ROWS * row + 32.0);
    egui::vec2(window.x - 32.0, height.max(3.0 * row))
}

/// `room(..).y` for a dialog that is being laid out.
pub(super) fn body_room(ui: &Ui) -> f32 {
    room(ui.ctx()).y
}

/// The modal `id`, `width` points wide at most, with its title and `add` in it.
pub(super) fn modal<R>(
    ctx: &egui::Context,
    id: &str,
    width: f32,
    title: impl Into<String>,
    add: impl FnOnce(&mut Ui) -> R,
) -> ModalResponse<R> {
    scaled_modal(ctx, id, width, 1.0, title, add)
}

/// `modal` with its width and everything in it times `k`.
pub(super) fn scaled_modal<R>(
    ctx: &egui::Context,
    id: &str,
    width: f32,
    k: f32,
    title: impl Into<String>,
    add: impl FnOnce(&mut Ui) -> R,
) -> ModalResponse<R> {
    Modal::new(Id::new(id)).show(ctx, |ui| {
        scale_style(ui, k);
        ui.set_width((width * k).min(room(ui.ctx()).x));
        widgets::title(ui, title);
        let out = add(ui);
        for (i, rect) in messages(ui.ctx()).into_iter().enumerate() {
            ui.interact(
                rect,
                Id::new((id, "message", i)),
                Sense::CLICK | Sense::DRAG,
            );
        }
        out
    })
}

/// The id under which `set_messages` keeps the rects of the painted messages.
const MESSAGES_ID: &str = "dialog-frame-messages";

/// Keeps the rects of the messages painted above the dialogs, and asks for the frame that adds
/// their click areas when the rects change.
pub(super) fn set_messages(ctx: &egui::Context, frames: Vec<Rect>) {
    let id = Id::new(MESSAGES_ID);
    let changed = ctx.data_mut(|d| {
        if d.get_temp::<Vec<Rect>>(id).as_deref() == Some(frames.as_slice()) {
            return false;
        }
        d.insert_temp(id, frames);
        true
    });
    if changed {
        ctx.request_repaint();
    }
}

/// The rects of the messages last painted by `toasts`.
fn messages(ctx: &egui::Context) -> Vec<Rect> {
    ctx.data(|d| {
        d.get_temp::<Vec<Rect>>(Id::new(MESSAGES_ID))
            .unwrap_or_default()
    })
}

/// The scrolled body of a dialog, `height` points high at most.
pub(super) fn body(height: f32) -> ScrollArea {
    ScrollArea::vertical()
        .auto_shrink([false, true])
        .max_height(height)
        // Without it the body gets the height of the last frame and grows line by line.
        .min_scrolled_height(height)
}

/// Text, spacing and widget heights of `ui`, times `k`.
pub(super) fn scale_style(ui: &mut Ui, k: f32) {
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

/// A button in the warning colour. A focused one looks like every other button, so the focus
/// shows.
pub(super) fn warn_button(ui: &mut Ui, theme: &Theme, text: &str) -> egui::Response {
    let ground = theme.bg_dark;
    let fill = Theme::readable(ground.blend(theme.warn), ground, Theme::MARK_CONTRAST);
    let ink = Theme::readable(theme.bg_darker, fill, Theme::TEXT_CONTRAST);
    ui.scope(|ui| {
        let widgets = &mut ui.visuals_mut().widgets;
        for w in [&mut widgets.inactive, &mut widgets.hovered] {
            w.bg_fill = fill;
            w.weak_bg_fill = fill;
            w.fg_stroke.color = ink;
        }
        ui.button(text)
    })
    .inner
}

/// Least width of the label column of the tool grid and of About's first grid.
pub(super) const NAME_W: f32 = 55.0;

/// Tool lines as a grid: name and version, or why there is none.
pub(super) fn tools_ui(ui: &mut Ui, lines: &[(&'static str, String, bool)], theme: &Theme) {
    let grid = egui::Grid::new("tool-grid")
        .num_columns(2)
        .spacing([8.0, 4.0])
        .min_col_width(NAME_W);
    grid.show(ui, |ui| {
        for (name, text, ok) in lines {
            ui.label(*name);
            let color = if *ok { theme.text_dim } else { theme.warn };
            ui.add(egui::Label::new(egui::RichText::new(text).color(color)).wrap());
            ui.end_row();
        }
    });
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    /// `name` in `src/ui`, up to its first `#[cfg(test)]`.
    fn source(name: &str) -> String {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("src/ui")
            .join(name);
        let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path:?}: {e}"));
        match text.split_once("#[cfg(test)]") {
            Some((code, _)) => code.to_owned(),
            None => text,
        }
    }

    #[test]
    fn dialogs_share_one_frame() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/ui");
        let mut seen = 0;
        for entry in std::fs::read_dir(&dir).unwrap() {
            let entry = entry.unwrap();
            let name = entry.file_name().into_string().unwrap();
            if !(name.ends_with("_dialog.rs") || name == "settings.rs") {
                continue;
            }
            seen += 1;
            let code = source(&name);
            for banned in [
                "Modal::new",
                "last frame and grows",
                "settings::room",
                "settings::body_room",
                "confirm_dialog::",
                "playlist_panel::",
            ] {
                assert!(!code.contains(banned), "{name} contains {banned:?}");
            }
            let mut rest = code.as_str();
            while let Some((_, after)) = rest.split_once("jobs_dialog::") {
                assert!(
                    after.starts_with("tool_lines"),
                    "{name} has jobs_dialog::{after}"
                );
                rest = after;
            }
        }
        assert_eq!(seen, 8, "the dialogs and settings.rs");
        let frame = source("dialog_frame.rs");
        assert_eq!(frame.matches("last frame and grows").count(), 1);
    }
}
