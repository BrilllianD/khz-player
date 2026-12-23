//! Confirm modal for deleting a playlist and clearing a non-empty one (no undo).

use egui::{Id, Modal, RichText};

use crate::app::{App, Confirm};

/// Asks first when the playlist has tracks; an empty one is handled at once.
pub fn request(app: &mut App, c: Confirm) {
    let (Confirm::DeletePlaylist(i) | Confirm::ClearPlaylist(i)) = c;
    if app.playlists.get(i).is_some_and(|p| !p.is_empty()) {
        app.ui.confirm = Some(c);
    } else {
        run(app, c);
    }
}

fn run(app: &mut App, c: Confirm) {
    match c {
        Confirm::DeletePlaylist(i) => app.delete_playlist(i),
        Confirm::ClearPlaylist(i) => app.clear_playlist(i),
    }
}

pub fn show(app: &mut App, ctx: &egui::Context) {
    let Some(c) = app.ui.confirm else {
        return;
    };
    let (Confirm::DeletePlaylist(i) | Confirm::ClearPlaylist(i)) = c;
    let Some(p) = app.playlists.get(i) else {
        app.ui.confirm = None;
        return;
    };
    let (title, line, verb) = question(c, &p.name, p.len());
    match answer(ctx, title, &line, verb) {
        Some(true) => {
            app.ui.confirm = None;
            run(app, c);
        }
        Some(false) => app.ui.confirm = None,
        None => {}
    }
}

/// Title, question line and action button label.
fn question(c: Confirm, name: &str, n: usize) -> (&'static str, String, &'static str) {
    match c {
        Confirm::DeletePlaylist(_) => (
            "Delete playlist",
            format!("Delete \"{name}\" and its {n} tracks?"),
            "Delete",
        ),
        Confirm::ClearPlaylist(_) => (
            "Clear playlist",
            format!("Remove all {n} tracks from \"{name}\"?"),
            "Clear",
        ),
    }
}

/// `Some(true)` on the action button, `Some(false)` on Cancel, Escape or a click outside.
fn answer(ctx: &egui::Context, title: &str, line: &str, verb: &str) -> Option<bool> {
    let mut yes = false;
    let mut no = false;
    let resp = Modal::new(Id::new("confirm")).show(ctx, |ui| {
        ui.set_width(380.0);
        ui.label(RichText::new(title).strong());
        ui.label(line);
        ui.horizontal(|ui| {
            yes = ui.button(verb).clicked();
            no = ui.button("Cancel").clicked();
        });
    });
    if yes {
        Some(true)
    } else if no || resp.should_close() {
        Some(false)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Track;
    use crate::playlist::Playlist;
    use egui::{Event, Key, Modifiers, RawInput};

    fn key(k: Key) -> Event {
        Event::Key {
            key: k,
            physical_key: Some(k),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    fn frame(ctx: &egui::Context, events: Vec<Event>) -> Option<bool> {
        let mut out = None;
        ctx.run_ui(
            RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                out = answer(ui.ctx(), "t", "l", "Delete");
            },
        )
        .drop_without_applying_deltas();
        out
    }

    #[test]
    fn confirmed_clear_empties_the_list_and_runs_after_edit() {
        let mut cfg = crate::config::Config::default();
        cfg.video.enabled = false;
        let (mut app, _ports) = App::for_test(cfg, None);
        let mut pl = Playlist::new("A");
        pl.add([Track::from_path("/m/0.mp3".into())]);
        app.playlists = vec![pl];
        let before = app.playlist_edits;

        run(&mut app, Confirm::ClearPlaylist(0));

        assert!(app.playlists[0].is_empty());
        assert_eq!(app.playlist_edits, before + 1);
    }

    #[test]
    fn question_texts() {
        assert_eq!(
            question(Confirm::ClearPlaylist(0), "Rock", 12),
            (
                "Clear playlist",
                "Remove all 12 tracks from \"Rock\"?".to_string(),
                "Clear"
            )
        );
        assert_eq!(
            question(Confirm::DeletePlaylist(1), "Jazz", 3),
            (
                "Delete playlist",
                "Delete \"Jazz\" and its 3 tracks?".to_string(),
                "Delete"
            )
        );
    }

    #[test]
    fn modal_stays_open_until_answered() {
        let ctx = egui::Context::default();
        assert_eq!(frame(&ctx, vec![]), None);
        assert_eq!(frame(&ctx, vec![key(Key::Enter), key(Key::Delete)]), None);
        assert_eq!(frame(&ctx, vec![key(Key::Escape)]), Some(false));
    }
}
