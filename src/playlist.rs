use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use rand::seq::SliceRandom;
use serde::{Deserialize, Serialize};

use crate::library::{Track, group_key};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Repeat {
    #[default]
    Off,
    All,
    One,
}

impl Repeat {
    pub fn cycle(self) -> Self {
        match self {
            Repeat::Off => Repeat::All,
            Repeat::All => Repeat::One,
            Repeat::One => Repeat::Off,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Repeat::Off => "REP",
            Repeat::All => "REP ALL",
            Repeat::One => "REP 1",
        }
    }
}

/// A keyboard cursor step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Move {
    By(isize),
    Page(isize),
    First,
    Last,
}

impl Move {
    /// Row reached from `from` in a list of `n` rows; `page` is the rows in
    /// view. Without a cursor, `Last` goes to the last row and every other
    /// move to the first. `None` for an empty list.
    pub fn target(self, from: Option<usize>, n: usize, page: usize) -> Option<usize> {
        if n == 0 {
            return None;
        }
        let Some(f) = from else {
            return Some(if self == Move::Last { n - 1 } else { 0 });
        };
        let f = f.min(n - 1);
        // Saturating, so a huge step lands on the first or last row.
        let clamp = |d: isize| f.saturating_add_signed(d).min(n - 1);
        Some(match self {
            Move::By(d) => clamp(d),
            Move::Page(d) => {
                let step = page.saturating_sub(1).max(1);
                clamp(d.saturating_mul(isize::try_from(step).unwrap_or(isize::MAX)))
            }
            Move::First => 0,
            Move::Last => n - 1,
        })
    }
}

/// What `Playlist::sort` orders by; text keys ignore case.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    Title,
    Artist,
    Album,
    Path,
}

/// Modifier keys held during a row click.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ClickMods {
    pub ctrl: bool,
    pub shift: bool,
}

/// What `Playlist::remove` took out, for `Playlist::restore`.
#[derive(Debug, Clone, Default)]
pub struct Removed {
    /// (index before the removal, track), ascending.
    pub rows: Vec<(usize, Track)>,
    /// (place in the queue, row index), both from before the removal; ascending by place.
    queue: Vec<(usize, usize)>,
    /// The current row, if it was removed.
    current: Option<usize>,
    /// The old `resume_at`, if its row was removed (after `clear`: always).
    resume: Option<usize>,
}

impl Removed {
    /// No rows were taken out.
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Place in the queue, from 0, that row `row` had before the removal.
    pub fn queue_place(&self, row: usize) -> Option<usize> {
        let queued = self.queue.iter().find(|&&(_, r)| r == row);
        queued.map(|&(place, _)| place)
    }
}

/// Names one live playlist's state on screen; every new list gets its own key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ViewKey(u64);

