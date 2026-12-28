//! "Jump to file" (J): filter the visible playlist and play the chosen track.

use egui::{Event, Id, InputState, Key, Modal, Modifiers, RichText, TextStyle, TextWrapMode, vec2};

use crate::app::{App, JumpState, ScrollMode};
use crate::library::Track;
use crate::playlist::Move;
use crate::ui::{search, settings, widgets};

const MAX_SHOWN: usize = 200;
const LIST_H: f32 = 360.0;
/// The keys of the dialog, shown under Enqueue.
const HINT: &str =
    "Enter play · Ctrl+Enter enqueue · Esc close · ↑↓ PgUp PgDn Ctrl+Home/End select";

/// The first `MAX_SHOWN` rows matching `query`, and how many match in all.
fn hits(tracks: &[Track], query: &str) -> (Vec<usize>, usize) {
    let terms = search::terms(query);
    // Every row matches: no name has to be read.
    if terms.is_empty() {
        return ((0..tracks.len().min(MAX_SHOWN)).collect(), tracks.len());
    }
    let mut found = tracks
        .iter()
        .enumerate()
        .filter(|(_, t)| search::matches(&terms, &t.display_name().to_lowercase()))
        .map(|(i, _)| i);
    let shown: Vec<usize> = found.by_ref().take(MAX_SHOWN).collect();
    let total = shown.len() + found.count();
    (shown, total)
}

/// Recompute `jump.hits` only when the active playlist, its length or the query changed.
fn refresh_hits(jump: &mut JumpState, active: usize, tracks: &[Track]) {
    let fresh = jump
        .hits_key
        .as_ref()
        .is_some_and(|(a, n, q)| *a == active && *n == tracks.len() && *q == jump.query);
    if !fresh {
        (jump.hits, jump.total) = hits(tracks, &jump.query);
        jump.hits_key = Some((active, tracks.len(), jump.query.clone()));
    }
}

/// Keep the cursor on a hit row (0 when there are none).
fn clamp_cursor(cursor: usize, hits: &[usize]) -> usize {
    cursor.min(hits.len().saturating_sub(1))
}

/// Playlist row Enter plays: the hit under the cursor.
fn row_at_cursor(hits: &[usize], cursor: usize) -> Option<usize> {
    hits.get(cursor).copied()
}

/// One cursor step over `len` hits by `Move::target`; an empty list gives 0.
fn step_cursor(cursor: usize, len: usize, mv: Move, page: usize) -> usize {
    mv.target(Some(cursor), len, page).unwrap_or(0)
}

/// Take every Enter with `modifiers` out of the input. True when one of them is a press of its
/// own: a held key that repeats is consumed and does nothing.
fn take_enter(i: &mut InputState, modifiers: Modifiers) -> bool {
    let fresh = i.events.iter().any(|e| {
        matches!(e, Event::Key { key: Key::Enter, pressed: true, repeat: false, modifiers: m, .. }
            if m.matches_logically(modifiers))
    });
    i.consume_key(modifiers, Key::Enter) && fresh
}

/// Height of the hit list and of one row with its gap, for a dialog `width` wide.
fn list_heights(ctx: &egui::Context, width: f32) -> (f32, f32) {
    let s = ctx.global_style();
    let font = |style: TextStyle| style.resolve(&s);
    let (mono_h, body_h, small_h) = ctx.fonts_mut(|f| {
        let mut hint = |style| {
            let galley = f.layout(HINT.into(), font(style), s.visuals.text_color(), width);
            galley.size().y
        };
        let (body_h, small_h) = (hint(TextStyle::Body), hint(TextStyle::Small));
        // The height of a laid out line, which egui rounds, unlike `row_height`.
        let mono = f.layout_no_wrap(
            "0".into(),
            font(TextStyle::Monospace),
            s.visuals.text_color(),
        );
        (mono.size().y, body_h, small_h)
    });
    let row_h = s
        .spacing
        .interact_size
        .y
        .max(mono_h + 2.0 * s.spacing.button_padding.y);
    // `room` allows for a small hint, so the list gives up what the normal size adds.
    let list_h = LIST_H.min(settings::room(ctx).y) - (body_h - small_h);
    (list_h.max(row_h), row_h + s.spacing.item_spacing.y)
}

