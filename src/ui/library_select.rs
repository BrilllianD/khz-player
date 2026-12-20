//! Library row selection: a set of stable keys, the anchor, the cursor and
//! the one-step snapshot a double click restores.

use std::collections::HashSet;

use crate::playlist::ClickMods;

use super::library_panel::Cache;

/// A selectable library row. Group ids are stable across rebuilds of one
/// library generation; track indices are stable for the whole generation.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Key {
    Group(String),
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
    pub fn clear(&mut self) {
        self.set.clear();
        self.anchor = None;
        self.cursor = None;
        self.before = None;
    }

    pub fn is_empty(&self) -> bool {
        self.set.is_empty()
    }

    pub fn len(&self) -> usize {
        self.set.len()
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
}