impl Default for ViewKey {
    fn default() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

#[derive(Debug, Clone, Default)]
pub struct Playlist {
    /// Names this list's state on screen, so a new list does not take over the scroll,
    /// the lens or the drag of the one it replaced; never saved.
    pub view_key: ViewKey,
    /// Database row id; `None` until first saved.
    pub id: Option<i64>,
    pub name: String,
    pub tracks: Vec<Track>,
    pub current: Option<usize>,
    pub selected: BTreeSet<usize>,
    /// Anchor for shift-click range selection.
    pub anchor: Option<usize>,
    /// Focused row: moved by the keyboard, played by Enter.
    pub cursor: Option<usize>,
    /// Set on any change that should be persisted.
    pub dirty: bool,
    /// Where playback continues after the playing row was removed: the index
    /// of the row that followed it (`len` when it was last).
    resume_at: Option<usize>,
    shuffle_order: Vec<usize>,
    shuffle_pos: usize,
    /// The current row had its turn in the round: finished, skipped or left while
    /// playing. A pick leaves a row without it among the rows still to come.
    played: bool,
    /// Play queue, session only: row indices played before anything else.
    queue: VecDeque<usize>,
}

impl Playlist {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Default::default()
        }
    }

    pub fn len(&self) -> usize {
        self.tracks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty()
    }

    pub fn current_track(&self) -> Option<&Track> {
        self.current.and_then(|i| self.tracks.get(i))
    }

    /// The row a keyboard command means: the cursor, else the first selected
    /// row. Shared by Enter, Alt+3, Q (empty selection) and X from stopped.
    pub fn target_row(&self) -> Option<usize> {
        self.cursor
            .filter(|&c| c < self.len())
            .or_else(|| self.selected.first().copied().filter(|&i| i < self.len()))
    }

    pub fn total_duration_ms(&self) -> u64 {
        self.tracks
            .iter()
            .filter_map(|t| t.duration_ms)
            .fold(0, u64::saturating_add)
    }

    pub fn selected_duration_ms(&self) -> u64 {
        self.selected
            .iter()
            .filter_map(|&i| self.tracks.get(i))
            .filter_map(|t| t.duration_ms)
            .fold(0, u64::saturating_add)
    }

    /// Queue entries, stale ones included, which `queue_pos` of a row cannot show.
    #[cfg(test)]
    pub(crate) fn queue_len(&self) -> usize {
        self.queue.len()
    }

    /// 0-based position of row `index` in the play queue.
    pub fn queue_pos(&self, index: usize) -> Option<usize> {
        self.queue.iter().position(|&q| q == index)
    }

    /// Appends row `index` to the play queue unless it is queued already.
    pub fn enqueue(&mut self, index: usize) {
        if index < self.tracks.len() && self.queue_pos(index).is_none() {
            self.queue.push_back(index);
        }
    }

    /// Unqueues the rows when all of them are queued, else appends the ones
    /// not yet queued in ascending order.
    pub fn toggle_queued(&mut self, indices: &BTreeSet<usize>) {
        let n = self.tracks.len();
        let targets: Vec<usize> = indices.iter().copied().filter(|&i| i < n).collect();
        if targets.is_empty() {
            return;
        }
        if targets.iter().all(|&i| self.queue_pos(i).is_some()) {
            self.queue.retain(|q| !targets.contains(q));
        } else {
            for i in targets {
                self.enqueue(i);
            }
        }
    }

    pub fn add(&mut self, tracks: impl IntoIterator<Item = Track>) {
        self.tracks.extend(tracks);
        self.invalidate_shuffle();
        self.dirty = true;
    }

    /// Empties the list and returns what went, for `restore`.
    pub fn clear(&mut self) -> Removed {
        // Kept from before `remove`, which drops a resume point past the end.
        let resume = self.resume_at;
        let mut removed = self.remove(&(0..self.tracks.len()).collect());
        removed.resume = resume;
        self.tracks.clear();
        self.current = None;
        self.resume_at = None;
        self.selected.clear();
        self.anchor = None;
        self.cursor = None;
        self.queue.clear();
        self.invalidate_shuffle();
        self.dirty = true;
        removed
    }

    /// Removes the given indices, keeping `current` pointing at the same track.
    /// If the current track is removed, `current` becomes `None` and the next
    /// track is the one that followed it. Afterwards one row stays selected
    /// and holds the cursor: the lowest removed index, clamped to the list.
    /// Returns what went, for `restore`.
    pub fn remove(&mut self, indices: &BTreeSet<usize>) -> Removed {
        let Some(&lowest) = indices.first() else {
            return Removed::default();
        };
        let n = self.tracks.len();
        let gone = |i: &usize| *i < n && indices.contains(i);
        let mut removed = Removed {
            rows: Vec::new(),
            queue: self
                .queue
                .iter()
                .copied()
                .enumerate()
                .filter(|(_, q)| gone(q))
                .collect(),
            current: self.current.filter(gone),
            resume: self.resume_at.filter(gone),
        };
        let mut new_current = None;
        let mut resume_at = None;
        let mut kept = Vec::with_capacity(self.tracks.len());
        let mut new_index: Vec<Option<usize>> = Vec::with_capacity(self.tracks.len());
        for (i, t) in std::mem::take(&mut self.tracks).into_iter().enumerate() {
            if self.resume_at == Some(i) {
                resume_at = Some(kept.len());
            }
            if indices.contains(&i) {
                if self.current == Some(i) {
                    resume_at = Some(kept.len());
                }
                new_index.push(None);
                removed.rows.push((i, t));
                continue;
            }
            if self.current == Some(i) {
                new_current = Some(kept.len());
            }
            new_index.push(Some(kept.len()));
            kept.push(t);
        }
        if self.resume_at.is_some() && resume_at.is_none() {
            // It pointed past the end.
            resume_at = Some(kept.len());
        }
        self.tracks = kept;
        self.queue = std::mem::take(&mut self.queue)
            .into_iter()
            .filter_map(|q| new_index.get(q).copied().flatten())
            .collect();
        self.current = new_current;
        self.resume_at = resume_at;
        if self.tracks.is_empty() {
            self.selected.clear();
            self.anchor = None;
            self.cursor = None;
        } else {
            let c = lowest.min(self.tracks.len() - 1);
            self.cursor = Some(c);
            self.anchor = Some(c);
            self.selected = BTreeSet::from([c]);
        }
        self.invalidate_shuffle();
        self.dirty = true;
        removed
    }

    /// Puts removed rows back into the list as it is now, at their old index or
    /// at the end, and selects them. Current, queue and resume point move with
    /// their tracks; the cursor and the anchor go to the first restored row.
    pub fn restore(&mut self, removed: Removed) {
        if removed.rows.is_empty() {
            return;
        }
        let n = self.tracks.len();
        let total = n + removed.rows.len();
        // Merged in one pass: inserting row by row is quadratic after a large crop.
        let mut present = std::mem::take(&mut self.tracks).into_iter().peekable();
        let mut rows = removed.rows.into_iter().peekable();
        let mut new_index = Vec::with_capacity(n);
        // (old index, new index) of each removed row, ascending in both.
        let mut back: Vec<(usize, usize)> = Vec::with_capacity(total - n);
        self.tracks.reserve(total);
        for pos in 0..total {
            let due = present.peek().is_none();
            if let Some((old, t)) = rows.next_if(|(old, _)| *old <= pos || due) {
                back.push((old, pos));
                self.tracks.push(t);
            } else {
                new_index.push(pos);
                self.tracks.extend(present.next());
            }
        }
        let restored = |old: usize| {
            back.binary_search_by_key(&old, |&(o, _)| o)
                .ok()
                .map(|k| back[k].1)
        };
        let at = |i: usize| new_index.get(i).copied();
        self.current = self.current.and_then(at);
        self.queue = self.queue.iter().copied().filter_map(at).collect();
        self.resume_at = self.resume_at.map(|r| at(r).unwrap_or(total));
        for (place, row) in removed.queue {
            if let Some(i) = restored(row) {
                self.queue.insert(place.min(self.queue.len()), i);
            }
        }
        if self.current.is_none() {
            if let Some(c) = removed.current {
                self.current = restored(c);
                self.resume_at = None;
            } else if let Some(r) = removed.resume {
                self.resume_at = Some(restored(r).unwrap_or(r.min(total)));
            }
        }
        self.selected = back.iter().map(|&(_, new)| new).collect();
        self.cursor = self.selected.first().copied();
        self.anchor = self.cursor;
        self.invalidate_shuffle();
        self.dirty = true;
    }

    pub fn remove_selected(&mut self) -> Removed {
        let sel = std::mem::take(&mut self.selected);
        self.remove(&sel)
    }

    /// Keeps only selected tracks.
    pub fn crop_selected(&mut self) -> Removed {
        let inverse: BTreeSet<usize> = (0..self.tracks.len())
            .filter(|i| !self.selected.contains(i))
            .collect();
        self.remove(&inverse)
    }

    /// Removes every entry whose path is in `paths`.
    pub fn remove_paths(&mut self, paths: &HashSet<PathBuf>) -> Removed {
        let rows: BTreeSet<usize> = self
            .tracks
            .iter()
            .enumerate()
            .filter(|(_, t)| paths.contains(&t.path))
            .map(|(i, _)| i)
            .collect();
        self.remove(&rows)
    }

    pub fn remove_duplicates(&mut self) -> Removed {
        let mut seen = std::collections::HashSet::new();
        let dups: BTreeSet<usize> = self
            .tracks
            .iter()
            .enumerate()
            .filter(|(_, t)| !seen.insert(t.path.clone()))
            .map(|(i, _)| i)
            .collect();
        self.remove(&dups)
    }

    /// Removes later copies of the same song in other files: same artist and
    /// title (case-insensitive) and durations within 2 s. Tracks without both
    /// tags are kept.
    pub fn remove_duplicate_songs(&mut self) -> Removed {
        /// The kept rows of one artist and title.
        #[derive(Default)]
        struct Kept {
            lengths: BTreeSet<u64>,
            /// One of them has no length, so any later row is its duplicate.
            unknown: bool,
        }
        let mut kept: HashMap<(String, String), Kept> = HashMap::new();
        let mut dups = BTreeSet::new();
        for (i, t) in self.tracks.iter().enumerate() {
            let (Some(artist), Some(title)) = (&t.artist, &t.title) else {
                continue;
            };
            let song = kept
                .entry((group_key(artist), group_key(title)))
                .or_default();
            let same = song.unknown
                || match t.duration_ms {
                    Some(d) => {
                        let near = d.saturating_sub(2000)..=d.saturating_add(2000);
                        song.lengths.range(near).next().is_some()
                    }
                    None => !song.lengths.is_empty(),
                };
            if same {
                dups.insert(i);
            } else if let Some(d) = t.duration_ms {
                song.lengths.insert(d);
            } else {
                song.unknown = true;
            }
        }
        self.remove(&dups)
    }

    /// Reorders tracks with `cmp`, keeping current, cursor and queue on their rows.
    pub fn sort_by<F>(&mut self, mut cmp: F)
    where
        F: FnMut(&Track, &Track) -> std::cmp::Ordering,
    {
        let mut order: Vec<usize> = (0..self.len()).collect();
        order.sort_by(|&a, &b| cmp(&self.tracks[a], &self.tracks[b]));
        self.reorder(order);
    }

    /// Sorts by `key`; rows that compare equal keep their order.
    pub fn sort(&mut self, key: SortKey) {
        let lc = |s: &Option<String>| s.as_deref().unwrap_or("").to_lowercase();
        match key {
            SortKey::Title => self.sort_by_key_once(|t| t.display_title().to_lowercase()),
            SortKey::Artist => {
                self.sort_by_key_once(|t| (lc(&t.artist), lc(&t.album), t.disc_no, t.track_no))
            }
            SortKey::Album => self.sort_by_key_once(|t| (lc(&t.album), t.disc_no, t.track_no)),
            SortKey::Path => self.sort_by(|a, b| a.path.cmp(&b.path)),
        }
    }

    /// `sort_by` for a key that costs something to make: each row's key is made
    /// once. Rows with equal keys keep their order.
    fn sort_by_key_once<K: Ord>(&mut self, mut key: impl FnMut(&Track) -> K) {
        let mut order: Vec<usize> = (0..self.len()).collect();
        order.sort_by_cached_key(|&i| key(&self.tracks[i]));
        self.reorder(order);
    }

    /// Moves the tracks into `order` (`order[new] = old`) and takes current,
    /// queue and cursor along; out-of-range entries drop out. Returns
    /// `new_pos` (`new_pos[old] = new`).
    fn permute(&mut self, order: &[usize]) -> Vec<usize> {
        let mut new_pos = vec![0; order.len()];
        for (new, &old) in order.iter().enumerate() {
            new_pos[old] = new;
        }
        let mut old: Vec<Option<Track>> = std::mem::take(&mut self.tracks)
            .into_iter()
            .map(Some)
            .collect();
        self.tracks = order
            .iter()
            .map(|&i| old[i].take().expect("index used once"))
            .collect();
        let at = |i: usize| new_pos.get(i).copied();
        self.current = self.current.and_then(at);
        self.queue = self.queue.iter().copied().filter_map(at).collect();
        self.cursor = self.cursor.and_then(at);
        new_pos
    }

    /// `permute` for a whole-list reorder, which drops selection and resume point.
    fn reorder(&mut self, order: Vec<usize>) {
        self.permute(&order);
        self.resume_at = None;
        self.selected.clear();
        self.anchor = None;
        self.invalidate_shuffle();
        self.dirty = true;
    }

    /// Moves the selected tracks as one block so it starts at gap `to`
    /// (0..=len, counted in the list before the move). Order inside the block
    /// is kept; `current`, selection and anchor follow their tracks.
    /// Returns false when nothing moved.
    pub fn move_selected(&mut self, to: usize) -> bool {
        let n = self.tracks.len();
        let to = to.min(n);
        let order: Vec<usize> = (0..to)
            .filter(|i| !self.selected.contains(i))
            .chain(self.selected.iter().copied().filter(|&i| i < n))
            .chain((to..n).filter(|i| !self.selected.contains(i)))
            .collect();
        if order.iter().enumerate().all(|(new, &old)| new == old) {
            return false;
        }
        let new_pos = self.permute(&order);
        let at = |i: usize| new_pos.get(i).copied();
        self.resume_at = self.resume_at.map(|r| if r < n { new_pos[r] } else { r });
        self.anchor = self.anchor.and_then(at);
        self.selected = self.selected.iter().copied().filter_map(at).collect();
        self.invalidate_shuffle();
        self.dirty = true;
        true
    }

    /// Moves the cursor and selects the row (or, with `extend`, the range from
    /// the anchor). `page` is the rows in view. Returns the new cursor row, or
    /// `None` for an empty list. With no cursor or selection, `Move::target`
    /// picks the row.
    pub fn move_cursor(&mut self, mv: Move, page: usize, extend: bool) -> Option<usize> {
        let n = self.len();
        if n == 0 {
            return None;
        }
        let from = self
            .cursor
            .or_else(|| self.selected.first().copied())
            .map(|c| c.min(n - 1));
        let t = mv.target(from, n, page).expect("n > 0");
        if extend {
            let a = self.anchor.filter(|&a| a < n).or(from).unwrap_or(t);
            self.anchor = Some(a);
            self.selected = (a.min(t)..=a.max(t)).collect();
        } else {
            self.selected = BTreeSet::from([t]);
            self.anchor = Some(t);
        }
        self.cursor = Some(t);
        Some(t)
    }

    /// Moves the selected block one row up (`dir < 0`) or down (`dir > 0`).
    /// Returns false when nothing moved.
    pub fn nudge_selected(&mut self, dir: isize) -> bool {
        let (Some(&first), Some(&last)) = (self.selected.first(), self.selected.last()) else {
            return false;
        };
        match dir.signum() {
            -1 if first > 0 => self.move_selected(first - 1),
            1 => self.move_selected(last + 2),
            _ => false,
        }
    }

    pub fn reverse(&mut self) {
        self.tracks.reverse();
        let n = self.tracks.len();
        self.current = self.current.map(|c| n - 1 - c);
        self.queue = self.queue.iter().map(|&q| n - 1 - q).collect();
        self.cursor = self.cursor.map(|c| n - 1 - c);
        self.resume_at = self.resume_at.map(|r| if r < n { n - 1 - r } else { r });
        self.selected.clear();
        self.anchor = None;
        self.invalidate_shuffle();
        self.dirty = true;
    }

    /// Shuffles the track order, keeping current, cursor and queue on their rows.
    pub fn randomize(&mut self) {
        let mut order: Vec<usize> = (0..self.len()).collect();
        order.shuffle(&mut rand::rng());
        self.reorder(order);
    }

    /// Applies a row click to cursor, selection and anchor.
    pub fn click(&mut self, i: usize, mods: ClickMods) {
        self.cursor = Some(i);
        if mods.shift
            && let Some(a) = self.anchor
        {
            let (lo, hi) = (a.min(i), a.max(i));
            if !mods.ctrl {
                self.selected.clear();
            }
            self.selected.extend(lo..=hi);
        } else if mods.ctrl {
            if !self.selected.remove(&i) {
                self.selected.insert(i);
            }
            self.anchor = Some(i);
        } else {
            self.selected.clear();
            self.selected.insert(i);
            self.anchor = Some(i);
        }
    }

    pub fn select_all(&mut self) {
        self.selected = (0..self.tracks.len()).collect();
    }

    pub fn select_none(&mut self) {
        self.selected.clear();
    }

    pub fn invert_selection(&mut self) {
        self.selected = (0..self.tracks.len())
            .filter(|i| !self.selected.contains(i))
            .collect();
    }

    pub(crate) fn invalidate_shuffle(&mut self) {
        self.shuffle_order.clear();
        self.shuffle_pos = 0;
        self.played = false;
    }

    /// Builds a fresh shuffle order with the current track first.
    fn ensure_shuffle(&mut self) {
        if self.shuffle_order.len() == self.tracks.len() && !self.shuffle_order.is_empty() {
            return;
        }
        self.reshuffle();
    }

    fn reshuffle(&mut self) {
        let mut order: Vec<usize> = (0..self.tracks.len()).collect();
        order.shuffle(&mut rand::rng());
        if let Some(c) = self.current
            && let Some(p) = order.iter().position(|&i| i == c)
        {
            order.swap(0, p);
        }
        self.shuffle_order = order;
        self.shuffle_pos = 0;
    }

    /// Syncs the shuffle cursor with `current` after an explicit jump: the
    /// row is moved to the cursor, so the rows before it were played.
    fn sync_shuffle_pos(&mut self) {
        if let Some(c) = self.current
            && let Some(p) = self.shuffle_order.iter().position(|&i| i == c)
        {
            let pos = self.shuffle_pos;
            if p > pos {
                self.shuffle_order[pos + 1..=p].rotate_right(1);
                self.shuffle_pos = pos + 1;
            } else {
                self.shuffle_order[p..=pos].rotate_left(1);
            }
        }
    }

    /// Makes `row` current after an explicit pick or a queued step, keeping the
    /// shuffle round on the rows not played yet. With `stays`, the row left behind
    /// is one of them.
    fn jump(&mut self, row: usize, stays: bool) {
        if self.current.is_some() {
            self.ensure_shuffle();
        } else {
            // Its slot 0 was never played.
            self.invalidate_shuffle();
        }
        self.sync_shuffle_pos();
        let same = self.current == Some(row);
        let pos = self.shuffle_pos;
        let slot = self.shuffle_order.iter().position(|&i| i == row);
        self.current = Some(row);
        self.resume_at = None;
        match slot {
            // The row at the cursor, the one left, moves into the rows to come.
            Some(p) if stays && p > pos => self.shuffle_order.swap(pos, p),
            Some(p) if stays && p < pos => {
                self.shuffle_order[p..pos].rotate_left(1);
                self.shuffle_pos = pos - 1;
            }
            _ => self.sync_shuffle_pos(),
        }
        if !same {
            self.played = slot.is_some_and(|p| p < pos);
        }
    }

    /// The current row had its turn: a pick away from it does not bring it back.
    pub fn mark_played(&mut self) {
        self.played = self.current.is_some();
    }

    /// Predicts the row `next` with the same arguments would return. Never
    /// moves `current`, the queue or the resume point; it may build the
    /// shuffle order. `None` when that row cannot be known: end of the list,
    /// or a shuffle wrap (`next` reshuffles there).
    pub fn peek_next(&mut self, repeat: Repeat, shuffle: bool, auto: bool) -> Option<usize> {
        if self.tracks.is_empty() {
            return None;
        }
        if let Some(&q) = self.queue.front() {
            return Some(q);
        }
        if auto && repeat == Repeat::One {
            return self.current.or(self.resume_row()).or(Some(0));
        }
        if shuffle {
            self.ensure_shuffle();
            self.sync_shuffle_pos();
            if self.current.is_none() {
                return self.shuffle_order.first().copied();
            }
            // Past the end is a wrap; `next` reshuffles there, which cannot be
            // predicted ahead of time.
            self.shuffle_order.get(self.shuffle_pos + 1).copied()
        } else {
            // The row after the current one, or the row that followed a
            // removed current one.
            let after = match (self.current, self.resume_at) {
                (Some(c), _) => c + 1,
                (None, Some(r)) => r,
                (None, None) => 0,
            };
            if after < self.tracks.len() {
                Some(after)
            } else if repeat == Repeat::All || (repeat == Repeat::One && !auto) {
                Some(0)
            } else {
                None
            }
        }
    }

    /// The row that followed a removed current track, if it still exists.
    fn resume_row(&self) -> Option<usize> {
        self.resume_at.filter(|&r| r < self.tracks.len())
    }

    /// Advances to the next track and returns its index.
    pub fn next(&mut self, repeat: Repeat, shuffle: bool, auto: bool) -> Option<usize> {
        if self.tracks.is_empty() {
            return None;
        }
        if let Some(q) = self.queue.pop_front() {
            self.mark_played();
            self.jump(q, false);
            return self.current;
        }
        if auto && repeat == Repeat::One {
            self.current = self.current.or(self.resume_row()).or(Some(0));
            self.resume_at = None;
            return self.current;
        }
        if shuffle {
            self.ensure_shuffle();
            self.sync_shuffle_pos();
            if self.current.is_none() {
                self.resume_at = None;
                self.shuffle_pos = 0;
            } else if self.shuffle_pos + 1 < self.shuffle_order.len() {
                self.shuffle_pos += 1;
            } else if repeat != Repeat::Off {
                let last = self.current;
                self.current = None;
                self.reshuffle();
                // Avoid playing the same track twice in a row across the wrap.
                if self.shuffle_order.len() > 1
                    && self.shuffle_order[0] == last.unwrap_or(usize::MAX)
                {
                    self.shuffle_order.swap(0, 1);
                }
                self.shuffle_pos = 0;
            } else {
                self.played = true;
                return None;
            }
            self.played = false;
            self.current = Some(self.shuffle_order[self.shuffle_pos]);
            self.current
        } else {
            let n = self.peek_next(repeat, false, auto)?;
            self.current = Some(n);
            self.resume_at = None;
            self.played = false;
            Some(n)
        }
    }

    pub fn prev(&mut self, repeat: Repeat, shuffle: bool) -> Option<usize> {
        if self.tracks.is_empty() {
            return None;
        }
        if shuffle {
            self.ensure_shuffle();
            self.sync_shuffle_pos();
            if self.current.is_some() && self.shuffle_pos > 0 {
                self.shuffle_pos -= 1;
                // The row gone back to had its turn.
                self.played = true;
            }
            self.current = Some(self.shuffle_order[self.shuffle_pos]);
            self.resume_at = None;
            return self.current;
        }
        // A removed current track sat just before `resume_at`.
        let n = match (self.current, self.resume_at) {
            (Some(c), _) | (None, Some(c)) if c > 0 => c - 1,
            (Some(_), _) | (None, Some(_)) if repeat != Repeat::Off => self.tracks.len() - 1,
            _ => 0,
        };
        if self.current.is_some_and(|c| c != n) {
            self.played = true;
        }
        self.current = Some(n);
        self.resume_at = None;
        Some(n)
    }

    /// Explicitly jumps to `index` (double click, Enter, jump dialog), counting the
    /// row left as played.
    /// Like `next`/`prev`, this does not mark the list dirty: the current
    /// track is saved through the config, not the playlist table.
    pub fn set_current(&mut self, index: usize) {
        if index < self.tracks.len() {
            self.mark_played();
            self.pick(index);
        }
    }

    /// `set_current` for the user's pick: a row not marked played stays in the
    /// shuffle round.
    pub fn pick(&mut self, index: usize) {
        if index < self.tracks.len() {
            let same = self.current == Some(index);
            let stays = self.current.is_some() && !self.played && !same;
            let over = !stays && self.shuffle_pos + 1 == self.shuffle_order.len();
            self.jump(index, stays);
            self.queue.retain(|&q| q != index);
            if over && !same {
                self.reshuffle();
                self.played = false;
            }
        }
    }
}

