//! Confirm modal for deleting a playlist and clearing a non-empty one; Ctrl+Z reverts
//! both.

use egui::{Id, Modal};

use crate::app::{App, Confirm};
use crate::theme::Theme;

pub fn show(app: &mut App, ctx: &egui::Context) {
    let Some(c) = app.ui.modals.confirm else {
        return;
    };
    let (Confirm::DeletePlaylist(i) | Confirm::ClearPlaylist(i)) = c;
    let Some(p) = app.playlists.get(i) else {
        app.ui.modals.confirm = None;
        return;
    };
    let (title, line, verb) = question(c, &p.name, p.len());
    match answer(ctx, &app.theme, title, &line, verb) {
        Some(true) => {
            app.ui.modals.confirm = None;
            app.run_confirm(c);
        }
        Some(false) => app.ui.modals.confirm = None,
        None => {}
    }
}

/// Title, question line and action button label.
fn question(c: Confirm, name: &str, n: usize) -> (&'static str, String, &'static str) {
    let tracks = if n == 1 { "track" } else { "tracks" };
    let all = if n == 1 { "" } else { "all " };
    match c {
        Confirm::DeletePlaylist(_) => (
            "Delete playlist",
            format!("Delete \"{name}\" and its {n} {tracks}?"),
            "Delete playlist",
        ),
        Confirm::ClearPlaylist(_) => (
            "Clear playlist",
            format!("Remove {all}{n} {tracks} from \"{name}\"?"),
            "Clear playlist",
        ),
    }
}

