//! "Jump to file" (J): filter the visible playlist and play the chosen track.

use egui::{Id, Key, Modal, RichText};

use crate::app::{App, JumpState};
use crate::library::Track;
use crate::ui::playlist_panel::ScrollMode;
use crate::ui::search;

const MAX_SHOWN: usize = 200;

fn hits(tracks: &[Track], query: &str) -> Vec<usize> {
    let terms = search::terms(query);
    tracks
        .iter()
        .enumerate()
        .filter(|(_, t)| search::matches(&terms, &t.display_name().to_lowercase()))
        .map(|(i, _)| i)
        .take(MAX_SHOWN)
        .collect()
}

/// Recompute `jump.hits` only when the active playlist, its length or the query changed.
fn refresh_hits(jump: &mut JumpState, active: usize, tracks: &[Track]) {
    let fresh = jump
        .hits_key
        .as_ref()
        .is_some_and(|(a, n, q)| *a == active && *n == tracks.len() && *q == jump.query);
    if !fresh {
        jump.hits = hits(tracks, &jump.query);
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

pub fn show(app: &mut App, ctx: &egui::Context) {
    let Some(jump) = &mut app.ui.jump else {
        return;
    };
    let theme = app.theme.clone();
    let pl = &app.playlists[app.active];
    refresh_hits(jump, app.active, &pl.tracks);
    let hits = jump.hits.clone();

    let (up, down, ctrl_enter, enter) = ctx.input_mut(|i| {
        (
            i.consume_key(egui::Modifiers::NONE, Key::ArrowUp),
            i.consume_key(egui::Modifiers::NONE, Key::ArrowDown),
            i.consume_key(egui::Modifiers::CTRL, Key::Enter),
            i.consume_key(egui::Modifiers::NONE, Key::Enter),
        )
    });
    if up {
        jump.cursor = jump.cursor.saturating_sub(1);
    }
    if down {
        jump.cursor = clamp_cursor(jump.cursor + 1, &hits);
    }
    jump.cursor = clamp_cursor(jump.cursor, &hits);

    let queue_pos: Vec<Option<usize>> = hits.iter().map(|&i| pl.queue_pos(i)).collect();
    let highlighted = row_at_cursor(&hits, jump.cursor);
    let mut queued = if ctrl_enter { highlighted } else { None };
    let mut chosen = if enter { highlighted } else { None };
    let resp = Modal::new(Id::new("jump")).show(ctx, |ui| {
        ui.set_width(480.0);
        ui.label(RichText::new("Jump to file").strong());
        let te = ui.add(
            egui::TextEdit::singleline(&mut jump.query)
                .hint_text("type to filter…")
                .desired_width(f32::INFINITY),
        );
        if jump.focus {
            te.request_focus();
            jump.focus = false;
        }
        if te.changed() {
            jump.cursor = 0;
        }
        egui::ScrollArea::vertical()
            .max_height(360.0)
            .min_scrolled_height(360.0)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (n, &i) in hits.iter().enumerate() {
                    let t = &pl.tracks[i];
                    let sel = n == jump.cursor;
                    let tag = queue_pos[n]
                        .map(|k| format!(" [{}]", k + 1))
                        .unwrap_or_default();
                    let r = ui.selectable_label(
                        sel,
                        RichText::new(format!("{}. {}{}", i + 1, t.display_name(), tag))
                            .monospace()
                            .color(if sel { theme.text_bright } else { theme.text }),
                    );
                    if sel && (up || down) {
                        r.scroll_to_me(None);
                    }
                    if r.clicked() {
                        chosen = Some(i);
                    }
                }
            });
        if ui.button("Enqueue").clicked() {
            queued = highlighted;
            te.request_focus();
        }
        ui.label(
            RichText::new("Enter play · Ctrl+Enter enqueue · Esc close · ↑↓ select")
                .small()
                .color(theme.text_dim),
        );
    });
    let close = resp.should_close();
    if let Some(i) = queued {
        app.enqueue_row(i);
    }
    if let Some(i) = chosen {
        app.ui.jump = None;
        app.play_index(app.active, i);
        app.ui.scroll_to = Some((i, ScrollMode::Third));
    } else if close {
        app.ui.jump = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(hits(&tracks, "КИНО звез"), [0]);
        assert_eq!(hits(&tracks, "кино"), [0, 1]);
        assert_eq!(hits(&tracks, ""), [0, 1, 2]);
    }

    #[test]
    fn hits_cap_at_max_shown() {
        let tracks: Vec<Track> = (0..201).map(|n| track(n, "a", "t")).collect();
        let h = hits(&tracks, "t");
        assert_eq!(h.len(), MAX_SHOWN);
        assert_eq!(h.last(), Some(&199));
        assert_eq!(hits(&tracks, "").len(), MAX_SHOWN);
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
        assert_eq!(jump.hits, [0, 1]);
        tracks[1].title = Some("B".into());
        tracks[1].artist = Some("Other".into());
        refresh_hits(&mut jump, 0, &tracks);
        assert_eq!(jump.hits, [0, 1]);
        jump.invalidate();
        refresh_hits(&mut jump, 0, &tracks);
        assert_eq!(jump.hits, [0]);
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