/// Cursor steps shared by the playlist, library and jump tests (D21).
#[cfg(test)]
pub(crate) mod cursor_cases {
    use super::Move;

    /// (from, rows, move, page, expected row)
    pub(crate) type Case = (Option<usize>, usize, Move, usize, Option<usize>);

    pub(crate) const D21_CASES: &[Case] = &[
        (None, 5, Move::Last, 3, Some(4)),
        (None, 5, Move::First, 3, Some(0)),
        (None, 5, Move::By(1), 3, Some(0)),
        (None, 5, Move::Page(1), 3, Some(0)),
        (Some(0), 5, Move::Page(1), 3, Some(2)),
        (Some(4), 5, Move::Page(-1), 3, Some(2)),
        (Some(2), 5, Move::First, 3, Some(0)),
        (Some(2), 5, Move::Last, 3, Some(4)),
        (Some(9), 5, Move::By(-1), 3, Some(3)),
        (None, 0, Move::Last, 3, None),
        (Some(2), 0, Move::First, 3, None),
    ];
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn pl(n: usize) -> Playlist {
        let mut p = Playlist::new("t");
        p.add((0..n).map(|i| Track::from_path(PathBuf::from(format!("/m/{i}.mp3")))));
        p
    }

    #[test]
    fn click_plain_selects_one_and_sets_anchor() {
        let mut p = pl(5);
        p.selected = [1, 3].into();
        p.click(2, ClickMods::default());
        assert_eq!(p.selected, [2].into());
        assert_eq!(p.anchor, Some(2));
        assert_eq!(p.cursor, Some(2));
    }

    #[test]
    fn click_table() {
        type Case = (
            &'static str,
            &'static [usize],
            Option<usize>,
            usize,
            ClickMods,
            &'static [usize],
            Option<usize>,
        );
        let ctrl = ClickMods {
            ctrl: true,
            shift: false,
        };
        let shift = ClickMods {
            ctrl: false,
            shift: true,
        };
        let both = ClickMods {
            ctrl: true,
            shift: true,
        };
        let cases: [Case; 9] = [
            (
                "plain",
                &[1, 4],
                Some(4),
                6,
                ClickMods::default(),
                &[6],
                Some(6),
            ),
            ("ctrl add", &[1], Some(1), 4, ctrl, &[1, 4], Some(4)),
            ("ctrl remove", &[1, 4], Some(4), 1, ctrl, &[4], Some(1)),
            (
                "shift down",
                &[2],
                Some(2),
                5,
                shift,
                &[2, 3, 4, 5],
                Some(2),
            ),
            ("shift up", &[2, 7], Some(2), 0, shift, &[0, 1, 2], Some(2)),
            ("shift on anchor", &[2, 5], Some(2), 2, shift, &[2], Some(2)),
            ("ctrl+shift", &[7], Some(2), 4, both, &[2, 3, 4, 7], Some(2)),
            ("shift, no anchor", &[3], None, 5, shift, &[5], Some(5)),
            (
                "ctrl+shift, no anchor",
                &[3],
                None,
                5,
                both,
                &[3, 5],
                Some(5),
            ),
        ];
        for (label, selected, anchor, i, mods, want_selected, want_anchor) in cases {
            let mut p = pl(8);
            p.selected = selected.iter().copied().collect();
            p.anchor = anchor;
            p.click(i, mods);
            assert_eq!(p.cursor, Some(i), "{label}");
            assert_eq!(
                p.selected,
                want_selected.iter().copied().collect(),
                "{label}"
            );
            assert_eq!(p.anchor, want_anchor, "{label}");
        }
    }

    #[test]
    fn target_row_rule() {
        let mut p = pl(6);
        p.selected = [2].into();
        p.cursor = Some(5);
        assert_eq!(p.target_row(), Some(5));
        p.cursor = None;
        assert_eq!(p.target_row(), Some(2));
        p.cursor = Some(9);
        assert_eq!(p.target_row(), Some(2));
        p.selected.clear();
        p.cursor = None;
        assert_eq!(p.target_row(), None);
    }