/// `Some(true)` on the action button, `Some(false)` on Cancel, Escape or a click outside.
fn answer(ctx: &egui::Context, theme: &Theme, title: &str, line: &str, verb: &str) -> Option<bool> {
    let mut yes = false;
    let mut no = false;
    let resp = Modal::new(Id::new("confirm")).show(ctx, |ui| {
        ui.set_width(380f32.min(super::settings::room(ui.ctx()).x));
        super::widgets::title(ui, title);
        ui.label(line);
        ui.horizontal(|ui| {
            no = ui.button("Cancel").clicked();
            yes = warn_button(ui, theme, verb).clicked();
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

/// A button in the warning colour. A focused one looks like every other button, so the focus
/// shows.
pub(super) fn warn_button(ui: &mut egui::Ui, theme: &Theme, text: &str) -> egui::Response {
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
                out = answer(ui.ctx(), &Theme::winamp(), "t", "l", "Delete playlist");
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

        app.run_confirm(Confirm::ClearPlaylist(0));

        assert!(app.playlists[0].is_empty());
        assert_eq!(app.playlist_edits, before + 1);
    }

    #[test]
    fn cancelled_clear_records_nothing() {
        let (mut app, _ports) = App::for_test(crate::config::Config::default(), None);
        app.playlists[0].add([Track::from_path("/m/0.mp3".into())]);
        app.request_confirm(Confirm::ClearPlaylist(0));
        let ctx = egui::Context::default();

        // The first frame only opens the modal; Escape in the second one cancels it.
        for events in [vec![], vec![key(Key::Escape)]] {
            let input = RawInput {
                events,
                ..Default::default()
            };
            ctx.run_ui(input, |ui| show(&mut app, ui.ctx()))
                .drop_without_applying_deltas();
        }

        assert_eq!(app.ui.modals.confirm, None);
        assert_eq!(app.playlists[0].len(), 1);
        // Nothing was recorded, so Ctrl+Z has nothing to do.
        let edits = app.playlist_edits;
        app.undo_removal();
        assert_eq!(app.playlist_edits, edits);
    }

    #[test]
    fn question_texts() {
        let delete = Confirm::DeletePlaylist(1);
        let clear = Confirm::ClearPlaylist(0);
        for (c, n, line) in [
            (delete, 0, "Delete \"Rock\" and its 0 tracks?"),
            (delete, 1, "Delete \"Rock\" and its 1 track?"),
            (delete, 3, "Delete \"Rock\" and its 3 tracks?"),
            (delete, 12, "Delete \"Rock\" and its 12 tracks?"),
            (clear, 0, "Remove all 0 tracks from \"Rock\"?"),
            (clear, 1, "Remove 1 track from \"Rock\"?"),
            (clear, 3, "Remove all 3 tracks from \"Rock\"?"),
            (clear, 12, "Remove all 12 tracks from \"Rock\"?"),
        ] {
            let what = match c {
                Confirm::DeletePlaylist(_) => "Delete playlist",
                Confirm::ClearPlaylist(_) => "Clear playlist",
            };
            assert_eq!(
                question(c, "Rock", n),
                (what, line.to_string(), what),
                "{c:?}, {n}"
            );
        }
    }

    #[test]
    fn modal_stays_open_until_answered() {
        let ctx = egui::Context::default();
        assert_eq!(frame(&ctx, vec![]), None);
        assert_eq!(frame(&ctx, vec![key(Key::Enter), key(Key::Delete)]), None);
        assert_eq!(frame(&ctx, vec![key(Key::Escape)]), Some(false));
    }

    /// Press and release in one frame, so that no press counts as a repeat.
    fn tap(k: Key, modifiers: Modifiers) -> Vec<Event> {
        [true, false]
            .map(|pressed| Event::Key {
                key: k,
                physical_key: Some(k),
                pressed,
                repeat: false,
                modifiers,
            })
            .to_vec()
    }

    #[test]
    fn enter_deletes_only_on_the_deleting_button() {
        let enter = || tap(Key::Enter, Modifiers::NONE);
        let tab = || tap(Key::Tab, Modifiers::NONE);
        let back = || tap(Key::Tab, Modifiers::SHIFT);
        let click_outside = || {
            let pos = egui::pos2(1.0, 1.0);
            let button = |pressed| Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            vec![Event::PointerMoved(pos), button(true), button(false)]
        };
        // Enter kept down: the press, then its repeats.
        let held = |repeat| {
            let mut e = key(Key::Enter);
            if let Event::Key { repeat: r, .. } = &mut e {
                *r = repeat;
            }
            vec![e]
        };
        let cases = [
            ("Enter", vec![enter()], None),
            ("Delete", vec![tap(Key::Delete, Modifiers::NONE)], None),
            (
                "Enter held",
                vec![held(false), held(true), held(true)],
                None,
            ),
            ("Tab, Enter", vec![tab(), enter()], Some(false)),
            ("Tab, Tab, Enter", vec![tab(), tab(), enter()], Some(true)),
            ("Shift+Tab, Enter", vec![back(), enter()], Some(true)),
            (
                "Escape",
                vec![tap(Key::Escape, Modifiers::NONE)],
                Some(false),
            ),
            ("click outside", vec![click_outside()], Some(false)),
        ];
        for (what, frames, expected) in cases {
            let ctx = egui::Context::default();
            assert_eq!(frame(&ctx, vec![]), None);
            assert_eq!(frame(&ctx, vec![]), None);
            let answered = frames.into_iter().find_map(|events| frame(&ctx, events));
            assert_eq!(answered, expected, "{what}");
        }

        // Cancelled with the deleting button focused, then asked again.
        let (mut app, _ports) = App::for_test(crate::config::Config::default(), None);
        app.playlists[0].add([Track::from_path("/m/0.mp3".into())]);
        let ctx = egui::Context::default();
        let run = |app: &mut App, events| {
            let input = RawInput {
                events,
                ..Default::default()
            };
            ctx.run_ui(input, |ui| show(app, ui.ctx()))
                .drop_without_applying_deltas();
        };
        app.request_confirm(Confirm::ClearPlaylist(0));
        for events in [vec![], vec![], tab(), tab()] {
            run(&mut app, events);
        }
        assert!(ctx.memory(|m| m.focused()).is_some());
        run(&mut app, tap(Key::Escape, Modifiers::NONE));
        assert_eq!(app.ui.modals.confirm, None);
        run(&mut app, vec![]);
        app.request_confirm(Confirm::ClearPlaylist(0));
        run(&mut app, vec![]);
        run(&mut app, vec![]);
        assert_eq!(ctx.memory(|m| m.focused()), None);
        run(&mut app, enter());
        assert_eq!(app.ui.modals.confirm, Some(Confirm::ClearPlaylist(0)));
        assert_eq!(app.playlists[0].len(), 1);
    }
}
