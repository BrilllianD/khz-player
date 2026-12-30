//! Library row selection: a set of stable keys, the anchor, the cursor and
//! the one-step snapshot a double click restores.

use std::collections::HashSet;

use crate::config::LibraryView;
use crate::playlist::ClickMods;

use super::library_panel::Cache;

/// A selectable library row. Group ids are stable across rebuilds of one
/// library generation; track indices are stable for the whole generation, and
/// [`Selection::remap`] moves them to the next one.
/// Group ids are unique within one tree, not across views, so the view that
/// built the id is part of the key.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Key {
    Group(LibraryView, String),
    Track(usize),
}

#[derive(Debug, Default)]
pub struct Selection {
    set: HashSet<Key>,
    anchor: Option<Key>,
    cursor: Option<Key>,
    /// The multi-key set a plain click collapsed, restored by a double click.
    before: Option<HashSet<Key>>,
}

impl Selection {
    /// Moves every track key to the index `to` gives for it in a new library;
    /// a track with none is gone. Group keys stay.
    pub fn remap(&mut self, to: impl Fn(usize) -> Option<usize>) {
        let key = |k: Key| match k {
            Key::Track(i) => to(i).map(Key::Track),
            group => Some(group),
        };
        self.set = std::mem::take(&mut self.set)
            .into_iter()
            .filter_map(key)
            .collect();
        self.anchor = self.anchor.take().and_then(key);
        self.cursor = self.cursor.take().and_then(key);
        // A double click restores only a multi-key set.
        self.before = self
            .before
            .take()
            .map(|set| set.into_iter().filter_map(key).collect::<HashSet<_>>())
            .filter(|set| set.len() > 1);
    }

    pub fn is_empty(&self) -> bool {
        self.set.is_empty()
    }

    pub fn len(&self) -> usize {
        self.set.len()
    }

    /// True when at least two selected keys name a row of the current tree.
    /// Keys hidden by the search or absent from the view do not count.
    pub fn multi(&self, cache: &Cache) -> bool {
        self.set
            .iter()
            .filter(|k| cache.resolves(k))
            .nth(1)
            .is_some()
    }

    pub fn contains(&self, k: &Key) -> bool {
        self.set.contains(k)
    }

    pub fn cursor(&self) -> Option<&Key> {
        self.cursor.as_ref()
    }

    /// Position of the cursor in `keys` (the visible lines), `None` when it is
    /// absent or hidden.
    pub fn cursor_pos(&self, keys: &[Key]) -> Option<usize> {
        let cursor = self.cursor.as_ref()?;
        keys.iter().position(|k| k == cursor)
    }

    /// Click on visible line `pos`; out of range does nothing.
    pub fn click(&mut self, keys: &[Key], pos: usize, mods: ClickMods) {
        let Some(key) = keys.get(pos) else {
            return;
        };
        let key = key.clone();
        let anchor_pos = self
            .anchor
            .as_ref()
            .and_then(|a| keys.iter().position(|k| k == a));
        self.cursor = Some(key.clone());
        if mods.shift
            && let Some(a) = anchor_pos
        {
            let (lo, hi) = (a.min(pos), a.max(pos));
            if !mods.ctrl {
                self.set.clear();
            }
            self.set.extend(keys[lo..=hi].iter().cloned());
            self.before = None;
        } else if mods.ctrl {
            if !self.set.remove(&key) {
                self.set.insert(key.clone());
            }
            self.anchor = Some(key);
            self.before = None;
        } else {
            let old = std::mem::take(&mut self.set);
            self.before = (old.len() > 1 && old.contains(&key)).then_some(old);
            self.set.insert(key.clone());
            self.anchor = Some(key);
        }
    }

    /// Keyboard move for 17b: `pos` clamped to `keys.len() - 1`; `extend`
    /// applies the Shift rule. Empty `keys` does nothing.
    pub fn set_cursor(&mut self, keys: &[Key], pos: usize, extend: bool) {
        if keys.is_empty() {
            return;
        }
        let pos = pos.min(keys.len() - 1);
        self.click(
            keys,
            pos,
            ClickMods {
                ctrl: false,
                shift: extend,
            },
        );
        self.before = None;
    }

    /// Ctrl+A for 17b: every visible key, anchor first, cursor last.
    pub fn select_all(&mut self, keys: &[Key]) {
        self.set = keys.iter().cloned().collect();
        self.anchor = keys.first().cloned();
        self.cursor = keys.last().cloned();
        self.before = None;
    }