    #[test]
    fn selected_duration_sums_selected_rows() {
        let mut p = pl(3);
        for (i, t) in p.tracks.iter_mut().enumerate() {
            t.duration_ms = Some(1000 * (i as u64 + 1));
        }
        assert_eq!(p.selected_duration_ms(), 0);
        p.selected = [0, 2].into();
        assert_eq!(p.selected_duration_ms(), 4000);
    }

    #[test]
    fn linear_no_repeat() {
        let mut p = pl(3);
        assert_eq!(p.next(Repeat::Off, false, true), Some(0));
        assert_eq!(p.next(Repeat::Off, false, true), Some(1));
        assert_eq!(p.next(Repeat::Off, false, true), Some(2));
        assert_eq!(p.next(Repeat::Off, false, true), None);
        assert_eq!(p.current, Some(2));
        assert_eq!(p.prev(Repeat::Off, false), Some(1));
        assert_eq!(p.prev(Repeat::Off, false), Some(0));
        assert_eq!(p.prev(Repeat::Off, false), Some(0));
    }

    #[test]
    fn repeat_all_wraps() {
        let mut p = pl(2);
        p.set_current(1);
        assert_eq!(p.peek_next(Repeat::All, false, true), Some(0));
        assert_eq!(p.next(Repeat::All, false, true), Some(0));
        assert_eq!(p.prev(Repeat::All, false), Some(1));
    }

    #[test]
    fn repeat_one_auto_stays_manual_moves() {
        let mut p = pl(3);
        p.set_current(1);
        assert_eq!(p.next(Repeat::One, false, true), Some(1));
        assert_eq!(p.next(Repeat::One, false, false), Some(2));
        assert_eq!(p.next(Repeat::One, false, false), Some(0));
    }

    #[test]
    fn shuffle_covers_all_once() {
        let mut p = pl(20);
        let mut seen = BTreeSet::new();
        while let Some(i) = p.next(Repeat::Off, true, true) {
            assert!(seen.insert(i), "track {i} repeated");
        }
        assert_eq!(seen.len(), 20);
    }

    #[test]
    fn shuffle_peek_matches_next() {
        let mut p = pl(10);
        for _ in 0..9 {
            let peek = p.peek_next(Repeat::Off, true, true);
            assert_eq!(p.next(Repeat::Off, true, true), peek);
        }
    }

    fn rest(p: &mut Playlist) -> Vec<usize> {
        let mut rows = Vec::new();
        while let Some(i) = p.next(Repeat::Off, true, true) {
            rows.push(i);
        }
        rows.sort();
        rows
    }

    #[test]
    fn a_queued_or_picked_row_keeps_the_round() {
        for queued in [true, false] {
            for _ in 0..20 {
                let mut p = pl(8);
                p.set_current(0);
                let first = p.next(Repeat::Off, true, true).unwrap();
                let last = *p.shuffle_order.last().unwrap();
                if queued {
                    p.enqueue(last);
                    assert_eq!(p.next(Repeat::Off, true, true), Some(last));
                } else {
                    p.set_current(last);
                }
                let want: Vec<usize> = (1..8).filter(|&r| r != first && r != last).collect();
                assert_eq!(rest(&mut p), want, "queued={queued}");
            }
        }
    }

    #[test]
    fn queue_before_any_shuffled_step() {
        let mut p = pl(6);
        p.set_current(0);
        p.enqueue(4);
        assert_eq!(p.next(Repeat::Off, true, true), Some(4));
        assert_eq!(rest(&mut p), [1, 2, 3, 5]);
    }

    #[test]
    fn a_first_pick_leaves_no_row_out() {
        let mut p = pl(6);
        p.peek_next(Repeat::Off, true, true);
        p.set_current(3);
        assert_eq!(rest(&mut p), [0, 1, 2, 4, 5]);
    }

    #[test]
    fn a_pick_leaves_a_row_not_played_in_the_round() {
        for _ in 0..300 {
            let mut p = pl(6);
            p.current = Some(2);
            p.peek_next(Repeat::Off, true, true);
            p.pick(4);
            assert_eq!(rest(&mut p), [0, 1, 2, 3, 5]);
        }
    }

    #[test]
    fn a_round_hears_every_row_once_around_picks_and_the_queue() {
        use rand::{Rng, SeedableRng, rngs::StdRng};
        let mut rounds = 0;
        for seed in 0..3000 {
            let mut rng = StdRng::seed_from_u64(seed);
            let mut p = pl(6);
            p.current = Some(rng.random_range(0..6));
            let mut heard = BTreeSet::new();
            let mut log = Vec::new();
            for _ in 0..rng.random_range(0..=5) {
                let row = rng.random_range(0..6);
                let action = rng.random_range(0..3);
                let left = p.current.unwrap();
                log.push((action, row));
                match action {
                    0 => {
                        p.mark_played();
                        heard.insert(left);
                        p.pick(row);
                    }
                    1 => p.pick(row),
                    _ => {
                        heard.insert(left);
                        p.enqueue(row);
                        assert_eq!(p.next(Repeat::Off, true, true), Some(row));
                    }
                }
                if heard.len() == 6 {
                    break;
                }
            }
            // A round already heard out has nothing left to check.
            if heard.len() == 6 {
                continue;
            }
            rounds += 1;
            heard.insert(p.current.unwrap());
            while let Some(i) = p.next(Repeat::Off, true, true) {
                assert!(heard.insert(i), "seed {seed}: row {i} again after {log:?}");
            }
            assert_eq!(heard.len(), 6, "seed {seed}: {log:?}");
        }
        assert!(rounds > 2000, "{rounds}");
    }

    #[test]
    fn a_played_row_again_keeps_the_unplayed() {
        let mut p = pl(6);
        p.set_current(0);
        let a = p.next(Repeat::Off, true, true).unwrap();
        let b = p.next(Repeat::Off, true, true).unwrap();
        p.set_current(a);
        let want: Vec<usize> = (1..6).filter(|&r| r != a && r != b).collect();
        assert_eq!(rest(&mut p), want);
    }

    #[test]
    fn a_pick_after_the_round_starts_another() {
        let mut p = pl(5);
        p.set_current(0);
        assert_eq!(rest(&mut p).len(), 4);
        let pick = p.shuffle_order[1];
        p.set_current(pick);
        assert_eq!(rest(&mut p).len(), 4);
    }

    #[test]
    fn shuffle_prev_goes_back() {
        let mut p = pl(10);
        let a = p.next(Repeat::Off, true, false).unwrap();
        let b = p.next(Repeat::Off, true, false).unwrap();
        assert_ne!(a, b);
        assert_eq!(p.prev(Repeat::Off, true), Some(a));
    }

    #[test]
    fn remove_keeps_current() {
        let mut p = pl(5);
        p.set_current(3);
        p.remove(&[0, 1].into_iter().collect());
        assert_eq!(p.current, Some(1));
        assert_eq!(p.current_track().unwrap().path, PathBuf::from("/m/3.mp3"));
        p.remove(&[1].into_iter().collect());
        assert_eq!(p.current, None);
    }

    fn path_of(p: &Playlist) -> String {
        p.current_track().unwrap().path.display().to_string()
    }

    #[test]
    fn move_and_reverse_keep_resume_point() {
        let mut p = pl(5);
        p.set_current(2);
        p.remove(&[2].into());
        p.selected = [0].into();
        assert!(p.move_selected(2));
        let i = p.peek_next(Repeat::Off, false, true).unwrap();
        assert_eq!(p.tracks[i].path, PathBuf::from("/m/3.mp3"));
        p.reverse();
        let i = p.peek_next(Repeat::Off, false, true).unwrap();
        assert_eq!(p.tracks[i].path, PathBuf::from("/m/3.mp3"));
    }

    #[test]
    fn next_after_current_removed() {
        let mut p = pl(5);
        p.set_current(2);
        p.remove(&[2].into());
        assert_eq!(p.current, None);
        assert_eq!(p.peek_next(Repeat::Off, false, true), Some(2));
        assert_eq!(p.next(Repeat::Off, false, true), Some(2));
        assert_eq!(path_of(&p), "/m/3.mp3");
        assert_eq!(p.next(Repeat::Off, false, true), Some(3));
    }

    #[test]
    fn next_after_last_removed_repeat_modes() {
        let mut p = pl(3);
        p.set_current(2);
        p.remove(&[2].into());
        assert_eq!(p.peek_next(Repeat::Off, false, true), None);
        assert_eq!(p.next(Repeat::Off, false, true), None);
        assert_eq!(p.peek_next(Repeat::All, false, true), Some(0));
        assert_eq!(p.next(Repeat::All, false, true), Some(0));
    }

    #[test]
    fn resume_survives_more_removals_and_appends() {
        let mut p = pl(6);
        p.set_current(3);
        p.remove(&[3].into());
        // Removing rows before and at the resume point shifts it.
        p.remove(&[0, 3].into());
        assert_eq!(p.next(Repeat::Off, false, true), Some(2));
        assert_eq!(path_of(&p), "/m/5.mp3");

        let mut p = pl(2);
        p.set_current(1);
        p.remove(&[1].into());
        p.add([Track::from_path(PathBuf::from("/m/new.mp3"))]);
        assert_eq!(p.next(Repeat::Off, false, true), Some(1));
        assert_eq!(path_of(&p), "/m/new.mp3");
    }

    #[test]
    fn prev_after_current_removed() {
        let mut p = pl(5);
        p.set_current(2);
        p.remove(&[2].into());
        assert_eq!(p.prev(Repeat::Off, false), Some(1));
        assert_eq!(path_of(&p), "/m/1.mp3");

        let mut p = pl(3);
        p.set_current(0);
        p.remove(&[0].into());
        assert_eq!(p.prev(Repeat::All, false), Some(1));
    }