pub fn show(app: &mut App, ctx: &egui::Context) {
    let Some(jump) = &mut app.ui.modals.jump else {
        return;
    };
    let theme = app.theme.clone();
    let pl = &app.playlists[app.active];
    refresh_hits(jump, app.active, &pl.tracks);
    let hits = jump.hits.clone();
    let total = jump.total;

    let width = 480f32.min(settings::room(ctx).x);
    let (list_h, pitch) = list_heights(ctx, width);
    // No gap is needed below the last row in view.
    let gap = ctx.global_style().spacing.item_spacing.y;
    let page = (((list_h + gap) / pitch) as usize).max(1);
    let (up, down, page_up, page_down, first, last, ctrl_enter, enter) = ctx.input_mut(|i| {
        (
            i.consume_key(egui::Modifiers::NONE, Key::ArrowUp),
            i.consume_key(egui::Modifiers::NONE, Key::ArrowDown),
            i.consume_key(egui::Modifiers::NONE, Key::PageUp),
            i.consume_key(egui::Modifiers::NONE, Key::PageDown),
            i.consume_key(egui::Modifiers::CTRL, Key::Home),
            i.consume_key(egui::Modifiers::CTRL, Key::End),
            take_enter(i, Modifiers::CTRL),
            take_enter(i, Modifiers::NONE),
        )
    });
    let moves = [
        (up, Move::By(-1)),
        (down, Move::By(1)),
        (page_up, Move::Page(-1)),
        (page_down, Move::Page(1)),
        (first, Move::First),
        (last, Move::Last),
    ];
    let moved = moves.iter().any(|(fired, _)| *fired);
    for (fired, mv) in moves {
        if fired {
            jump.cursor = step_cursor(jump.cursor, hits.len(), mv, page);
        }
    }
    jump.cursor = clamp_cursor(jump.cursor, &hits);
    // In the opening frame Enter is the one that pressed a button to open the dialog.
    let (ctrl_enter, enter) = (ctrl_enter && !jump.focus, enter && !jump.focus);

    let queue_pos: Vec<Option<usize>> = hits.iter().map(|&i| pl.queue_pos(i)).collect();
    let highlighted = row_at_cursor(&hits, jump.cursor);
    let mut queued = if ctrl_enter { highlighted } else { None };
    let mut chosen = if enter { highlighted } else { None };
    let resp = Modal::new(Id::new("jump")).show(ctx, |ui| {
        ui.set_width(width);
        super::widgets::title(ui, "Jump to file");
        let te = ui.add(
            egui::TextEdit::singleline(&mut jump.query)
                .hint_text("type to filter…")
                .desired_width(f32::INFINITY),
        );
        if jump.focus {
            te.request_focus();
            jump.focus = false;
        }
        let typed = te.changed();
        if typed {
            jump.cursor = 0;
        }
        let area = egui::ScrollArea::vertical()
            .max_height(list_h)
            .min_scrolled_height(list_h)
            .auto_shrink([false, false]);
        widgets::scroll_body(ui, &theme, area, |ui| {
            ui.style_mut().wrap_mode = Some(TextWrapMode::Truncate);
            for (n, &i) in hits.iter().enumerate() {
                let t = &pl.tracks[i];
                let sel = n == jump.cursor;
                let name = t.display_name();
                let name = widgets::one_line(&name);
                let text = RichText::new(format!("{}. {name}", i + 1)).monospace();
                let size = vec2(ui.available_width(), 0.0);
                // egui shortens only the first text, so the queue mark stays whole.
                let r = match queue_pos[n] {
                    Some(k) => {
                        let tag = RichText::new(format!("[{}]", k + 1)).monospace();
                        let atoms = (text, egui::Atom::grow(), tag);
                        widgets::steady_selectable_min(ui, sel, atoms, size)
                    }
                    None => widgets::steady_selectable_min(ui, sel, text, size),
                };
                if sel && (moved || typed) {
                    r.scroll_to_me(None);
                }
                // A button has no tooltip of its own for a cut text. It is wider than the row
                // when all of it does not fit.
                let cut = r
                    .intrinsic_size()
                    .is_some_and(|s| s.x > r.rect.width() + 0.5);
                let r = if cut {
                    r.on_hover_text(name.as_ref())
                } else {
                    r
                };
                if r.clicked() {
                    chosen = Some(i);
                }
            }
        });
        ui.horizontal(|ui| {
            if ui.button("Enqueue").clicked() {
                queued = highlighted;
                te.request_focus();
            }
            if total > hits.len() {
                let count = format!("{} of {total} shown", hits.len());
                let count = RichText::new(count).color(theme.text_dim);
                ui.add(egui::Label::new(count).truncate());
            }
        });
        ui.label(RichText::new(HINT).color(theme.text_dim));
    });
    let close = resp.should_close();
    if let Some(i) = queued {
        app.enqueue_row(i);
    }
    if let Some(i) = chosen {
        app.ui.modals.jump = None;
        app.play_index(app.active, i);
        app.ui.scroll_to = Some((i, ScrollMode::Third));
    } else if close {
        app.ui.modals.jump = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::playlist::cursor_cases::D21_CASES;

    fn track(n: usize, artist: &str, title: &str) -> Track {
        Track {
            path: format!("/m/{n}.mp3").into(),
            artist: Some(artist.into()),
            title: Some(title.into()),
            ..Default::default()
        }
    }

    #[test]
    fn hits_match_cyrillic_terms() {
        let tracks = vec![
            track(0, "Кино", "Звезда по имени Солнце"),
            track(1, "КИНО", "Группа крови"),
            track(2, "Аквариум", "Город золотой"),
        ];
        assert_eq!(hits(&tracks, "КИНО звез"), (vec![0], 1));
        assert_eq!(hits(&tracks, "кино"), (vec![0, 1], 2));
        assert_eq!(hits(&tracks, ""), (vec![0, 1, 2], 3));
    }

    #[test]
    fn hits_cap_at_max_shown() {
        let tracks: Vec<Track> = (0..201).map(|n| track(n, "a", "t")).collect();
        for query in ["t", ""] {
            let (h, total) = hits(&tracks, query);
            assert_eq!((h.len(), total), (MAX_SHOWN, 201), "{query:?}");
            assert_eq!(h.last(), Some(&199), "{query:?}");
        }
    }

    #[test]
    fn step_cursor_keys() {
        assert_eq!(step_cursor(0, 50, Move::Page(1), 10), 9);
        assert_eq!(step_cursor(45, 50, Move::Page(1), 10), 49);
        assert_eq!(step_cursor(5, 50, Move::Page(-1), 10), 0);
        assert_eq!(step_cursor(7, 50, Move::First, 10), 0);
        assert_eq!(step_cursor(7, 50, Move::Last, 10), 49);
        assert_eq!(step_cursor(0, 50, Move::By(-1), 10), 0);
        assert_eq!(step_cursor(3, 0, Move::Last, 10), 0);
        assert_eq!(step_cursor(0, 50, Move::Page(1), 1), 1);
    }

    #[test]
    fn d21_cursor_table_jump() {
        // The jump cursor always exists, so rows without one do not apply.
        for &(from, n, mv, page, expected) in D21_CASES {
            let Some(f) = from else { continue };
            assert_eq!(
                step_cursor(f, n, mv, page),
                expected.unwrap_or(0),
                "{:?}",
                (from, n, mv, page)
            );
        }
    }

    #[test]
    fn refresh_hits_reuses_the_cache() {
        let mut tracks = vec![
            track(0, "Кино", "A"),
            track(1, "Кино", "B"),
            track(2, "Z", "C"),
        ];
        let mut jump = JumpState {
            query: "кино".into(),
            ..Default::default()
        };
        refresh_hits(&mut jump, 0, &tracks);
        assert_eq!((&jump.hits[..], jump.total), (&[0, 1][..], 2));
        tracks[1].title = Some("B".into());
        tracks[1].artist = Some("Other".into());
        refresh_hits(&mut jump, 0, &tracks);
        assert_eq!((&jump.hits[..], jump.total), (&[0, 1][..], 2));
        jump.invalidate();
        refresh_hits(&mut jump, 0, &tracks);
        assert_eq!((&jump.hits[..], jump.total), (&[0][..], 1));
    }

    fn playlist(tracks: Vec<Track>) -> crate::playlist::Playlist {
        let mut pl = crate::playlist::Playlist::new("t");
        pl.add(tracks);
        pl
    }

    #[test]
    fn jump_hits_follow_appended_rows() {
        let mut pl = playlist(vec![
            track(0, "Кино", "A"),
            track(1, "Кино", "B"),
            track(2, "Z", "C"),
        ]);
        let mut jump = JumpState {
            query: "кино".into(),
            ..Default::default()
        };
        refresh_hits(&mut jump, 0, &pl.tracks);
        assert_eq!(jump.hits, [0, 1]);
        pl.add([track(3, "Кино", "Кукушка")]);
        refresh_hits(&mut jump, 0, &pl.tracks);
        assert_eq!(jump.hits, [0, 1, 3]);
    }

    #[test]
    fn jump_hits_follow_removed_rows() {
        let mut pl = playlist(vec![
            track(0, "Кино", "A"),
            track(1, "Z", "B"),
            track(2, "Кино", "Кукушка"),
        ]);
        let mut jump = JumpState {
            query: "кино".into(),
            ..Default::default()
        };
        refresh_hits(&mut jump, 0, &pl.tracks);
        assert_eq!(jump.hits, [0, 2]);
        jump.cursor = 1;
        pl.remove(&std::collections::BTreeSet::from([0]));
        refresh_hits(&mut jump, 0, &pl.tracks);
        assert!(jump.hits.iter().all(|&i| i < pl.len()));
        jump.cursor = clamp_cursor(jump.cursor, &jump.hits);
        let row = row_at_cursor(&jump.hits, jump.cursor).expect("a hit under the cursor");
        assert_eq!(pl.tracks[row].title.as_deref(), Some("Кукушка"));
    }

    #[test]
    fn jump_hits_follow_refreshed_entries() {
        let mut pl = playlist(vec![
            track(0, "Кино", "A"),
            track(1, "Кино", "B"),
            track(2, "Z", "C"),
        ]);
        let mut jump = JumpState {
            query: "кино".into(),
            ..Default::default()
        };
        refresh_hits(&mut jump, 0, &pl.tracks);
        assert_eq!(jump.hits, [0, 1]);
        pl.tracks[2].artist = Some("Кино".into());
        jump.invalidate();
        refresh_hits(&mut jump, 0, &pl.tracks);
        assert_eq!(jump.hits, [0, 1, 2]);
    }

    #[test]
    fn jump_hits_follow_active_playlist() {
        let pls = [
            playlist(vec![track(0, "Кино", "A"), track(1, "Z", "B")]),
            playlist(vec![track(0, "Z", "A"), track(1, "Кино", "B")]),
        ];
        let mut jump = JumpState {
            query: "кино".into(),
            ..Default::default()
        };
        refresh_hits(&mut jump, 0, &pls[0].tracks);
        assert_eq!(jump.hits, [0]);
        refresh_hits(&mut jump, 1, &pls[1].tracks);
        assert_eq!(jump.hits, [1]);
    }
}