    /// Restores the set a plain click just collapsed, when it held `k`; true
    /// when `k` is then part of a selection of more than one key.
    pub fn double_click(&mut self, k: &Key) -> bool {
        if let Some(before) = self.before.take()
            && before.contains(k)
        {
            self.set = before;
            return self.set.len() > 1;
        }
        false
    }

    /// C8 expansion: library indices of every selected row in display order,
    /// each index once.
    pub fn tracks(&self, cache: &Cache) -> Vec<usize> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for row in cache.all_rows() {
            if !self.contains(&cache.key(row)) {
                continue;
            }
            for i in cache.row_tracks(row) {
                if seen.insert(i) {
                    out.push(i);
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::LibraryView;
    use crate::library::Track;
    use crate::ui::library_panel::{Row, Spec, refresh};

    /// One album track; the artist and album embed the sort order the tree uses.
    fn album_track(artist: &str, album: &str, no: u32, title: &str) -> Track {
        Track {
            path: format!("/m/{artist}/{album}/{no}.mp3").into(),
            artist: Some(artist.into()),
            album: Some(album.into()),
            track_no: Some(no),
            title: Some(title.into()),
            year: Some(2000),
            ..Default::default()
        }
    }

    fn keys() -> Vec<Key> {
        (0..6).map(Key::Track).collect()
    }

    fn ctrl() -> ClickMods {
        ClickMods {
            ctrl: true,
            shift: false,
        }
    }

    fn shift() -> ClickMods {
        ClickMods {
            ctrl: false,
            shift: true,
        }
    }

    fn set(sel: &Selection) -> Vec<usize> {
        (0..6).filter(|&i| sel.contains(&Key::Track(i))).collect()
    }

    #[test]
    fn plain_click_selects_one() {
        let k = keys();
        let mut sel = Selection::default();
        sel.click(&k, 2, ClickMods::default());
        assert_eq!(sel.len(), 1);
        assert_eq!(set(&sel), [2]);
        assert_eq!(sel.cursor(), Some(&k[2]));
        assert_eq!(sel.cursor_pos(&k), Some(2));
    }

    #[test]
    fn ctrl_click_toggles_and_moves_anchor() {
        let k = keys();
        let mut sel = Selection::default();
        sel.click(&k, 1, ClickMods::default());
        sel.click(&k, 4, ctrl());
        assert_eq!(set(&sel), [1, 4]);
        assert_eq!(sel.cursor(), Some(&k[4]));
        sel.click(&k, 4, ctrl());
        assert_eq!(set(&sel), [1]);
    }

    #[test]
    fn shift_click_selects_range_both_directions() {
        let k = keys();
        let mut sel = Selection::default();
        sel.click(&k, 4, ClickMods::default());
        sel.click(&k, 1, shift());
        assert_eq!(set(&sel), [1, 2, 3, 4]);
        sel.click(&k, 1, ClickMods::default());
        sel.click(&k, 4, shift());
        assert_eq!(set(&sel), [1, 2, 3, 4], "the range works from either end");
    }

    #[test]
    fn ctrl_shift_extends() {
        let k = keys();
        let mut sel = Selection::default();
        sel.click(&k, 2, ClickMods::default());
        sel.click(
            &k,
            4,
            ClickMods {
                ctrl: true,
                shift: true,
            },
        );
        assert_eq!(set(&sel), [2, 3, 4], "earlier keys are kept");
    }

    #[test]
    fn shift_without_visible_anchor_is_plain() {
        let mut k = keys();
        k.push(Key::Track(9));
        let mut sel = Selection::default();
        sel.click(&k, 6, ctrl());
        assert_eq!(sel.cursor(), Some(&Key::Track(9)));
        let visible = keys();
        sel.click(&visible, 2, shift());
        assert_eq!(set(&sel), [2]);
        assert_eq!(sel.cursor(), Some(&visible[2]));
    }

    #[test]
    fn double_click_restores_collapsed_selection() {
        let k = keys();
        let mut sel = Selection::default();
        sel.click(&k, 1, ClickMods::default());
        sel.click(&k, 3, ctrl());
        sel.click(&k, 3, ClickMods::default());
        assert_eq!(sel.len(), 1, "the first click collapses the selection");
        assert!(sel.double_click(&k[3]));
        assert_eq!(set(&sel), [1, 3]);

        // A plain click on a key outside the old set leaves nothing to restore.
        sel.click(&k, 5, ClickMods::default());
        assert!(!sel.double_click(&k[5]));
        assert_eq!(set(&sel), [5]);

        // A Ctrl toggle never arms a restore.
        sel.click(&k, 1, ctrl());
        assert_eq!(set(&sel), [1, 5]);
        sel.click(&k, 1, ctrl());
        assert_eq!(set(&sel), [5]);
        assert!(!sel.double_click(&k[1]), "a Ctrl toggle leaves no restore");
    }

    #[test]
    fn set_cursor_clamps_and_extends() {
        let k = keys();
        let mut sel = Selection::default();
        sel.click(&k, 1, ClickMods::default());
        sel.set_cursor(&k, 99, false);
        assert_eq!(set(&sel), [5], "the position clamps to the last line");
        assert_eq!(sel.cursor(), Some(&k[5]));

        sel.click(&k, 1, ClickMods::default());
        sel.set_cursor(&k, 3, true);
        assert_eq!(set(&sel), [1, 2, 3]);

        let empty: Vec<Key> = Vec::new();
        sel.set_cursor(&empty, 3, false);
        assert_eq!(set(&sel), [1, 2, 3], "empty keys is a no-op");
    }

    #[test]
    fn set_cursor_drops_a_pending_double_click_restore() {
        let k = keys();
        let mut sel = Selection::default();
        sel.click(&k, 1, ClickMods::default());
        sel.click(&k, 3, ctrl());
        // A plain click on 3 would arm the restore; set_cursor must not.
        sel.set_cursor(&k, 3, false);
        assert!(!sel.double_click(&k[3]), "set_cursor drops the restore");
        assert_eq!(set(&sel), [3]);
    }

    #[test]
    fn select_all_sets_anchor_first_cursor_last() {
        let k = keys();
        let mut sel = Selection::default();
        sel.select_all(&k);
        assert_eq!(sel.len(), 6);
        assert_eq!(sel.anchor, Some(k[0].clone()));
        assert_eq!(sel.cursor(), Some(&k[5]));
        assert_eq!(sel.cursor_pos(&k), Some(5));
    }

    #[test]
    fn remap_moves_every_key() {
        let group = Key::Group(LibraryView::ArtistAlbum, "g".into());
        let tracks = |ids: &[usize]| ids.iter().map(|&i| Key::Track(i)).collect::<HashSet<_>>();
        let with_group = |ids: &[usize]| {
            let mut set = tracks(ids);
            set.insert(group.clone());
            set
        };
        let mut sel = Selection {
            set: with_group(&[1, 2, 3]),
            anchor: Some(Key::Track(2)),
            cursor: Some(Key::Track(1)),
            before: Some(tracks(&[1, 2, 3])),
        };
        // Track 3 is gone, the others moved.
        let to = |i| match i {
            1 => Some(5),
            2 => Some(1),
            5 => Some(0),
            _ => None,
        };
        sel.remap(to);
        assert_eq!(sel.set, with_group(&[5, 1]));
        assert_eq!(sel.anchor, Some(Key::Track(1)));
        assert_eq!(sel.cursor, Some(Key::Track(5)));
        assert_eq!(sel.before, Some(tracks(&[5, 1])));

        // One key left of `before` is nothing to restore.
        sel.remap(|i| (i == 5).then_some(5));
        assert_eq!(sel.set, with_group(&[5]));
        assert_eq!(sel.anchor, None);
        assert_eq!(sel.cursor, Some(Key::Track(5)));
        assert_eq!(sel.before, None);
    }

    fn aa() -> Spec<'static> {
        Spec::default()
    }

    /// Three artists with two albums each, inserted in reverse alphabetical
    /// order so that library indices run opposite to the Artist Album tree.
    fn reversed_artists() -> Vec<Track> {
        vec![
            album_track("Zed", "Z1", 1, "z1a"),
            album_track("Zed", "Z1", 2, "z1b"),
            album_track("Zed", "Z2", 1, "z2a"),
            album_track("Zed", "Z2", 2, "z2b"),
            album_track("Mid", "M1", 1, "m1a"),
            album_track("Mid", "M1", 2, "m1b"),
            album_track("Mid", "M2", 1, "m2a"),
            album_track("Mid", "M2", 2, "m2b"),
            album_track("Alpha", "A1", 1, "a1a"),
            album_track("Alpha", "A1", 2, "a1b"),
            album_track("Alpha", "A2", 1, "a2a"),
            album_track("Alpha", "A2", 2, "a2b"),
            album_track("Alpha", "A2", 3, "a2c"),
        ]
    }

    fn open_every_group(c: &mut Cache) {
        for row in c.all_rows() {
            if matches!(row, Row::Group(_)) {
                c.toggle(row, false);
            }
        }
    }

    /// A group row whose subtree is exactly `tracks`, in display order.
    fn group_with_tracks(c: &Cache, tracks: &[usize]) -> Row {
        c.all_rows()
            .into_iter()
            .find(|&row| matches!(row, Row::Group(_)) && c.row_tracks(row) == tracks)
            .unwrap_or_else(|| panic!("no group with tracks {tracks:?}"))
    }

    fn click_row(c: &mut Cache, keys: &[Key], row: Row, mods: ClickMods) {
        let key = c.key(row);
        let pos = keys
            .iter()
            .position(|k| k == &key)
            .unwrap_or_else(|| panic!("row {row:?} is not a visible line"));
        c.sel.click(keys, pos, mods);
    }

    fn is_subsequence(sub: &[usize], full: &[usize]) -> bool {
        let mut full = full.iter();
        sub.iter().all(|x| full.any(|y| y == x))
    }

    #[test]
    fn mixed_selection_adds_in_display_order_once() {
        let lib = reversed_artists();
        let mut c = Cache::default();
        refresh(&mut c, &lib, 1, "", &aa());
        open_every_group(&mut c);
        let keys = c.line_keys(false);
        assert_eq!(keys.len(), c.all_rows().len(), "every group is open");

        // Ctrl+clicked in an order that is neither library nor tree order.
        let clicked = [
            Row::Track(3),                              // last artist
            group_with_tracks(&c, &[10, 11, 12]),       // first artist, second album
            group_with_tracks(&c, &[8, 9, 10, 11, 12]), // first artist
            Row::Track(10),                             // inside the second album
            Row::Track(7),                              // middle artist
        ];
        for row in clicked {
            click_row(&mut c, &keys, row, ctrl());
        }

        let expected = [8, 9, 10, 11, 12, 7, 3];
        let got = c.sel.tracks(&c);
        assert_eq!(got, expected, "display order, not click or library order");
        let mut unique = got.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), got.len(), "no track is added twice");
        assert!(
            is_subsequence(&got, &c.shown()),
            "the added list is a subsequence of the tree order"
        );
    }