    #[test]
    fn peek_matches_next_linear() {
        for repeat in [Repeat::Off, Repeat::All, Repeat::One] {
            for auto in [true, false] {
                for start in 0..4 {
                    let mut p = pl(4);
                    p.set_current(start);
                    for _ in 0..6 {
                        let peek = p.peek_next(repeat, false, auto);
                        assert_eq!(
                            p.next(repeat, false, auto),
                            peek,
                            "{repeat:?} {auto} {start}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn remove_current_shuffle_continues() {
        let mut p = pl(5);
        p.set_current(2);
        p.next(Repeat::Off, true, true);
        let cur = p.current.unwrap();
        p.remove(&[cur].into());
        let peek = p.peek_next(Repeat::Off, true, true);
        let next = p.next(Repeat::Off, true, true);
        assert_eq!(next, peek);
        assert!(next.is_some_and(|i| i < 4));
    }

    #[test]
    fn reorder_clears_anchor() {
        let mut p = pl(4);
        p.anchor = Some(1);
        p.reverse();
        assert_eq!(p.anchor, None);
        p.anchor = Some(1);
        p.sort_by(|a, b| a.path.cmp(&b.path));
        assert_eq!(p.anchor, None);
        p.anchor = Some(1);
        p.randomize();
        assert_eq!(p.anchor, None);
    }

    #[test]
    fn set_current_does_not_dirty() {
        let mut p = pl(3);
        p.dirty = false;
        p.set_current(0);
        p.set_current(3);
        assert!(!p.played, "a rejected pick does not mark the row played");
        p.set_current(1);
        p.next(Repeat::Off, false, false);
        p.prev(Repeat::Off, false);
        assert!(!p.dirty);
    }

    #[test]
    fn empty_playlist() {
        let mut p = pl(0);
        assert_eq!(p.next(Repeat::All, true, true), None);
        assert_eq!(p.prev(Repeat::All, false), None);
    }

    #[test]
    fn remove_middle_keeps_cursor_on_next_row() {
        let mut p = pl(5);
        p.selected = [2].into();
        p.remove_selected();
        assert_eq!(p.cursor, Some(2));
        assert_eq!(p.selected, [2].into());
        assert_eq!(p.anchor, Some(2));
        assert_eq!(names(&p)[2], "3");
    }

    #[test]
    fn remove_block_uses_lowest_index() {
        let mut p = pl(5);
        p.selected = [1, 3].into();
        p.remove_selected();
        assert_eq!(p.cursor, Some(1));
        assert_eq!(names(&p), ["0", "2", "4"]);
    }

    #[test]
    fn remove_last_row_moves_cursor_up() {
        let mut p = pl(3);
        p.selected = [2].into();
        p.remove_selected();
        assert_eq!(p.cursor, Some(1));
        assert_eq!(p.selected, [1].into());
    }

    #[test]
    fn remove_all_clears_cursor() {
        let mut p = pl(3);
        p.select_all();
        p.remove_selected();
        assert_eq!(p.cursor, None);
        assert_eq!(p.anchor, None);
        assert!(p.selected.is_empty());
    }

    #[test]
    fn cursor_follows_move_selected() {
        let mut p = pl(5);
        p.selected = [1].into();
        p.cursor = Some(1);
        p.move_selected(4);
        assert_eq!(p.cursor, Some(3));
    }

    #[test]
    fn cursor_follows_sort_and_reverse() {
        let mut p = pl(4);
        p.cursor = Some(0);
        p.reverse();
        assert_eq!(p.cursor, Some(3));
        p.sort_by(|a, b| a.path.cmp(&b.path));
        assert_eq!(p.cursor, Some(0));
        p.clear();
        assert_eq!(p.cursor, None);
    }

    fn names(p: &Playlist) -> Vec<String> {
        p.tracks.iter().map(|t| t.display_title()).collect()
    }

    #[test]
    fn move_target_saturates_huge_steps() {
        assert_eq!(Move::By(isize::MAX).target(Some(1), 5, 3), Some(4));
        assert_eq!(Move::By(isize::MIN).target(Some(3), 5, 3), Some(0));
        assert_eq!(Move::Page(isize::MAX).target(Some(1), 5, 3), Some(4));
        assert_eq!(Move::Page(isize::MIN).target(Some(3), 5, 3), Some(0));
    }

    #[test]
    fn move_target_rules() {
        assert_eq!(Move::By(1).target(None, 5, 3), Some(0));
        assert_eq!(Move::Last.target(None, 5, 3), Some(4));
        assert_eq!(Move::First.target(None, 5, 3), Some(0));
        assert_eq!(Move::By(-1).target(Some(0), 5, 3), Some(0));
        assert_eq!(Move::By(1).target(Some(4), 5, 3), Some(4));
        assert_eq!(Move::Page(1).target(Some(1), 20, 10), Some(10));
        assert_eq!(Move::Page(-1).target(Some(1), 20, 10), Some(0));
        assert_eq!(Move::By(0).target(Some(9), 5, 3), Some(4));
        assert_eq!(Move::By(-1).target(Some(9), 5, 3), Some(3));
        assert_eq!(Move::First.target(Some(2), 0, 3), None);
        assert_eq!(Move::Page(1).target(Some(2), 20, 0), Some(3));
    }

    #[test]
    fn d21_cursor_table_playlist() {
        for &(from, n, mv, page, expected) in cursor_cases::D21_CASES {
            let case = (from, n, mv, page);
            let mut p = pl(n);
            p.cursor = from;
            assert_eq!(p.move_cursor(mv, page, false), expected, "{case:?}");
            // An empty list is left alone.
            let cursor = if n == 0 { from } else { expected };
            assert_eq!(p.cursor, cursor, "{case:?}");
        }
    }

    #[test]
    fn move_cursor_without_cursor_starts_at_an_edge() {
        let mut p = pl(5);
        assert_eq!(p.move_cursor(Move::Last, 10, false), Some(4));
        assert_eq!(p.selected, [4].into());
        assert_eq!(p.anchor, Some(4));
        let mut p = pl(5);
        assert_eq!(p.move_cursor(Move::By(1), 10, false), Some(0));
        assert_eq!(p.selected, [0].into());
        let mut p = pl(5);
        p.move_cursor(Move::Last, 10, true);
        assert_eq!(p.selected, [4].into());
    }

    #[test]
    fn move_cursor_starts_from_selection() {
        let mut p = pl(5);
        p.selected = [3].into();
        p.cursor = None;
        assert_eq!(p.move_cursor(Move::By(1), 10, false), Some(4));
    }

    #[test]
    fn move_cursor_clamps_at_edges() {
        let mut p = pl(5);
        p.cursor = Some(0);
        assert_eq!(p.move_cursor(Move::By(-1), 10, false), Some(0));
        assert_eq!(p.move_cursor(Move::Last, 10, false), Some(4));
        assert_eq!(p.move_cursor(Move::By(1), 10, false), Some(4));
        assert_eq!(p.move_cursor(Move::First, 10, false), Some(0));
    }

    #[test]
    fn move_cursor_pages() {
        let mut p = pl(30);
        p.cursor = Some(0);
        assert_eq!(p.move_cursor(Move::Page(1), 10, false), Some(9));
        assert_eq!(p.move_cursor(Move::Page(1), 10, false), Some(18));
        assert_eq!(p.move_cursor(Move::Page(-1), 10, false), Some(9));
        assert_eq!(p.move_cursor(Move::Page(1), 1, false), Some(10));
    }

    #[test]
    fn move_cursor_shift_extends() {
        let mut p = pl(6);
        p.cursor = Some(2);
        p.anchor = Some(2);
        p.selected = [2].into();
        p.move_cursor(Move::By(1), 10, true);
        assert_eq!(p.selected, [2, 3].into());
        assert_eq!(p.anchor, Some(2));
        assert_eq!(p.cursor, Some(3));
        p.move_cursor(Move::By(-1), 10, true);
        p.move_cursor(Move::By(-1), 10, true);
        assert_eq!(p.selected, [1, 2].into());
        p.move_cursor(Move::Last, 10, true);
        assert_eq!(p.selected, [2, 3, 4, 5].into());
    }

    #[test]
    fn move_cursor_empty_list() {
        let mut p = pl(0);
        assert_eq!(p.move_cursor(Move::By(1), 10, false), None);
        assert_eq!(p.cursor, None);
        assert!(p.selected.is_empty());
    }

    #[test]
    fn nudge_selected_up_and_down() {
        let mut p = pl(4);
        p.selected = [1].into();
        p.cursor = Some(1);
        assert!(p.nudge_selected(-1));
        assert_eq!(names(&p), ["1", "0", "2", "3"]);
        assert_eq!(p.cursor, Some(0));
        assert!(!p.nudge_selected(-1));
        assert!(p.nudge_selected(1));
        assert!(p.nudge_selected(1));
        assert_eq!(names(&p), ["0", "2", "1", "3"]);
        assert_eq!(p.cursor, Some(2));
        p.selected = [3].into();
        assert!(!p.nudge_selected(1));
        p.selected.clear();
        assert!(!p.nudge_selected(1));
        assert!(!p.nudge_selected(-1));
    }

    #[test]
    fn move_selected_down_and_up() {
        let mut p = pl(5);
        p.selected = [1].into();
        assert!(p.move_selected(4));
        assert_eq!(names(&p), ["0", "2", "3", "1", "4"]);
        assert_eq!(p.selected, [3].into());

        assert!(p.move_selected(0));
        assert_eq!(names(&p), ["1", "0", "2", "3", "4"]);
        assert_eq!(p.selected, [0].into());
        assert!(p.dirty);
    }

    #[test]
    fn move_selected_to_end() {
        let mut p = pl(4);
        p.selected = [0].into();
        assert!(p.move_selected(4));
        assert_eq!(names(&p), ["1", "2", "3", "0"]);
        assert_eq!(p.selected, [3].into());
    }

    #[test]
    fn move_selected_block_keeps_order_and_current() {
        let mut p = pl(6);
        p.current = Some(4);
        p.selected = [0, 2, 4].into();
        p.anchor = Some(2);
        assert!(p.move_selected(6));
        assert_eq!(names(&p), ["1", "3", "5", "0", "2", "4"]);
        assert_eq!(p.selected, [3, 4, 5].into());
        assert_eq!(p.current, Some(5));
        assert_eq!(p.anchor, Some(4));
        assert_eq!(p.current_track().unwrap().display_title(), "4");
    }

    #[test]
    fn move_selected_drops_stale_indices() {
        let mut p = pl(4);
        p.selected = [1, 9].into();
        p.anchor = Some(9);
        p.queue.push_back(9);
        assert!(p.move_selected(4));
        assert_eq!(names(&p), ["0", "2", "3", "1"]);
        assert_eq!(p.selected, [3].into());
        assert_eq!(p.anchor, None);
        assert!(p.queue.is_empty());
    }

    #[test]
    fn peek_next_shuffle_wrap_is_unknown() {
        let mut p = pl(4);
        p.ensure_shuffle();
        p.current = p.shuffle_order.last().copied();
        p.shuffle_pos = p.shuffle_order.len() - 1;
        assert_eq!(p.peek_next(Repeat::All, true, false), None);
        assert_eq!(p.peek_next(Repeat::All, true, true), None);
    }

    #[test]
    fn peek_next_matches_next_everywhere() {
        let repeats = [Repeat::Off, Repeat::All, Repeat::One];
        for n in 1..=5usize {
            for cur in std::iter::once(None).chain((0..n).map(Some)) {
                for variant in 0..4 {
                    for repeat in repeats {
                        for shuffle in [false, true] {
                            for auto in [false, true] {
                                let mut p = pl(n);
                                p.current = cur;
                                match variant {
                                    1 => p.enqueue(n - 1),
                                    2 => {
                                        if let Some(c) = cur {
                                            p.remove(&[c].into());
                                        }
                                    }
                                    3 => {
                                        let before = p.current_track().map(|t| t.path.clone());
                                        p.selected = [0].into();
                                        p.move_selected(n);
                                        let after = p.current_track().map(|t| t.path.clone());
                                        assert_eq!(before, after, "n={n} cur={cur:?}");
                                    }
                                    _ => {}
                                }
                                let peek = p.peek_next(repeat, shuffle, auto);
                                let got = p.next(repeat, shuffle, auto);
                                assert!(
                                    peek.is_none() || peek == got,
                                    "n={n} cur={cur:?} v={variant} {repeat:?} shuffle={shuffle} auto={auto}: peek {peek:?} got {got:?}"
                                );
                            }
                        }
                    }
                }
            }
        }
        for repeat in [Repeat::All, Repeat::One] {
            for _ in 0..20 {
                let mut p = pl(5);
                p.ensure_shuffle();
                p.current = p.shuffle_order.last().copied();
                p.shuffle_pos = p.shuffle_order.len() - 1;
                let peek = p.peek_next(repeat, true, false);
                let got = p.next(repeat, true, false);
                assert_eq!(
                    peek, None,
                    "{repeat:?}: a shuffle wrap cannot be predicted, got {peek:?} (next {got:?})"
                );
            }
        }
    }

    #[test]
    fn move_selected_noop() {
        let mut p = pl(4);
        p.dirty = false;
        p.selected = [1, 2].into();
        // Dropping inside or at either edge of the block changes nothing.
        for to in [1, 2, 3] {
            assert!(!p.move_selected(to));
        }
        p.selected.clear();
        assert!(!p.move_selected(0));
        assert!(!p.dirty);
    }

    #[test]
    fn duplicate_songs_by_tags() {
        let song = |path: &str, artist: Option<&str>, title: &str, ms: u64| {
            let mut t = Track::from_path(PathBuf::from(path));
            t.artist = artist.map(Into::into);
            t.title = Some(title.into());
            t.duration_ms = Some(ms);
            t
        };
        let mut p = Playlist::new("t");
        p.add([
            song("/a.mp3", Some("Ария"), "Беспечный ангел", 200_000),
            song("/b.mp3", Some("ария "), "беспечный ангел", 201_500),
            song("/c.mp3", Some("Ария"), "Беспечный ангел", 400_000),
            song("/d.mp3", None, "Беспечный ангел", 200_000),
            song("/e.mp3", Some("Kino"), "Gruppa krovi", 280_000),
        ]);
        p.current = Some(4);
        p.remove_duplicate_songs();
        let paths: Vec<_> = p.tracks.iter().map(|t| t.path.to_str().unwrap()).collect();
        assert_eq!(paths, ["/a.mp3", "/c.mp3", "/d.mp3", "/e.mp3"]);
        assert_eq!(p.current, Some(3));
    }

    fn queued_paths_of(p: &Playlist) -> Vec<String> {
        p.queue
            .iter()
            .map(|&q| p.tracks[q].path.display().to_string())
            .collect()
    }

    #[test]
    fn queue_overrides_linear_and_shuffle() {
        for shuffle in [false, true] {
            let mut p = pl(6);
            p.set_current(0);
            p.enqueue(4);
            p.enqueue(2);
            assert_eq!(p.peek_next(Repeat::Off, shuffle, true), Some(4));
            assert_eq!(p.next(Repeat::Off, shuffle, true), Some(4));
            assert_eq!(p.peek_next(Repeat::Off, shuffle, true), Some(2));
            assert_eq!(p.next(Repeat::Off, shuffle, true), Some(2));
            assert_eq!(p.queue_pos(2), None);
            let after = p.peek_next(Repeat::Off, shuffle, true);
            assert!(after.is_some());
            if shuffle {
                // Playback continues from the last queued track's shuffle slot.
                let pos = p.shuffle_order.iter().position(|&i| i == 2).unwrap();
                assert_eq!(after, p.shuffle_order.get(pos + 1).copied());
            } else {
                assert_eq!(after, Some(3));
            }
            assert_eq!(p.next(Repeat::Off, shuffle, true), after);
        }
    }

    #[test]
    fn queue_overrides_repeat_one_auto() {
        let mut p = pl(4);
        p.set_current(1);
        p.enqueue(3);
        assert_eq!(p.next(Repeat::One, false, true), Some(3));
        assert_eq!(p.next(Repeat::One, false, true), Some(3));
    }

    #[test]
    fn toggle_queued_adds_then_removes() {
        let mut p = pl(5);
        p.enqueue(3);
        p.toggle_queued(&[1, 3, 4].into());
        assert_eq!(p.queue, VecDeque::from([3, 1, 4]));
        p.toggle_queued(&[1, 3, 4].into());
        assert!(p.queue.is_empty());
        p.toggle_queued(&[9].into());
        assert!(p.queue.is_empty());
    }

    #[test]
    fn queue_remaps_on_remove() {
        let mut p = pl(6);
        p.enqueue(4);
        p.enqueue(1);
        p.enqueue(5);
        p.remove(&[0, 1].into());
        assert_eq!(p.queue, VecDeque::from([2, 3]));
        assert_eq!(queued_paths_of(&p), ["/m/4.mp3", "/m/5.mp3"]);
    }

    #[test]
    fn remove_reports_rows_queue_and_current() {
        let mut p = pl(5);
        p.set_current(3);
        for i in [4, 3, 1] {
            p.enqueue(i);
        }
        let r = p.remove(&[1, 3].into());
        let rows: Vec<_> = r
            .rows
            .iter()
            .map(|(i, t)| (*i, t.path.display().to_string()))
            .collect();
        assert_eq!(
            rows,
            [(1, "/m/1.mp3".to_string()), (3, "/m/3.mp3".to_string())]
        );
        assert_eq!(r.queue, [(1, 3), (2, 1)]);
        assert_eq!(r.current, Some(3));
        assert_eq!(r.resume, None);
    }

    /// Everything `restore` right after `remove` must give back.
    type Before = (
        Vec<PathBuf>,
        Option<usize>,
        VecDeque<usize>,
        Option<usize>,
        Option<usize>,
    );

    fn before(p: &mut Playlist) -> Before {
        (
            p.tracks.iter().map(|t| t.path.clone()).collect(),
            p.current,
            p.queue.clone(),
            p.resume_at,
            p.peek_next(Repeat::Off, false, true),
        )
    }

    #[test]
    fn restore_reverses_remove() {
        // Rows 0 and 4 share a path.
        let mut base = Playlist::new("t");
        base.add([0, 1, 2, 3, 0].map(|i| Track::from_path(PathBuf::from(format!("/m/{i}.mp3")))));
        for mask in 1u32..32 {
            let rows: BTreeSet<usize> = (0..5).filter(|i| mask & (1 << i) != 0).collect();
            for current in [None, Some(0), Some(1), Some(2), Some(3), Some(4)] {
                for queue in [vec![], vec![3, 1]] {
                    let mut p = base.clone();
                    p.current = current;
                    p.queue = queue.clone().into();
                    let was = before(&mut p);
                    let r = p.remove(&rows);
                    p.restore(r);
                    assert_eq!(
                        before(&mut p),
                        was,
                        "rows {rows:?} current {current:?} queue {queue:?}"
                    );
                }
            }
        }
        // The current row, then the row that would have played next.
        for (first, second) in [(2, 2), (4, 3)] {
            let mut p = base.clone();
            p.set_current(first);
            let was_first = before(&mut p);
            let a = p.remove(&[first].into());
            let was_second = before(&mut p);
            let b = p.remove(&[second].into());
            p.restore(b);
            assert_eq!(before(&mut p), was_second, "current {first}");
            p.restore(a);
            assert_eq!(before(&mut p), was_first, "current {first}");
        }
    }

    #[test]
    fn restore_keeps_later_edits() {
        // Tracks added after the removal stay.
        let mut p = pl(5);
        p.enqueue(4);
        let r = p.remove(&[1, 3].into());
        p.add(["/m/a.mp3", "/m/b.mp3"].map(|s| Track::from_path(PathBuf::from(s))));
        p.dirty = false;
        p.restore(r);
        assert_eq!(names(&p), ["0", "1", "2", "3", "4", "a", "b"]);
        assert_eq!(p.selected, [1, 3].into());
        assert!(p.dirty);
        assert_eq!(p.cursor, Some(1));
        assert_eq!(p.anchor, Some(1));
        assert_eq!(queued_paths_of(&p), ["/m/4.mp3"]);

        // The list became shorter than the old indices.
        let mut p = pl(5);
        let r = p.remove(&[3, 4].into());
        p.remove(&[0, 1].into());
        p.restore(r);
        assert_eq!(names(&p), ["2", "3", "4"]);

        // Another row became current meanwhile.
        let mut p = pl(5);
        p.set_current(2);
        let r = p.remove(&[2].into());
        p.set_current(0);
        p.restore(r);
        assert_eq!(p.current, Some(0));
        assert_eq!(p.resume_at, None);

        // Everything removed.
        let mut p = pl(3);
        let r = p.remove(&[0, 1, 2].into());
        p.restore(r);
        assert_eq!(p.cursor, Some(0));
        assert_eq!(p.anchor, Some(0));

        // Nothing removed: nothing changes.
        let mut p = pl(3);
        p.click(2, ClickMods::default());
        p.dirty = false;
        for indices in [BTreeSet::new(), BTreeSet::from([7])] {
            let r = p.clone().remove(&indices);
            assert!(r.rows.is_empty());
            p.restore(r);
            assert_eq!(p.selected, [2].into());
            assert_eq!(p.cursor, Some(2));
            assert!(!p.dirty);
        }
    }

    #[test]
    fn queue_remaps_on_move_sort_reverse() {
        let mut p = pl(5);
        p.enqueue(1);
        p.enqueue(4);
        p.selected = [4].into();
        assert!(p.move_selected(0));
        assert_eq!(queued_paths_of(&p), ["/m/1.mp3", "/m/4.mp3"]);
        p.reverse();
        assert_eq!(queued_paths_of(&p), ["/m/1.mp3", "/m/4.mp3"]);
        p.sort_by(|a, b| b.path.cmp(&a.path));
        assert_eq!(queued_paths_of(&p), ["/m/1.mp3", "/m/4.mp3"]);
        p.randomize();
        assert_eq!(queued_paths_of(&p), ["/m/1.mp3", "/m/4.mp3"]);
    }

    #[test]
    fn set_current_drops_from_queue() {
        let mut p = pl(4);
        p.enqueue(2);
        p.enqueue(3);
        p.set_current(2);
        assert_eq!(p.queue, VecDeque::from([3]));
    }

    #[test]
    fn clear_can_be_restored() {
        let mut p = pl(4);
        p.set_current(2);
        p.enqueue(3);
        p.enqueue(1);
        let all = names(&p);
        let removed = p.clear();
        assert!(p.tracks.is_empty());
        p.restore(removed);
        assert_eq!(names(&p), all);
        assert_eq!((p.current, p.resume_at), (Some(2), None));
        assert_eq!(p.queue, VecDeque::from([3, 1]));

        // The current row went first: from the middle, then from the end, where the
        // resume point is past the last row.
        for row in [2, 3] {
            let mut p = pl(4);
            p.set_current(row);
            p.remove(&[row].into());
            assert_eq!(p.resume_at, Some(row));
            let removed = p.clear();
            p.restore(removed);
            assert_eq!((p.len(), p.current, p.resume_at), (3, None, Some(row)));
        }
    }

    #[test]
    fn clear_empties_queue() {
        let mut p = pl(3);
        p.enqueue(1);
        p.clear();
        assert!(p.queue.is_empty());
    }

    #[test]
    fn queue_does_not_dirty() {
        let mut p = pl(3);
        p.dirty = false;
        p.enqueue(1);
        p.toggle_queued(&[2].into());
        p.next(Repeat::Off, false, false);
        assert!(!p.dirty);
    }

    #[test]
    fn shuffle_wrap_never_repeats_last() {
        for n in [2usize, 5] {
            let mut p = pl(n);
            let mut got = Vec::new();
            for _ in 0..40 * n {
                got.push(p.next(Repeat::All, true, true).expect("some"));
            }
            for w in got.windows(2) {
                assert_ne!(w[0], w[1], "n={n}: repeat across {got:?}");
            }
            for block in got.chunks(n) {
                let mut b = block.to_vec();
                b.sort();
                assert_eq!(b, (0..n).collect::<Vec<_>>(), "n={n}: block {block:?}");
            }
        }
    }

    #[test]
    fn prev_wraps_with_repeat_one() {
        let mut p = pl(4);
        p.set_current(0);
        assert_eq!(p.prev(Repeat::One, false), Some(3));
        let mut p = pl(4);
        p.set_current(0);
        p.remove(&[0].into());
        assert_eq!(p.prev(Repeat::One, false), Some(2));
        assert_eq!(path_of(&p), "/m/3.mp3");
    }

    #[test]
    fn add_invalidates_shuffle() {
        let mut p = pl(3);
        p.next(Repeat::Off, true, true);
        p.next(Repeat::Off, true, true);
        assert_eq!(p.shuffle_order.len(), 3);
        let before = path_of(&p);
        p.add((0..2).map(|i| Track::from_path(PathBuf::from(format!("/m/new{i}.mp3")))));
        assert!(p.shuffle_order.is_empty());
        assert_eq!(p.shuffle_pos, 0);
        assert_eq!(path_of(&p), before);
        assert!(p.next(Repeat::Off, true, true).is_some());
        assert_eq!(p.shuffle_order.len(), 5);
    }

    /// Starts shuffle on `p`, then makes `row` current again.
    fn shuffled_at(p: &mut Playlist, row: usize) {
        p.set_current(row);
        p.next(Repeat::Off, true, true);
        p.set_current(row);
        assert!(!p.shuffle_order.is_empty());
        p.dirty = false;
    }

    #[test]
    fn edits_invalidate_shuffle_and_keep_current() {
        // crop
        let mut p = pl(5);
        shuffled_at(&mut p, 3);
        p.selected = [1, 3].into();
        p.crop_selected();
        assert_eq!(names(&p), ["1", "3"]);
        assert_eq!(p.current, Some(1));
        assert!(p.shuffle_order.is_empty() && p.dirty);

        // remove_paths
        let dir = crate::config::test_dir("playlist-dead");
        let live = dir.join("live.mp3");
        std::fs::write(&live, b"").unwrap();
        let mut p = Playlist::new("t");
        p.add([
            Track::from_path(dir.join("dead0.mp3")),
            Track::from_path(live.clone()),
            Track::from_path(dir.join("dead2.mp3")),
        ]);
        shuffled_at(&mut p, 1);
        let dead = [dir.join("dead0.mp3"), dir.join("dead2.mp3")].into();
        assert_eq!(p.remove_paths(&dead).rows.len(), 2);
        assert_eq!(p.tracks.len(), 1);
        assert_eq!(p.current, Some(0));
        assert_eq!(p.tracks[0].path, live);
        assert!(p.shuffle_order.is_empty() && p.dirty);

        // remove_duplicates
        let mut p = Playlist::new("t");
        p.add(["a", "b", "a", "c"].map(|n| Track::from_path(PathBuf::from(format!("/m/{n}.mp3")))));
        shuffled_at(&mut p, 3);
        p.remove_duplicates();
        let paths: Vec<_> = p
            .tracks
            .iter()
            .map(|t| t.path.display().to_string())
            .collect();
        assert_eq!(paths, ["/m/a.mp3", "/m/b.mp3", "/m/c.mp3"]);
        assert_eq!(p.current, Some(2));
        assert_eq!(path_of(&p), "/m/c.mp3");
        assert!(p.shuffle_order.is_empty() && p.dirty);

        // remove_duplicate_songs
        let mut p = Playlist::new("t");
        let mk = |f: &str, title: &str, ms: u64| {
            let mut t = Track::from_path(PathBuf::from(format!("/m/{f}.mp3")));
            t.artist = Some("Artist".into());
            t.title = Some(title.into());
            t.duration_ms = Some(ms);
            t
        };
        let tracks = [
            mk("x1", "Song", 100_000),
            mk("x2", "Song", 101_000),
            mk("y", "Other", 90_000),
        ];
        p.add(tracks);
        shuffled_at(&mut p, 2);
        p.remove_duplicate_songs();
        assert_eq!(p.tracks.len(), 2);
        assert_eq!(path_of(&p), "/m/y.mp3");
        assert!(p.shuffle_order.is_empty() && p.dirty);
    }

    #[test]
    fn invert_selection_flips() {
        let mut p = pl(5);
        p.selected = [1, 3].into();
        p.cursor = Some(1);
        p.current = Some(2);
        p.invert_selection();
        assert_eq!(p.selected, [0, 2, 4].into());
        assert_eq!((p.cursor, p.current), (Some(1), Some(2)));
        p.invert_selection();
        assert_eq!(p.selected, [1, 3].into());
        assert_eq!((p.cursor, p.current), (Some(1), Some(2)));
        p.select_none();
        assert_eq!((p.cursor, p.current), (Some(1), Some(2)));
        p.invert_selection();
        assert_eq!(p.selected, [0, 1, 2, 3, 4].into());
        assert_eq!((p.cursor, p.current), (Some(1), Some(2)));
    }

    #[test]
    fn sort_and_randomize_keep_current_and_cursor() {
        let check = |p: &Playlist| {
            assert_eq!(path_of(p), "/m/7.mp3");
            let c = p.cursor.expect("cursor");
            assert_eq!(p.tracks[c].path, PathBuf::from("/m/12.mp3"));
        };
        let mut p = pl(20);
        p.set_current(7);
        p.cursor = Some(12);
        p.sort_by(|a, b| b.path.cmp(&a.path));
        check(&p);
        for _ in 0..20 {
            p.randomize();
            check(&p);
        }
    }

    #[test]
    fn sort_keeps_current_on_the_playing_duplicate() {
        let mut p = Playlist::new("t");
        p.add(
            [("/a", "a0"), ("/b", "b"), ("/a", "a2")].map(|(path, title)| {
                let mut t = Track::from_path(PathBuf::from(path));
                t.title = Some(title.into());
                t
            }),
        );
        p.set_current(2);
        p.cursor = Some(2);
        p.enqueue(0);
        p.enqueue(2);
        p.sort_by(|a, b| a.path.cmp(&b.path));
        assert_eq!(p.current, Some(1));
        assert_eq!(p.cursor, Some(1));
        assert_eq!(p.queue, VecDeque::from([0, 1]));
        assert_eq!(p.tracks[1].title.as_deref(), Some("a2"));
    }

    #[test]
    fn randomize_keeps_rows_with_duplicates() {
        let mut p = Playlist::new("t");
        p.add((0..8).map(|i| {
            let mut t = Track::from_path(PathBuf::from(["/x", "/y"][i % 2]));
            t.title = Some(format!("t{i}"));
            t
        }));
        p.set_current(5);
        p.cursor = Some(3);
        p.enqueue(1);
        p.enqueue(7);
        let title = |p: &Playlist, i: usize| p.tracks[i].title.clone().unwrap();
        for _ in 0..20 {
            p.randomize();
            assert_eq!(title(&p, p.current.unwrap()), "t5");
            assert_eq!(title(&p, p.cursor.unwrap()), "t3");
            let queued: Vec<String> = p.queue.iter().map(|&q| title(&p, q)).collect();
            assert_eq!(queued, ["t1", "t7"]);
        }
    }

    #[test]
    fn reorders_keep_rows_with_duplicates() {
        use rand::{Rng, SeedableRng, rngs::StdRng};

        const OPS: [&str; 5] = [
            "sort ascending",
            "sort descending",
            "randomize",
            "reverse",
            "move_selected",
        ];
        let title = |p: &Playlist, i: usize| p.tracks[i].title.clone().unwrap();
        let rows = |p: &Playlist| {
            (
                p.current.map(|i| title(p, i)),
                p.cursor.map(|i| title(p, i)),
                p.queue.iter().map(|&q| title(p, q)).collect::<Vec<_>>(),
            )
        };
        let titles = |p: &Playlist| {
            let mut all: Vec<String> = (0..p.len()).map(|i| title(p, i)).collect();
            all.sort();
            all
        };
        for seed in 0..300 {
            let mut rng = StdRng::seed_from_u64(seed);
            let n = rng.random_range(1..=12);
            let mut p = Playlist::new("t");
            p.add((0..n).map(|i| {
                let k = rng.random_range(0..3);
                let mut t = Track::from_path(PathBuf::from(format!("/d/{k}")));
                t.title = Some(format!("r{i}"));
                t
            }));
            p.set_current(rng.random_range(0..n));
            p.cursor = rng.random_bool(0.8).then(|| rng.random_range(0..n));
            let mut free: Vec<usize> = (0..n).collect();
            for _ in 0..rng.random_range(0..=4.min(n)) {
                p.enqueue(free.swap_remove(rng.random_range(0..free.len())));
            }
            let before = (rows(&p), titles(&p));

            let op = OPS[rng.random_range(0..OPS.len())];
            match op {
                "sort ascending" => p.sort_by(|a, b| a.path.cmp(&b.path)),
                "sort descending" => p.sort_by(|a, b| b.path.cmp(&a.path)),
                "randomize" => p.randomize(),
                "reverse" => p.reverse(),
                _ => {
                    p.selected = (0..n).filter(|_| rng.random_bool(0.4)).collect();
                    p.selected.insert(rng.random_range(0..n));
                    p.move_selected(rng.random_range(0..=n));
                }
            }

            // `randomize` draws from its own RNG, so the seed alone cannot replay it.
            let order: Vec<String> = (0..p.len()).map(|i| title(&p, i)).collect();
            assert_eq!(
                (rows(&p), titles(&p)),
                before,
                "seed {seed}, {op}, order {order:?}"
            );
            if op.starts_with("sort") {
                let index =
                    |t: &Track| -> usize { t.title.as_ref().unwrap()[1..].parse().unwrap() };
                for w in p.tracks.windows(2) {
                    let ordered = if op == "sort descending" {
                        w[0].path >= w[1].path
                    } else {
                        w[0].path <= w[1].path
                    };
                    assert!(ordered, "unordered: seed {seed}, {op}, order {order:?}");
                    assert!(
                        w[0].path != w[1].path || index(&w[0]) < index(&w[1]),
                        "unstable: seed {seed}, {op}, order {order:?}"
                    );
                }
            }
        }
    }

    fn paths(p: &Playlist) -> Vec<&str> {
        p.tracks.iter().map(|t| t.path.to_str().unwrap()).collect()
    }

    #[test]
    fn sort_by_artist_orders_album_disc_track() {
        let mut p = Playlist::new("t");
        let rows = [
            ("B", "x", 1, 1),
            ("a", "y", 1, 1),
            ("a", "x", 2, 1),
            ("a", "x", 1, 2),
            ("A", "x", 1, 1),
        ];
        p.add(
            rows.iter()
                .enumerate()
                .map(|(i, &(artist, album, disc, track))| Track {
                    artist: Some(artist.into()),
                    album: Some(album.into()),
                    disc_no: Some(disc),
                    track_no: Some(track),
                    ..Track::from_path(PathBuf::from(format!("/m/{i}")))
                }),
        );
        p.sort(SortKey::Artist);
        assert_eq!(paths(&p), ["/m/4", "/m/3", "/m/2", "/m/1", "/m/0"]);
    }

    #[test]
    fn sort_by_title_album_and_path() {
        let track = |path: &str, title: &str, album: Option<&str>| Track {
            title: Some(title.into()),
            album: album.map(Into::into),
            ..Track::from_path(PathBuf::from(path))
        };
        let mut start = Playlist::new("t");
        start.add([
            track("/m/c", "beta", Some("Y")),
            track("/m/a", "Gamma", None),
            track("/m/d", "alpha", Some("x")),
            track("/m/b", "Beta", Some("X")),
        ]);
        let sorted = |key| {
            let mut p = start.clone();
            p.sort(key);
            paths(&p).join(" ")
        };
        // "beta" and "Beta" are equal keys and keep their input order.
        assert_eq!(sorted(SortKey::Title), "/m/d /m/c /m/b /m/a");
        // No album sorts first; "x" and "X" are equal keys.
        assert_eq!(sorted(SortKey::Album), "/m/a /m/d /m/b /m/c");
        assert_eq!(sorted(SortKey::Path), "/m/a /m/b /m/c /m/d");
    }

    #[test]
    fn summed_lengths_stop_at_the_maximum() {
        let mut p = pl(2);
        for t in &mut p.tracks {
            t.duration_ms = Some(18_000_000_000_000_000_000);
        }
        p.selected = [0, 1].into();
        assert_eq!(p.total_duration_ms(), u64::MAX);
        assert_eq!(p.selected_duration_ms(), u64::MAX);
    }

    fn song(i: usize, artist: Option<&str>, title: Option<&str>, ms: Option<u64>) -> Track {
        let mut t = Track::from_path(PathBuf::from(format!("/m/{i}.mp3")));
        t.artist = artist.map(str::to_string);
        t.title = title.map(str::to_string);
        t.duration_ms = ms;
        t
    }

    /// The pairwise comparison `remove_duplicate_songs` replaced, as the reference.
    fn duplicate_songs_pairwise(tracks: &[Track]) -> BTreeSet<usize> {
        let mut kept: Vec<(String, String, Option<u64>)> = Vec::new();
        let mut dups = BTreeSet::new();
        for (i, t) in tracks.iter().enumerate() {
            let (Some(artist), Some(title)) = (&t.artist, &t.title) else {
                continue;
            };
            let key = (artist.trim().to_lowercase(), title.trim().to_lowercase());
            let same = kept.iter().any(|(a, ti, d)| {
                *a == key.0
                    && *ti == key.1
                    && match (d, t.duration_ms) {
                        (Some(a), Some(b)) => a.abs_diff(b) <= 2000,
                        _ => true,
                    }
            });
            if same {
                dups.insert(i);
            } else {
                kept.push((key.0, key.1, t.duration_ms));
            }
        }
        dups
    }

    #[test]
    fn duplicate_songs_match_the_pairwise_comparison() {
        use rand::{Rng, SeedableRng, rngs::StdRng};

        const NAMES: [Option<&str>; 5] = [Some("a"), Some(" A "), Some("b"), Some("B"), None];
        for seed in 0..500 {
            let mut rng = StdRng::seed_from_u64(seed);
            let mut p = Playlist::new("t");
            p.add((0..30).map(|i| {
                let artist = NAMES[rng.random_range(0..NAMES.len())];
                let title = NAMES[rng.random_range(0..NAMES.len())];
                let ms = match rng.random_range(0..8) {
                    0 => None,
                    1 => Some(u64::MAX),
                    _ => Some(rng.random_range(0..=12_000)),
                };
                song(i, artist, title, ms)
            }));
            let want = duplicate_songs_pairwise(&p.tracks);
            let got: BTreeSet<usize> = p
                .remove_duplicate_songs()
                .rows
                .iter()
                .map(|(i, _)| *i)
                .collect();
            assert_eq!(got, want, "seed {seed}");
        }
    }

    #[test]
    fn duplicate_song_lengths_are_compared_with_kept_rows() {
        let removed = |lengths: &[Option<u64>]| -> Vec<usize> {
            let mut p = Playlist::new("t");
            p.add(
                lengths
                    .iter()
                    .enumerate()
                    .map(|(i, &ms)| song(i, Some("a"), Some("t"), ms)),
            );
            let rows = p.remove_duplicate_songs().rows;
            rows.iter().map(|(i, _)| *i).collect()
        };
        assert_eq!(removed(&[Some(0), Some(1500), Some(3000)]), [1]);
        assert_eq!(removed(&[Some(0), Some(2000)]), [1]);
        assert_eq!(removed(&[Some(0), Some(2001)]), [0usize; 0]);
        assert_eq!(removed(&[Some(2001), Some(0)]), [0usize; 0]);
        assert_eq!(removed(&[None, Some(0)]), [1]);
        assert_eq!(removed(&[Some(0), None]), [1]);
        assert_eq!(removed(&[Some(u64::MAX), Some(u64::MAX - 2000)]), [1]);
        assert_eq!(removed(&[Some(u64::MAX), Some(0)]), [0usize; 0]);
    }

    /// Comparing rows pairwise takes far over the limit on either list.
    #[test]
    fn duplicate_songs_of_a_long_list_are_fast() {
        const ROWS: usize = 50_000;
        for (label, one_key) in [("different keys", false), ("one key", true)] {
            let mut p = Playlist::new("t");
            p.add((0..ROWS).map(|i| {
                let title = if one_key { 0 } else { i }.to_string();
                song(i, Some("a"), Some(&title), Some(3000 * i as u64))
            }));
            let start = std::time::Instant::now();
            let removed = p.remove_duplicate_songs();
            let took = start.elapsed();
            println!("{label}: {took:?}");
            assert!(removed.is_empty(), "{label}");
            assert!(took.as_secs() < 3, "{label}: {took:?}");
        }
    }

    #[test]
    fn a_sort_key_is_made_once_per_row() {
        let mut p = pl(100);
        let mut calls = 0;
        p.sort_by_key_once(|t| {
            calls += 1;
            t.path.clone()
        });
        assert_eq!(calls, 100);
    }

    /// The comparisons `sort` used before it made one key per row, as the reference.
    #[test]
    fn sort_matches_the_pairwise_comparison() {
        use rand::{Rng, SeedableRng, rngs::StdRng};

        const TEXT: [Option<&str>; 5] = [None, Some(""), Some("a"), Some("A"), Some("b")];
        let lc = |s: &Option<String>| s.as_deref().unwrap_or("").to_lowercase();
        for seed in 0..300 {
            let mut rng = StdRng::seed_from_u64(seed);
            let mut p = Playlist::new("t");
            p.add((0..30).map(|i| {
                let mut text = || TEXT[rng.random_range(0..TEXT.len())].map(str::to_string);
                let (title, artist, album) = (text(), text(), text());
                // A file name of its own kind per row: rows without a title sort by it.
                let mut t = Track::from_path(PathBuf::from(format!("/{i}/{}", i % 3)));
                (t.title, t.artist, t.album) = (title, artist, album);
                t.disc_no = rng.random_bool(0.5).then(|| rng.random_range(1..3));
                t.track_no = rng.random_bool(0.5).then(|| rng.random_range(1..3));
                t
            }));
            for key in [
                SortKey::Title,
                SortKey::Artist,
                SortKey::Album,
                SortKey::Path,
            ] {
                let mut want = p.tracks.clone();
                want.sort_by(|a, b| match key {
                    SortKey::Title => a
                        .display_title()
                        .to_lowercase()
                        .cmp(&b.display_title().to_lowercase()),
                    SortKey::Artist => (lc(&a.artist), lc(&a.album), a.disc_no, a.track_no).cmp(&(
                        lc(&b.artist),
                        lc(&b.album),
                        b.disc_no,
                        b.track_no,
                    )),
                    SortKey::Album => (lc(&a.album), a.disc_no, a.track_no).cmp(&(
                        lc(&b.album),
                        b.disc_no,
                        b.track_no,
                    )),
                    SortKey::Path => a.path.cmp(&b.path),
                });
                let mut got = p.clone();
                got.sort(key);
                let paths = |t: &[Track]| t.iter().map(|t| t.path.clone()).collect::<Vec<_>>();
                assert_eq!(paths(&got.tracks), paths(&want), "seed {seed}, {key:?}");
            }
        }
    }
}