    #[test]
    fn range_selection_in_folder_tree_follows_lines() {
        let lib: Vec<Track> = [
            "/m/x.mp3",
            "/m/a/1.mp3",
            "/m/a/2.mp3",
            "/m/a/b/1.mp3",
            "/m/b/1.mp3",
            "/m/b/sub/1.mp3",
        ]
        .iter()
        .map(|p| Track::from_path((*p).into()))
        .collect();
        let roots = [std::path::PathBuf::from("/m")];
        let spec = Spec {
            view: LibraryView::FolderTree,
            roots: &roots,
            ..Spec::default()
        };
        let mut c = Cache::default();
        refresh(&mut c, &lib, 1, "", &spec);
        open_every_group(&mut c);
        let keys = c.line_keys(false);
        assert_eq!(keys.len(), c.all_rows().len(), "every folder is open");

        c.sel.click(&keys, 0, ClickMods::default());
        c.sel.click(&keys, keys.len() - 1, shift());
        assert_eq!(
            c.sel.tracks(&c),
            c.shown(),
            "the full range adds every shown track once"
        );

        let subfolder = group_with_tracks(&c, &[3]);
        click_row(&mut c, &keys, subfolder, ctrl());
        assert!(
            !c.sel.contains(&c.key(subfolder)),
            "the Ctrl click deselects the subfolder"
        );
        let got = c.sel.tracks(&c);
        assert_eq!(
            got,
            c.shown(),
            "the selected parent still covers the subfolder"
        );
        assert_eq!(
            got.iter().filter(|&&i| i == 3).count(),
            1,
            "the subfolder's track appears once"
        );
    }

    #[test]
    fn selection_tracks_after_view_switch() {
        let lib = reversed_artists();
        let mut c = Cache::default();
        refresh(&mut c, &lib, 1, "", &aa());
        open_every_group(&mut c);
        let keys = c.line_keys(false);
        let first_artist = group_with_tracks(&c, &[8, 9, 10, 11, 12]);
        click_row(&mut c, &keys, first_artist, ClickMods::default());
        click_row(&mut c, &keys, Row::Track(2), ctrl());
        assert_eq!(c.sel.tracks(&c), [8, 9, 10, 11, 12, 2]);

        let list = Spec {
            view: LibraryView::TrackList,
            ..Spec::default()
        };
        refresh(&mut c, &lib, 1, "", &list);
        assert_eq!(
            c.sel.tracks(&c),
            [2],
            "the group id is absent from the flat list"
        );

        refresh(&mut c, &lib, 1, "", &aa());
        assert_eq!(
            c.sel.tracks(&c),
            [8, 9, 10, 11, 12, 2],
            "back in the tree both resolve in display order"
        );
    }
}
