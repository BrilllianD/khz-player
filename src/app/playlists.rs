use super::*;
use crate::config::is_blank;
use crate::job::{self, Terminal};
use crate::paths::{current_folder, resolve};
use crate::shortcuts::key_of;
use crate::ui::row_motion::Motion;
use crate::ui::tag_dialog::TagDialog;

/// More changed paths than this become one full scan.
const MAX_SCAN_PATHS: usize = 1000;

/// A scan asked for, and whether it shows nothing unless it fails.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ScanAsk {
    pub request: ScanRequest,
    pub quiet: bool,
}

impl ScanAsk {
    /// Sorts the paths and drops doubles; too many of them become a full scan.
    fn capped(mut self) -> Self {
        if let ScanRequest::Paths(changes) = &mut self.request {
            for list in [&mut changes.paths, &mut changes.left] {
                list.sort();
                list.dedup();
            }
            if changes.paths.len() > MAX_SCAN_PATHS {
                self.request = ScanRequest::Full { force: false };
            }
        }
        self
    }

    /// One scan that does the work of both, `other` being the later one; quiet only when both are.
    fn merge(self, other: Self) -> Self {
        use ScanRequest::{Full, Paths};
        let request = match (self.request, other.request) {
            (Full { force: a }, Full { force: b }) => Full { force: a || b },
            (full @ Full { .. }, Paths(_)) | (Paths(_), full @ Full { .. }) => full,
            (Paths(mut a), Paths(b)) => {
                a.extend(b);
                ScanRequest::Paths(a)
            }
        };
        let quiet = self.quiet && other.quiet;
        ScanAsk { request, quiet }.capped()
    }
}

/// Where the tracks of an add request go.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum AddTarget {
    List(usize),
    /// Fill tags of playlist entries that have no cached metadata.
    Fill,
    /// The target playlist was deleted; results are dropped.
    Dropped,
}

pub(super) struct AddRequest {
    pub(super) paths: Vec<PathBuf>,
    pub(super) target: AddTarget,
    pub(super) play: bool,
}

pub(super) struct AddJob {
    job: Job<AddEvent>,
    target: AddTarget,
    play: bool,
    played: bool,
    /// Paths of a `Fill` request that got no track back yet.
    unanswered: HashSet<PathBuf>,
}

#[cfg(test)]
impl AddJob {
    /// One with no thread, which appends to list `list`; the test sends its events.
    pub(super) fn fake(list: usize) -> (crossbeam_channel::Sender<AddEvent>, Self) {
        let (tx, job) = crate::job::fake();
        let add = Self {
            job,
            target: AddTarget::List(list),
            play: false,
            played: false,
            unanswered: HashSet::new(),
        };
        (tx, add)
    }
}

/// Paths a `remove-dead` job found missing on disk.
pub(super) struct DeadPaths(pub(super) HashSet<PathBuf>);

impl Terminal for DeadPaths {
    fn is_terminal(&self) -> bool {
        true
    }
}

/// A running "Remove missing files" request.
pub(super) struct DeadCheck {
    job: Job<DeadPaths>,
    target: AddTarget,
}

/// Removals kept for undo; the oldest goes first.
pub(super) const UNDO_DEPTH: usize = 20;

/// One removal that can be undone. Entries are never renumbered: a deleted list is an entry
/// itself and new lists are appended, so the lists are numbered as they were at its recording
/// by the time an entry is on top.
pub(super) enum Removal {
    /// Rows taken out of list `list`.
    Rows { list: usize, removed: Removed },
    /// A deleted list and its place; `stand_in`: it was the last one and "Default" was pushed.
    List {
        index: usize,
        list: Box<Playlist>,
        stand_in: bool,
    },
}

pub(super) const QUEUE_REFUSED: &str = "Queue works on the playing playlist only";

/// Said after a deletion, and taken back when it is undone.
fn deleted_notice() -> String {
    format!("Playlist deleted, {} to undo", key_of(Action::UndoRemove))
}

/// The empty "Default" list App starts with and falls back to after a delete;
/// dirty, so the next save persists it like any user-created list.
pub(super) fn default_playlist() -> Playlist {
    let mut p = Playlist::new("Default");
    p.dirty = true;
    p
}

/// True when adding rows to `active`'s queue must be refused: only the
/// playing list's queue is popped by `next()` and `TrackEnded`.
fn queue_refused(active: usize, playing_list: usize, loaded: bool, unqueue: bool) -> bool {
    !unqueue && loaded && active != playing_list
}

/// Marks entries still `Unread` whose path a Fill job got no track for as `Missing`.
fn mark_missing(playlists: &mut [Playlist], paths: &HashSet<PathBuf>) {
    if paths.is_empty() {
        return;
    }
    for t in playlists.iter_mut().flat_map(|p| p.tracks.iter_mut()) {
        if t.meta == Meta::Unread && paths.contains(&t.path) {
            t.meta = Meta::Missing;
        }
    }
}

impl App {
    pub fn track_for(&self, path: &Path) -> Track {
        adder::track_for(self.db.as_ref(), path)
    }

    /// Adds files, directories (recursively) and playlist files to the active playlist
    /// off the UI thread. With `play`, starts the first row added.
    pub fn add_paths(&mut self, paths: Vec<PathBuf>, play: bool) {
        let paths = paths
            .into_iter()
            .map(|p| {
                if is_blank(&p) {
                    p
                } else {
                    resolve(&p, &current_folder())
                }
            })
            .collect();
        self.add_queue.push_back(AddRequest {
            paths,
            target: AddTarget::List(self.active),
            play,
        });
        self.start_next_add();
    }

    pub(super) fn start_next_add(&mut self) {
        if self.add_job.is_some() {
            return;
        }
        if let Some(req) = self.add_queue.pop_front() {
            let unanswered = if req.target == AddTarget::Fill {
                req.paths.iter().cloned().collect()
            } else {
                HashSet::new()
            };
            let job = adder::start(req.paths, self.db_path.clone(), self.ctx.clone());
            self.add_job = Some(AddJob {
                job,
                target: req.target,
                play: req.play,
                played: false,
                unanswered,
            });
        }
    }

    /// Looks the grey rows at or under what the scan read up again, on an add job: it
    /// answers only for files that are there.
    pub(super) fn recheck_grey_rows(&mut self) {
        let scope: HashSet<&Path> = self.scan_scope.iter().map(PathBuf::as_path).collect();
        let mut seen = HashSet::new();
        let paths: Vec<PathBuf> = self
            .playlists
            .iter()
            .flat_map(|p| p.tracks.iter())
            .filter(|t| t.meta == Meta::Missing || self.failed.contains(&t.path))
            .map(|t| t.path.as_path())
            .filter(|p| p.ancestors().any(|a| scope.contains(a)) && seen.insert(*p))
            .map(Path::to_path_buf)
            .collect();
        if paths.is_empty() {
            return;
        }
        let waiting = self
            .add_queue
            .iter_mut()
            .find(|r| r.target == AddTarget::Fill);
        if let Some(req) = waiting {
            let asked: HashSet<PathBuf> = req.paths.iter().cloned().collect();
            req.paths
                .extend(paths.into_iter().filter(|p| !asked.contains(p)));
        } else {
            self.add_queue.push_back(AddRequest {
                paths,
                target: AddTarget::Fill,
                play: false,
            });
        }
        self.start_next_add();
    }

    /// True while an add job runs or requests wait.
    pub fn adding(&self) -> bool {
        self.add_job.is_some() || !self.add_queue.is_empty()
    }

    /// True when an earlier add request will start, or has just started, a track.
    pub(super) fn play_add_pending(&self) -> bool {
        self.add_job.as_ref().is_some_and(|j| j.play) || self.add_queue.iter().any(|r| r.play)
    }

    /// Removes the rows of `list` whose files are gone. The files are checked on a job;
    /// the rows are removed by path when it reports. A request for a list that is being
    /// checked is ignored.
    pub fn remove_missing_files(&mut self, list: usize) {
        let target = AddTarget::List(list);
        if self.dead_checks.iter().any(|c| c.target == target) {
            return;
        }
        let Some(pl) = self.playlists.get(list) else {
            return;
        };
        let paths: HashSet<PathBuf> = pl.tracks.iter().map(|t| t.path.clone()).collect();
        let paths: Vec<PathBuf> = paths.into_iter().collect();
        let job = job::spawn("remove-dead", self.ctx.clone(), move |sink, cancel| {
            let mut dead = HashSet::new();
            for p in paths {
                if cancel.is_set() {
                    break;
                }
                if !p.exists() {
                    dead.insert(p);
                }
            }
            sink.send(DeadPaths(dead));
        });
        self.dead_checks.push(DeadCheck { job, target });
    }

    pub(crate) fn handle_dead_events(&mut self) {
        let mut results = Vec::new();
        let mut lost = 0;
        self.dead_checks.retain_mut(|c| {
            for ev in c.job.poll() {
                match ev {
                    Poll::Event(DeadPaths(dead)) => results.push((c.target, dead)),
                    Poll::Lost => lost += 1,
                }
            }
            !c.job.is_finished()
        });
        for (target, dead) in results {
            if let AddTarget::List(i) = target
                && let Some(pl) = self.playlists.get_mut(i)
            {
                let removed = pl.remove_paths(&dead);
                if !removed.is_empty() {
                    self.finish_removal(i, removed);
                }
            }
        }
        for _ in 0..lost {
            self.toast("Removing missing files stopped unexpectedly".to_string());
        }
    }

    pub(super) fn handle_add_events(&mut self) {
        let Some(add) = &mut self.add_job else { return };
        let polled = add.job.poll();
        let finished = add.job.is_finished();
        let (target, play) = (add.target, add.play);
        let mut fill: Vec<Track> = Vec::new();
        for ev in polled {
            let ev = match ev {
                Poll::Event(ev) => ev,
                Poll::Lost => {
                    if let Some(j) = &mut self.add_job {
                        j.unanswered.clear();
                    }
                    if target != AddTarget::Fill {
                        self.toast("Adding files stopped unexpectedly".to_string());
                    }
                    continue;
                }
            };
            let ev = match ev {
                // Read before a tag write that has ended since.
                AddEvent::Tracks(mut tracks) => {
                    for t in &mut tracks {
                        if let Some(written) = self.tags.overtaken.get(&t.path) {
                            *t = written.clone();
                        }
                    }
                    AddEvent::Tracks(tracks)
                }
                other => other,
            };
            match ev {
                AddEvent::Tracks(tracks) => match target {
                    AddTarget::List(i) if i < self.playlists.len() => {
                        let start = self.playlists[i].len();
                        self.playlists[i].add(tracks);
                        self.after_playlist_edit();
                        let played = self.add_job.as_ref().is_some_and(|j| j.played);
                        if add_plays(play, played) {
                            self.play_index(i, start);
                            if let Some(j) = &mut self.add_job {
                                j.played = true;
                            }
                        }
                    }
                    AddTarget::Fill => {
                        if let Some(j) = &mut self.add_job {
                            for t in &tracks {
                                j.unanswered.remove(&t.path);
                            }
                        }
                        // The file is there, so an earlier failure no longer greys it.
                        for t in &tracks {
                            self.failed.remove(&t.path);
                        }
                        fill.extend(tracks);
                    }
                    _ => {}
                },
                AddEvent::Problem(msg) => {
                    if target != AddTarget::Fill {
                        self.toast(msg);
                    }
                }
                AddEvent::Done => {}
            }
        }
        if !fill.is_empty() {
            self.fill_metadata(fill);
        }
        if finished {
            self.tags.overtaken.clear();
            if let Some(job) = self.add_job.take() {
                mark_missing(&mut self.playlists, &job.unanswered);
            }
            self.start_next_add();
        }
    }

    /// Replaces playlist entries without cached metadata by freshly read tracks.
    pub(super) fn fill_metadata(&mut self, tracks: Vec<Track>) {
        // Not marked dirty: playlists store only paths.
        let now = self.now.as_ref().map(|n| n.path.clone());
        let r = refresh_entries(&mut self.playlists, now.as_deref(), &tracks, needs_metadata);
        self.after_entries_refreshed(r);
    }

    /// Gives mpv's length of the playing video to its rows that have none, and to the rows
    /// that got an earlier value from this load (the length of a growing file changes).
    pub(super) fn fill_length(&mut self) {
        let (Some(cur), Some(now)) = (&mut self.video_cur, &self.now) else {
            return;
        };
        let Some(ms) = now.duration.filter(|_| now.path == cur.path) else {
            return;
        };
        let ms = u64::try_from(ms.as_millis()).unwrap_or(u64::MAX);
        let old = cur.filled_ms;
        if old.is_some_and(|o| o / 1000 == ms / 1000) {
            return;
        }
        let qualifies =
            |t: &Track| t.path == cur.path && (t.duration_ms.is_none() || t.duration_ms == old);
        // Not marked dirty: playlists store only paths.
        let mut changed = false;
        for t in self.playlists.iter_mut().flat_map(|p| p.tracks.iter_mut()) {
            if qualifies(t) {
                t.duration_ms = Some(ms);
                changed = true;
            }
        }
        let now = self.now_track.clone().filter(&qualifies).map(|mut t| {
            t.duration_ms = Some(ms);
            t
        });
        if changed || now.is_some() {
            cur.filled_ms = Some(ms);
            self.after_entries_refreshed(Refreshed { changed, now });
        }
    }

    /// Follows entry changes: the playing track's title and MPRIS metadata, the prefetched next gain.
    pub(super) fn after_entries_refreshed(&mut self, r: Refreshed) {
        if let Some(fresh) = r.now {
            // While a file opens, MPRIS names that file, not the refreshed one.
            if let Some(info) = self.now.as_ref().filter(|_| self.opening_track().is_none()) {
                self.mpris.send(self.mpris_track(&fresh, info));
            }
            self.now_track = Some(fresh);
            self.sync_title();
        }
        if r.changed {
            if let Some(j) = &mut self.ui.modals.jump {
                j.invalidate();
            }
            self.refresh_prefetch();
        }
    }

    pub fn import_m3u_as_new(&mut self, path: &Path) {
        let path = resolve(path, &current_folder());
        if let Some(problem) = import_problem(&path) {
            self.toast(problem);
            return;
        }
        let name = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Imported".into());
        let idx = self.new_playlist(name);
        self.add_queue.push_back(AddRequest {
            paths: vec![path],
            target: AddTarget::List(idx),
            play: false,
        });
        self.start_next_add();
    }

    pub fn export_m3u(&mut self, path: &Path) {
        let path = resolve(path, &current_folder());
        let pl = &self.playlists[self.active];
        match m3u::write(&path, &pl.tracks) {
            Ok(left_out) => match left_out.first() {
                None => self.notice(format!("Saved {}", path.display())),
                Some(first) => {
                    let n = left_out.len();
                    let s = if n == 1 { "" } else { "s" };
                    self.toast(format!(
                        "Saved {} without {n} track{s}: an M3U list cannot hold a line break in a \
                         path ({})",
                        path.display(),
                        first.display().to_string().replace('\n', " ")
                    ));
                }
            },
            Err(e) => self.toast(format!("Cannot write {}: {e}", path.display())),
        }
    }

    pub fn unique_name(&self, base: &str) -> String {
        let base = if base.trim().is_empty() {
            "Playlist"
        } else {
            base.trim()
        };
        if !self.playlists.iter().any(|p| p.name == base) {
            return base.to_string();
        }
        (2..)
            .map(|n| format!("{base} {n}"))
            .find(|n| !self.playlists.iter().any(|p| &p.name == n))
            .expect("unbounded")
    }

    pub fn new_playlist(&mut self, name: String) -> usize {
        let mut p = Playlist::new(self.unique_name(&name));
        p.dirty = true;
        self.playlists.push(p);
        self.active = self.playlists.len() - 1;
        self.mark_cfg();
        self.active
    }

    pub fn rename_playlist(&mut self, idx: usize, name: String) {
        let name = name.trim().to_string();
        if name.is_empty() || idx >= self.playlists.len() || self.playlists[idx].name == name {
            return;
        }
        let name = self.unique_name(&name);
        self.playlists[idx].name = name;
        self.playlists[idx].dirty = true;
        self.mark_cfg();
    }

    pub fn delete_playlist(&mut self, idx: usize) {
        if idx >= self.playlists.len() {
            return;
        }
        let mut p = self.playlists.remove(idx);
        // `row_motion.due` names no list, so an effect not yet painted would run on the list shown next.
        self.ui.row_motion = Motion::default();
        let failed = match (&self.db, p.id) {
            (Some(db), Some(id)) => db::delete_playlist(db, id).err(),
            _ => None,
        };
        match failed {
            Some(e) => self.toast(format!("Could not delete playlist {}: {e}", p.name)),
            // SQLite can give the number of the deleted row to another list.
            None => p.id = None,
        }
        let stand_in = self.playlists.is_empty();
        if stand_in {
            self.playlists.push(default_playlist());
        }
        if let Some(j) = &mut self.add_job {
            j.target = retarget(j.target, idx);
            if j.target == AddTarget::Dropped {
                j.job.cancel();
            }
        }
        for r in &mut self.add_queue {
            r.target = retarget(r.target, idx);
        }
        self.dead_checks.retain_mut(|c| {
            c.target = retarget(c.target, idx);
            let keep = c.target != AddTarget::Dropped;
            if !keep {
                c.job.cancel();
            }
            keep
        });
        self.dl.queue.retarget(idx);
        let (active, playing_list, was_playing) =
            lists_after_delete(self.active, self.playing_list, idx, self.playlists.len());
        self.active = active;
        self.playing_list = playing_list;
        if was_playing {
            // The track keeps playing; next/prev continue in the visible list.
            self.t_prefetch(None);
        }
        // Positions of the remaining lists changed.
        for p in &mut self.playlists {
            p.dirty = true;
        }
        self.mark_cfg();
        self.push_removal(Removal::List {
            index: idx,
            list: Box::new(p),
            stand_in,
        });
        self.notice(deleted_notice());
    }

    /// Call after any change to playlist contents.
    pub fn after_playlist_edit(&mut self) {
        #[cfg(test)]
        {
            self.playlist_edits += 1;
        }
        if let Some(j) = &mut self.ui.modals.jump {
            j.invalidate();
        }
        // The rows it was made from are no longer the shown ones.
        self.ui.row_motion = Motion::default();
        self.mark_cfg();
        self.refresh_prefetch();
    }

    /// Runs `f` on list `i`, then `after_playlist_edit`; no list `i`, no-op.
    pub fn edit_playlist(&mut self, i: usize, f: impl FnOnce(&mut Playlist)) {
        let Some(p) = self.playlists.get_mut(i) else {
            return;
        };
        f(p);
        self.after_playlist_edit();
    }

    /// `edit_playlist` for an `f` that removes rows: what it took out can be undone.
    pub fn remove_rows(&mut self, i: usize, f: impl FnOnce(&mut Playlist) -> Removed) {
        let Some(p) = self.playlists.get_mut(i) else {
            return;
        };
        let removed = f(p);
        self.finish_removal(i, removed);
    }

    /// Follows the removal of `removed` from list `i`: undo, the edit, and the effect when the
    /// rows are on screen.
    fn finish_removal(&mut self, i: usize, removed: Removed) {
        let due = !removed.is_empty() && i == self.active && self.cfg.show_playlist;
        self.record_removal(i, removed);
        self.after_playlist_edit();
        self.ui.row_motion.due = due;
    }

    fn record_removal(&mut self, i: usize, removed: Removed) {
        if removed.is_empty() {
            return;
        }
        self.push_removal(Removal::Rows { list: i, removed });
    }

    fn push_removal(&mut self, r: Removal) {
        self.removals.push_back(r);
        if self.removals.len() > UNDO_DEPTH {
            self.removals.pop_front();
        }
    }

    /// The removal that undo would take back next, if it was from list `list`.
    pub fn last_removed(&self, list: usize) -> Option<&Removed> {
        match self.removals.back()? {
            Removal::Rows { list: l, removed } if *l == list => Some(removed),
            _ => None,
        }
    }

    /// Puts back the rows or the list of the last removal and shows the list. Playback does
    /// not change.
    pub fn undo_removal(&mut self) {
        match self.removals.pop_back() {
            Some(Removal::Rows { list, removed }) => self.restore_rows(list, removed),
            Some(Removal::List {
                index,
                list,
                stand_in,
            }) => self.restore_list(index, list, stand_in),
            None => {}
        }
    }

    fn restore_rows(&mut self, i: usize, removed: Removed) {
        let Some(p) = self.playlists.get_mut(i) else {
            return;
        };
        p.restore(removed);
        self.active = i;
        if let Some(&row) = p.selected.first() {
            self.ui.scroll_to = Some((row, ScrollMode::Nearest));
        }
        self.after_playlist_edit();
    }

    /// Puts a deleted list back at `index`, moves every held list number up, and saves.
    fn restore_list(&mut self, index: usize, mut list: Box<Playlist>, stand_in: bool) {
        // A tab menu names its list by number.
        egui::Popup::close_all(&self.ctx);
        // The newest message of a deletion is this one's, and it is no longer true.
        let msg = deleted_notice();
        if let Some(i) = self.ui.toasts.iter().rposition(|t| t.0 == msg) {
            self.ui.toasts.remove(i);
        }
        let replaced = stand_in && self.stand_in_is_vacant();
        if replaced {
            let stand_in = self.playlists.remove(0);
            match (list.id, stand_in.id) {
                (None, id) => list.id = id,
                // The list kept its row when the delete failed: the stand-in's row goes.
                (Some(_), Some(id)) => {
                    let failed = self
                        .db
                        .as_ref()
                        .and_then(|db| db::delete_playlist(db, id).err());
                    if let Some(e) = failed {
                        self.toast(format!("Could not delete playlist {}: {e}", stand_in.name));
                    }
                }
                (Some(_), None) => {}
            }
        }
        list.name = self.unique_name(&list.name);
        self.playlists.insert(index, *list);
        // The restored list took the stand-in's place, so no number moves.
        if !replaced {
            if let Some(j) = &mut self.add_job {
                j.target = retarget_back(j.target, index);
            }
            for r in &mut self.add_queue {
                r.target = retarget_back(r.target, index);
            }
            for c in &mut self.dead_checks {
                c.target = retarget_back(c.target, index);
            }
            self.dl.queue.retarget_back(index);
            if self.playing_list >= index {
                self.playing_list += 1;
            }
        }
        self.active = index;
        let shown = &self.playlists[index];
        if let Some(row) = shown.target_row().or(shown.current) {
            self.ui.scroll_to = Some((row, ScrollMode::Nearest));
        }
        for p in &mut self.playlists {
            p.dirty = true;
        }
        self.after_playlist_edit();
        // At once: until then the list is only in memory.
        self.save_now();
    }

    /// Whether list 0, the "Default" pushed for a deleted last list, can give up its place: it
    /// is as it was pushed and nothing is on its way to it.
    fn stand_in_is_vacant(&self) -> bool {
        let first = AddTarget::List(0);
        self.playlists
            .first()
            .is_some_and(|p| p.is_empty() && p.name == default_playlist().name)
            && self.add_job.as_ref().is_none_or(|j| j.target != first)
            && self.add_queue.iter().all(|r| r.target != first)
            && self.dead_checks.iter().all(|c| c.target != first)
            && !self.dl.queue.aims_at(0)
    }

    /// Asks first when the playlist has tracks; an empty one is handled at once.
    pub fn request_confirm(&mut self, c: Confirm) {
        let (Confirm::DeletePlaylist(i) | Confirm::ClearPlaylist(i)) = c;
        if self.playlists.get(i).is_some_and(|p| !p.is_empty()) {
            self.ui.modals.confirm = Some(c);
        } else {
            self.run_confirm(c);
        }
    }

    /// Does what a confirm question asked about.
    pub fn run_confirm(&mut self, c: Confirm) {
        match c {
            Confirm::DeletePlaylist(i) => self.delete_playlist(i),
            Confirm::ClearPlaylist(i) => self.clear_playlist(i),
        }
    }

    pub fn clear_playlist(&mut self, i: usize) {
        self.remove_rows(i, Playlist::clear);
    }

    pub fn remove_selected(&mut self) {
        // Removing the playing row keeps it playing; the playlist then continues
        // from the row that followed it, which after_playlist_edit prefetches.
        self.remove_rows(self.active, Playlist::remove_selected);
    }

    /// Whether the active list's queue may change. Queueing is refused with a
    /// toast when another list is playing, since only the playing list's queue
    /// is ever popped; queueing with nothing loaded makes the active list the
    /// playing one.
    fn queue_gate(&mut self, unqueue: bool) -> bool {
        if queue_refused(self.active, self.playing_list, self.now.is_some(), unqueue) {
            self.toast(QUEUE_REFUSED);
            return false;
        }
        if !unqueue && self.now.is_none() {
            self.playing_list = self.active;
        }
        true
    }

    /// Queues or unqueues the selected rows of the active list (the cursor row
    /// when nothing is selected), subject to `queue_gate`. The queue is session
    /// only: no config write.
    pub fn enqueue_selected(&mut self) {
        let pl = &self.playlists[self.active];
        let targets = if pl.selected.is_empty() {
            match pl.target_row() {
                Some(c) => std::collections::BTreeSet::from([c]),
                None => return,
            }
        } else {
            pl.selected.clone()
        };
        let mut valid = targets.iter().filter(|&&i| i < pl.len()).peekable();
        if valid.peek().is_none() {
            return;
        }
        let unqueue = valid.all(|&i| pl.queue_pos(i).is_some());
        if !self.queue_gate(unqueue) {
            return;
        }
        self.playlists[self.active].toggle_queued(&targets);
        self.refresh_prefetch();
    }

    /// Appends row `index` of the active list to its queue, subject to
    /// `queue_gate`.
    pub fn enqueue_row(&mut self, index: usize) {
        if index >= self.playlists[self.active].len() {
            return;
        }
        if !self.queue_gate(false) {
            return;
        }
        self.playlists[self.active].enqueue(index);
        self.refresh_prefetch();
    }

    /// Adds library tracks to the active playlist and queues every added row,
    /// subject to `queue_gate`.
    pub fn enqueue_library_tracks(&mut self, idx: &[usize]) {
        let tracks: Vec<Track> = idx
            .iter()
            .filter_map(|&i| self.library.get(i).cloned())
            .collect();
        if tracks.is_empty() {
            return;
        }
        if !self.queue_gate(false) {
            return;
        }
        append_queued(&mut self.playlists[self.active], tracks);
        self.after_playlist_edit();
    }

    pub fn add_library_tracks(&mut self, idx: &[usize], replace_and_play: bool) {
        let tracks: Vec<Track> = idx
            .iter()
            .filter_map(|&i| self.library.get(i).cloned())
            .collect();
        if tracks.is_empty() {
            return;
        }
        let list = self.active;
        if replace_and_play {
            // A replace is not undoable: no removal is recorded.
            self.playlists[list].clear();
        }
        let start = self.playlists[list].len();
        self.playlists[list].add(tracks);
        self.after_playlist_edit();
        if replace_and_play {
            self.play_index(list, start);
        }
    }

    /// Fixes the files by path now: the indices hold only until the library is loaded again.
    fn open_tag_dialog(&mut self, indices: &[usize]) {
        let mut seen = std::collections::HashSet::new();
        let paths: Vec<PathBuf> = indices
            .iter()
            .filter_map(|&i| self.library.get(i))
            .map(|t| t.path.clone())
            .filter(|p| seen.insert(p.clone()))
            .collect();
        if !paths.is_empty() {
            self.ui.modals.tags = Some(TagDialog::new(paths, &self.ctx));
        }
    }

    /// Executes a requested library action; shared by the library panel and `App::route_key`.
    pub fn apply_library_act(&mut self, act: Act) {
        match act {
            Act::Add(v) => self.add_library_tracks(&v, false),
            Act::Replace(v) => self.add_library_tracks(&v, true),
            Act::Enqueue(v) => self.enqueue_library_tracks(&v),
            Act::Info(i) => {
                if let Some(t) = self.library.get(i).cloned() {
                    self.open_info(t)
                }
            }
            Act::EditTags(v) => self.open_tag_dialog(&v),
        }
    }

    pub fn rescan(&mut self) {
        self.request_scan(ScanRequest::Full { force: false }, false);
    }

    /// Scans the library and re-reads the tags of every file, changed or not.
    pub fn reread_tags(&mut self) {
        self.request_scan(ScanRequest::Full { force: true }, false);
    }

    /// The configured library roots, counted from the home folder.
    pub(super) fn library_roots(&self) -> Vec<PathBuf> {
        expand_roots(&self.cfg.library_roots)
    }

    /// Starts a scan, or merges it into the one that waits for the running scan. A quiet scan
    /// shows nothing unless it fails.
    pub fn request_scan(&mut self, request: ScanRequest, quiet: bool) {
        // Any full scan does the work of the one that waits for the watcher.
        if matches!(request, ScanRequest::Full { .. }) {
            self.start_scan = None;
        }
        let ask = ScanAsk { request, quiet };
        if self.scan.is_some() || self.tags_busy() {
            self.scan_queued = Some(match self.scan_queued.take() {
                Some(waiting) => waiting.merge(ask),
                None => ask.capped(),
            });
            if !quiet {
                self.notice("Library scan queued");
            }
            return;
        }
        let roots = self.library_roots();
        if roots.is_empty() {
            if !quiet {
                self.toast("No music folders yet: add one in Settings, Library");
            }
            return;
        }
        let request = ask.capped().request;
        self.scan_quiet = quiet;
        self.scan_progress = (!quiet).then_some((0, 0));
        self.scan_scope = match &request {
            ScanRequest::Full { .. } => roots.clone(),
            ScanRequest::Paths(changes) => changes.paths.clone(),
        };
        self.scan_roots = roots;
        #[cfg(test)]
        {
            self.scans_started += 1;
            self.full_scans += usize::from(matches!(request, ScanRequest::Full { .. }));
        }
        self.scan = Some(scanner::start(
            self.cfg.library_roots.clone(),
            self.db_path.clone(),
            request,
            self.ctx.clone(),
        ));
    }
}

/// Why `path` cannot be imported as an M3U playlist, if it cannot.
fn import_problem(path: &Path) -> Option<String> {
    match std::fs::metadata(path) {
        Err(e) => Some(format!("Cannot read {}: {e}", path.display())),
        Ok(m) if !m.is_file() => Some(format!("Not a file: {}", path.display())),
        Ok(_) if !crate::library::adder::is_playlist_file(path) => {
            Some(format!("Not an M3U playlist: {}", path.display()))
        }
        Ok(_) => std::fs::File::open(path)
            .err()
            .map(|e| format!("Cannot read {}: {e}", path.display())),
    }
}

/// Result of `refresh_entries`.
pub(super) struct Refreshed {
    /// Some playlist entry now differs.
    pub changed: bool,
    /// Fresh data for the playing track, when it is in `fresh`.
    pub now: Option<Track>,
}

/// `fill_metadata` refreshes only entries whose tags were never read or whose file was missing.
fn needs_metadata(old: &Track, _fresh: &Track) -> bool {
    matches!(old.meta, Meta::Unread | Meta::Missing)
}

/// The same file may have got its length from playback, which the DB lacks.
pub(super) fn keep_length(old: &Track, new: &mut Track) {
    if old.meta == new.meta && old.size == new.size {
        new.duration_ms = new.duration_ms.or(old.duration_ms);
    }
}

/// Replaces playlist entries that `replace(old, fresh)` accepts by their `fresh` counterpart by path.
pub(super) fn refresh_entries(
    playlists: &mut [Playlist],
    now: Option<&Path>,
    fresh: &[Track],
    replace: impl Fn(&Track, &Track) -> bool,
) -> Refreshed {
    let by_path: std::collections::HashMap<&Path, &Track> =
        fresh.iter().map(|t| (t.path.as_path(), t)).collect();
    let mut changed = false;
    for pl in playlists {
        for t in &mut pl.tracks {
            if let Some(f) = by_path.get(t.path.as_path())
                && replace(t, f)
            {
                let mut new = (*f).clone();
                keep_length(t, &mut new);
                if *t != new {
                    *t = new;
                    changed = true;
                }
            }
        }
    }
    let now = now.and_then(|p| by_path.get(p)).map(|t| (*t).clone());
    Refreshed { changed, now }
}

/// Appends `tracks` to `pl` and queues every row the append added.
fn append_queued(pl: &mut Playlist, tracks: Vec<Track>) {
    let start = pl.len();
    pl.add(tracks);
    for i in start..pl.len() {
        pl.enqueue(i);
    }
}

/// Only the first batch of an add request that asked to play starts playback.
fn add_plays(play: bool, played: bool) -> bool {
    play && !played
}

/// The add or download target after list `removed` was deleted.
pub(super) fn retarget(t: AddTarget, removed: usize) -> AddTarget {
    match t {
        AddTarget::List(i) if i == removed => AddTarget::Dropped,
        AddTarget::List(i) if i > removed => AddTarget::List(i - 1),
        other => other,
    }
}

/// The target after a list was inserted at `at`; the reverse of `retarget`.
pub(super) fn retarget_back(t: AddTarget, at: usize) -> AddTarget {
    match t {
        AddTarget::List(i) if i >= at => AddTarget::List(i + 1),
        other => other,
    }
}

/// New active list, new playing list and whether the playing list was the
/// removed one, after list `removed` was deleted. `len_after` counts the
/// lists left (at least 1).
fn lists_after_delete(
    active: usize,
    playing_list: usize,
    removed: usize,
    len_after: usize,
) -> (usize, usize, bool) {
    debug_assert!(len_after > 0);
    let fix = |i: usize| if i > removed { i - 1 } else { i };
    let active = fix(active).min(len_after - 1);
    if playing_list == removed {
        (active, active, true)
    } else {
        (active, fix(playing_list), false)
    }
}

/// The playlist tab `forward` steps from `active`, wrapping around; `len` 0 or 1 keeps `active`.
pub(super) fn cycled(active: usize, len: usize, forward: bool) -> usize {
    match len {
        0 | 1 => active,
        _ if forward => (active + 1) % len,
        _ => (active + len - 1) % len,
    }
}

#[cfg(test)]
mod tests {
    use super::super::persist::save_lists;
    use super::*;
    use crate::download::DownloadEvent;
    use crossbeam_channel::Sender;
    use std::collections::VecDeque;

    #[test]
    fn default_playlist_is_dirty_and_empty() {
        let p = default_playlist();
        assert_eq!(p.name, "Default");
        assert!(p.dirty);
        assert!(p.is_empty());
        assert!(p.id.is_none());
    }

    #[test]
    fn scan_asks_merge() {
        use ScanRequest::{Full, Paths};

        fn names(range: std::ops::Range<usize>) -> Vec<PathBuf> {
            range.map(|i| format!("/m/{i:04}.wav").into()).collect()
        }
        let full = |force| Full { force };
        let paths = |range| Paths(names(range).into());
        let mut doubled = names(0..MAX_SCAN_PATHS + 1);
        doubled.push(doubled[0].clone());
        let cases = [
            ("full, full", full(false), full(false), full(false)),
            ("forced, full", full(true), full(false), full(true)),
            ("full, forced", full(false), full(true), full(true)),
            ("forced, forced", full(true), full(true), full(true)),
            ("forced, paths", full(true), paths(0..2), full(true)),
            ("full, paths", full(false), paths(0..2), full(false)),
            ("paths, forced", paths(0..2), full(true), full(true)),
            ("paths, full", paths(0..2), full(false), full(false)),
            ("a double", paths(1..3), paths(0..2), paths(0..3)),
            ("1000", paths(0..600), paths(400..1000), paths(0..1000)),
            ("1001", paths(0..600), paths(600..1001), full(false)),
            (
                "1001 with a double",
                Paths(doubled.into()),
                paths(0..1),
                full(false),
            ),
        ];
        for (what, waiting, new, want) in cases {
            for (a, b) in [(false, false), (false, true), (true, false), (true, true)] {
                let ask = |request: &ScanRequest, quiet| ScanAsk {
                    request: request.clone(),
                    quiet,
                };
                assert_eq!(
                    ask(&waiting, a).merge(ask(&new, b)),
                    ask(&want, a && b),
                    "{what}, quiet {a} {b}"
                );
            }
        }
    }

    #[test]
    fn merged_scan_asks_keep_what_was_seen_leaving() {
        use crate::library::scanner::Changes;
        use ScanRequest::{Full, Paths};

        let found = |paths: &[&str], left: &[&str], found: &[&str]| {
            let list = |names: &[&str]| names.iter().map(PathBuf::from).collect();
            Paths(Changes {
                paths: list(paths),
                left: list(left),
                found: list(found),
            })
        };
        let changes = |paths: &[&str], left: &[&str]| found(paths, left, &[]);
        let many = |range: std::ops::Range<usize>| {
            let list: Vec<PathBuf> = range.map(|i| format!("/m/{i:04}.wav").into()).collect();
            Paths(Changes {
                paths: list.clone(),
                left: list,
                found: Vec::new(),
            })
        };
        let full = Full { force: false };
        let cases = [
            (
                "both lists are joined",
                changes(&["/m/b", "/m/c"], &["/m/b"]),
                changes(&["/m/a", "/m/d"], &["/m/a"]),
                changes(&["/m/a", "/m/b", "/m/c", "/m/d"], &["/m/a", "/m/b"]),
            ),
            (
                "seen leaving twice",
                changes(&["/m/a"], &["/m/a"]),
                changes(&["/m/a"], &["/m/a"]),
                changes(&["/m/a"], &["/m/a"]),
            ),
            (
                "came back later",
                changes(&["/m/a", "/m/b"], &["/m/a", "/m/b"]),
                found(&["/m/a"], &[], &["/m/a"]),
                changes(&["/m/a", "/m/b"], &["/m/b"]),
            ),
            (
                "came back later, and only that is known",
                changes(&["/m/a", "/m/b"], &["/m/a", "/m/b"]),
                found(&[], &[], &["/m/a"]),
                changes(&["/m/a", "/m/b"], &["/m/b"]),
            ),
            (
                "came back later with its folder",
                changes(&["/m/x"], &["/m/x/a.wav"]),
                found(&["/m/x"], &[], &["/m/x"]),
                changes(&["/m/x"], &[]),
            ),
            (
                "a folder that has a file again",
                changes(&["/m/x"], &["/m/x"]),
                found(&["/m/x/a.wav"], &[], &["/m/x/a.wav"]),
                changes(&["/m/x", "/m/x/a.wav"], &[]),
            ),
            (
                "came back and left again",
                changes(&["/m/a"], &["/m/a"]),
                found(&["/m/a"], &["/m/a"], &["/m/a"]),
                changes(&["/m/a"], &["/m/a"]),
            ),
            (
                "listed later, not found",
                changes(&["/m/a"], &["/m/a"]),
                changes(&["/m/a"], &[]),
                changes(&["/m/a"], &["/m/a"]),
            ),
            (
                "left after a change",
                changes(&["/m/a"], &[]),
                changes(&["/m/a"], &["/m/a"]),
                changes(&["/m/a"], &["/m/a"]),
            ),
            (
                "emptied, and its folder removed later",
                changes(&["/m/x/a.wav"], &["/m/x/a.wav"]),
                changes(&["/m/x"], &[]),
                changes(&["/m/x", "/m/x/a.wav"], &["/m/x/a.wav"]),
            ),
            ("too many", many(0..600), many(600..1001), full.clone()),
            ("a full scan first", full.clone(), many(0..1), full.clone()),
            ("a full scan later", many(0..1), full.clone(), full.clone()),
        ];
        for (what, waiting, new, want) in cases {
            let ask = |request| ScanAsk {
                request,
                quiet: true,
            };
            assert_eq!(ask(waiting).merge(ask(new)), ask(want), "{what}");
        }
    }

    #[test]
    fn a_scan_without_folders_points_to_settings() {
        let cfg = Config {
            library_roots: Vec::new(),
            ..Config::default()
        };
        let (mut app, _ports) = App::for_test(cfg, None);
        app.rescan();
        assert!(app.scan.is_none() && app.scan_progress.is_none());
        let said: Vec<&str> = app.ui.toasts.iter().map(|t| t.0.as_str()).collect();
        assert_eq!(said, ["No music folders yet: add one in Settings, Library"]);
    }

    #[test]
    fn import_problem_names_the_bad_path() {
        let dir = std::env::temp_dir().join(format!("khz-import-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let txt = dir.join("a.txt");
        let m3u = dir.join("a.m3u");
        std::fs::write(&txt, "x").unwrap();
        std::fs::write(&m3u, "#EXTM3U\n").unwrap();
        let missing = dir.join("missing.m3u");
        assert!(
            import_problem(&missing)
                .unwrap()
                .starts_with("Cannot read ")
        );
        assert!(import_problem(&dir).unwrap().starts_with("Not a file: "));
        assert!(
            import_problem(&txt)
                .unwrap()
                .starts_with("Not an M3U playlist: ")
        );
        assert_eq!(import_problem(&m3u), None);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let locked = dir.join("locked.m3u");
            std::fs::write(&locked, "#EXTM3U\n").unwrap();
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
            if std::fs::File::open(&locked).is_err() {
                assert!(import_problem(&locked).unwrap().starts_with("Cannot read "));
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn queue_rule_follows_playing_list() {
        assert!(queue_refused(1, 0, true, false));
        assert!(!queue_refused(0, 0, true, false));
        assert!(!queue_refused(1, 0, true, true));
        assert!(!queue_refused(1, 0, false, false));
    }

    #[test]
    fn queue_gate_refuses_toasts_and_adopts() {
        // List 1 is visible, list 0 is the playing one.
        let setup = |loaded: bool| {
            let mut cfg = crate::config::Config::default();
            cfg.video.enabled = false;
            let (mut app, ports) = App::for_test(cfg, None);
            app.playlists = ["A", "B"]
                .iter()
                .map(|name| {
                    let mut pl = Playlist::new(*name);
                    pl.add([Track::from_path(PathBuf::from("/m/0.mp3"))]);
                    pl
                })
                .collect();
            app.active = 1;
            app.playing_list = 0;
            app.now = loaded.then(|| crate::audio::decoder::TrackInfo {
                path: "/m/0.mp3".into(),
                sample_rate: Some(48_000),
                channels: Some(2),
                duration: None,
                kbps: None,
                codec: String::new(),
            });
            (app, ports)
        };
        let refusals =
            |app: &App| -> Vec<String> { app.ui.toasts.iter().map(|t| t.0.clone()).collect() };

        let (mut app, _ports) = setup(true);
        let before = refusals(&app).len();
        assert!(!app.queue_gate(false));
        assert_eq!(refusals(&app).len(), before + 1);
        assert_eq!(app.ui.toasts.last().unwrap().0, QUEUE_REFUSED);
        assert_eq!(app.playing_list, 0);
        assert!(app.queue_gate(true));
        assert_eq!(refusals(&app).len(), before + 1);
        assert_eq!(app.playing_list, 0);

        let (mut app, _ports) = setup(false);
        assert!(app.queue_gate(true));
        assert_eq!(app.playing_list, 0);
        assert!(app.queue_gate(false));
        assert_eq!(app.playing_list, 1);

        let (mut app, _ports) = setup(true);
        app.library = vec![Track::from_path(PathBuf::from("/m/lib.mp3"))];
        app.playlists[1].cursor = Some(0);
        let entry_points: [fn(&mut App); 3] = [
            |app| app.enqueue_selected(),
            |app| app.enqueue_row(0),
            |app| app.enqueue_library_tracks(&[0]),
        ];
        for enqueue in entry_points {
            let before = refusals(&app).len();
            enqueue(&mut app);
            assert_eq!(refusals(&app).len(), before + 1);
            assert_eq!(app.ui.toasts.last().unwrap().0, QUEUE_REFUSED);
            assert_eq!(app.playlists[1].queue_pos(0), None);
            assert_eq!(app.playlists[1].len(), 1);
            assert_eq!(app.playing_list, 0);
        }
    }

    #[test]
    fn refresh_entries_applies_filter_and_reports_changes() {
        let track = |p: &str, g: Option<f32>| Track {
            path: p.into(),
            replay_gain: crate::library::ReplayGain {
                track_gain_db: g,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut pls = vec![Playlist::default()];
        pls[0].tracks = vec![track("/a", None), track("/b", Some(1.0))];
        let fresh = [track("/a", Some(-3.0)), track("/b", Some(1.0))];
        let r = refresh_entries(&mut pls, Some(Path::new("/a")), &fresh, |o, n| o != n);
        assert!(r.changed);
        assert_eq!(pls[0].tracks[0].replay_gain.track_gain_db, Some(-3.0));
        assert_eq!(r.now.unwrap().path, PathBuf::from("/a"));
        let r = refresh_entries(&mut pls, None, &fresh, |o, n| o != n);
        assert!(!r.changed && r.now.is_none());
        let r = refresh_entries(&mut pls, None, &[track("/a", Some(9.0))], |_, _| false);
        assert!(!r.changed);

        // A length the fresh row lacks stays while the file's time and size are the same.
        let sized = |size, duration_ms| Track {
            path: "/a".into(),
            meta: Meta::Read { mtime: 1 },
            size,
            duration_ms,
            ..Default::default()
        };
        for (fresh, want) in [
            (sized(10, None), Some(5000)),
            (sized(11, None), None),
            (sized(10, Some(7000)), Some(7000)),
            (sized(11, Some(7000)), Some(7000)),
        ] {
            pls[0].tracks = vec![sized(10, Some(5000))];
            refresh_entries(&mut pls, None, &[fresh], |_, _| true);
            assert_eq!(pls[0].tracks[0].duration_ms, want);
        }

        // The kept length leaves the row equal to the old one: nothing changed.
        pls[0].tracks = vec![sized(10, Some(5000))];
        let r = refresh_entries(&mut pls, None, &[sized(10, None)], |o, n| o != n);
        assert!(!r.changed);
        assert_eq!(pls[0].tracks[0].duration_ms, Some(5000));
    }

    #[test]
    fn fill_replaces_only_unread_or_missing() {
        let track = |p: &str, meta| Track {
            path: p.into(),
            meta,
            ..Default::default()
        };
        let mut pls = vec![Playlist::default()];
        pls[0].tracks = vec![
            track("/a", Meta::Unread),
            track("/b", Meta::Missing),
            track("/c", Meta::Read { mtime: 3 }),
        ];
        let fresh = [
            track("/a", Meta::Read { mtime: 9 }),
            track("/b", Meta::Read { mtime: 9 }),
            track("/c", Meta::Read { mtime: 9 }),
        ];
        refresh_entries(&mut pls, None, &fresh, needs_metadata);
        assert_eq!(pls[0].tracks[0].meta, Meta::Read { mtime: 9 });
        assert_eq!(pls[0].tracks[1].meta, Meta::Read { mtime: 9 });
        assert_eq!(pls[0].tracks[2].meta, Meta::Read { mtime: 3 });
    }

    #[test]
    fn a_fill_poll_refreshes_the_rows_in_one_pass() {
        let (mut app, _ports) = App::for_test(Config::default(), None);
        let rows: Vec<Track> = (0..50_000)
            .map(|i| Track {
                path: format!("/m/{i}.mp3").into(),
                meta: Meta::Missing,
                ..Default::default()
            })
            .collect();
        app.playlists[0].tracks = rows.clone();
        app.failed = rows.iter().map(|t| t.path.clone()).collect();
        let (tx, job) = crate::job::fake::<AddEvent>();
        for t in &rows {
            tx.send(AddEvent::Tracks(vec![Track::from_path(t.path.clone())]))
                .unwrap();
        }
        app.add_job = Some(AddJob {
            job,
            target: AddTarget::Fill,
            play: false,
            played: false,
            unanswered: rows.iter().map(|t| t.path.clone()).collect(),
        });
        let start = Instant::now();
        app.handle_add_events();
        let elapsed = start.elapsed();
        assert!(app.failed.is_empty(), "a failed path stays grey");
        let grey = app.playlists[0]
            .tracks
            .iter()
            .filter(|t| t.meta == Meta::Missing)
            .count();
        assert_eq!(grey, 0, "a missing row stays grey");
        assert!(
            elapsed < Duration::from_secs(5),
            "a fill poll took {elapsed:?}"
        );
    }

    #[test]
    fn mark_missing_only_unread_in_set() {
        let track = |p: &str, meta| Track {
            path: p.into(),
            meta,
            title: Some("T".into()),
            ..Default::default()
        };
        let mut pls = vec![Playlist::default()];
        pls[0].tracks = vec![
            track("/a", Meta::Unread),
            track("/b", Meta::Unread),
            track("/c", Meta::Read { mtime: 3 }),
        ];
        let set: HashSet<PathBuf> = ["/a", "/c"].iter().map(PathBuf::from).collect();
        mark_missing(&mut pls, &set);
        assert_eq!(pls[0].tracks[0].meta, Meta::Missing);
        assert_eq!(pls[0].tracks[0].title.as_deref(), Some("T"));
        assert_eq!(pls[0].tracks[1].meta, Meta::Unread);
        assert_eq!(pls[0].tracks[2].meta, Meta::Read { mtime: 3 });
    }

    #[test]
    fn add_plays_first_batch_only() {
        assert!(add_plays(true, false));
        assert!(!add_plays(true, true));
        assert!(!add_plays(false, false));
    }

    #[test]
    fn append_queued_queues_new_rows_in_order() {
        let track = |p: &str| Track {
            path: p.into(),
            ..Default::default()
        };
        let mut pl = Playlist::default();
        pl.tracks = vec![track("/a"), track("/b")];
        pl.enqueue(0);
        append_queued(&mut pl, vec![track("/c"), track("/d"), track("/e")]);
        assert_eq!(pl.len(), 5);
        assert_eq!(pl.queue_pos(0), Some(0));
        assert_eq!(pl.queue_pos(1), None, "the old row stays unqueued");
        assert_eq!(pl.queue_pos(2), Some(1));
        assert_eq!(pl.queue_pos(3), Some(2));
        assert_eq!(pl.queue_pos(4), Some(3));
    }

    #[test]
    fn retarget_after_delete() {
        assert_eq!(retarget(AddTarget::List(0), 1), AddTarget::List(0));
        assert_eq!(retarget(AddTarget::List(1), 1), AddTarget::Dropped);
        assert_eq!(retarget(AddTarget::List(2), 1), AddTarget::List(1));
        assert_eq!(retarget(AddTarget::Fill, 1), AddTarget::Fill);
        assert_eq!(retarget(AddTarget::Dropped, 1), AddTarget::Dropped);
    }

    #[test]
    fn lists_after_delete_rules() {
        assert_eq!(lists_after_delete(2, 0, 1, 3), (1, 0, false));
        assert_eq!(lists_after_delete(1, 1, 1, 2), (1, 1, true));
        assert_eq!(lists_after_delete(2, 2, 2, 2), (1, 1, true));
        assert_eq!(lists_after_delete(0, 2, 0, 2), (0, 1, false));
        assert_eq!(lists_after_delete(0, 0, 0, 1), (0, 0, true));
    }

    #[test]
    fn cycled_wraps() {
        assert_eq!(cycled(0, 3, true), 1);
        assert_eq!(cycled(2, 3, true), 0);
        assert_eq!(cycled(0, 3, false), 2);
        assert_eq!(cycled(1, 3, false), 0);
        assert_eq!(cycled(0, 1, true), 0);
        assert_eq!(cycled(0, 0, false), 0);
    }

    #[test]
    fn deleting_playing_list_drops_prefetch() {
        // Lists A, B, C with B visible; deletes B while `playing_list` is playing.
        let delete_b = |playing_list: usize| {
            let mut cfg = crate::config::Config::default();
            cfg.video.enabled = false;
            let (mut app, ports) = App::for_test(cfg, None);
            app.playlists = ["A", "B", "C"]
                .iter()
                .enumerate()
                .map(|(i, name)| {
                    let mut pl = Playlist::new(*name);
                    pl.add([crate::library::Track::from_path(PathBuf::from(format!(
                        "/m/{i}.mp3"
                    )))]);
                    pl
                })
                .collect();
            app.active = 1;
            app.playing_list = playing_list;
            app.delete_playlist(1);
            (app, ports.commands.try_iter().collect::<Vec<_>>())
        };

        let (app, got) = delete_b(1);
        assert!(
            matches!(got[..], [crate::audio::Command::PrefetchNext(None)]),
            "{got:?}"
        );
        let names: Vec<&str> = app.playlists.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["A", "C"]);
        assert_eq!((app.active, app.playing_list), (1, 1));
        assert!(app.cfg_changed.is_some());

        let (app, got) = delete_b(0);
        assert!(got.is_empty(), "{got:?}");
        assert_eq!(app.playing_list, 0);
    }

    fn wait_dead(app: &mut App) {
        let start = std::time::Instant::now();
        loop {
            app.handle_dead_events();
            if app.dead_checks.is_empty() {
                return;
            }
            assert!(
                start.elapsed() < std::time::Duration::from_secs(5),
                "remove-dead did not finish"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    fn finish_adds(app: &mut App) {
        let start = std::time::Instant::now();
        loop {
            app.handle_add_events();
            if app.add_job.is_none() && app.add_queue.is_empty() {
                return;
            }
            assert!(
                start.elapsed() < std::time::Duration::from_secs(10),
                "add did not finish"
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    #[test]
    fn every_spelling_reaches_the_library_row() {
        use crate::library::tags;
        use crate::mpris::{forward_url, path_from_file_url};
        use crate::paths::current_folder;
        use crate::paths::tests::relative;

        let dir = crate::config::test_dir("one-path");
        let a = dir.join("a");
        let b = dir.join("b");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let file = b.join("x.wav");
        crate::library::scanner::tests::write_wav(&file, 800);
        let list = a.join("l.m3u");
        std::fs::write(&list, "../b/x.wav\n").unwrap();

        let db_file = dir.join("lib.db");
        let conn = db::open(&db_file).unwrap();
        let mut row = tags::read(&file);
        row.title = Some("from the library".into());
        db::upsert_one(&conn, &row).unwrap();
        let (mut app, _ports) = App::for_test(Config::default(), Some(conn));
        app.db_path = db_file;

        let forwarded = |p: &Path| {
            let url = forward_url(&relative(p), &current_folder());
            path_from_file_url(&url).expect("a file URL")
        };
        let forwarded_file = forwarded(&file);
        let forwarded_list = forwarded(&list);
        let paths = [
            relative(&file),
            dir.join("a/../b/x.wav"),
            relative(&list),
            forwarded_file.clone(),
            forwarded_list.clone(),
        ];
        for p in paths {
            app.add_paths(vec![p], true);
            finish_adds(&mut app);
        }

        let add_text = relative(&file).to_str().unwrap().to_string();
        assert!(app.submit_prompt(PromptKind::AddPath, &add_text, false));
        finish_adds(&mut app);
        let import_text = relative(&list).to_str().unwrap().to_string();
        assert!(app.submit_prompt(PromptKind::ImportM3u, &import_text, false));
        finish_adds(&mut app);

        assert!(app.ui.toasts.is_empty(), "{:?}", app.ui.toasts);

        app.save_now();
        let stored = db::load_playlists(app.db.as_ref().unwrap()).unwrap();
        let tracks: Vec<_> = stored.iter().flat_map(|p| p.tracks.iter()).collect();
        assert_eq!(tracks.len(), 7);
        for t in &tracks {
            assert_eq!(t.path.as_os_str(), file.as_os_str());
            assert_eq!(t.title.as_deref(), Some("from the library"));
        }
        assert_eq!(forwarded_file.as_os_str(), file.as_os_str());
        assert_eq!(forwarded_list.as_os_str(), list.as_os_str());

        let out = relative(&dir.join("out.m3u"));
        let out_text = out.to_str().unwrap();
        assert!(app.submit_prompt(PromptKind::ExportM3u, out_text, false));
        let text = std::fs::read_to_string(dir.join("out.m3u")).unwrap();
        assert!(text.ends_with("\nb/x.wav\n"), "{text:?}");

        let before: usize = app.playlists.iter().map(|p| p.tracks.len()).sum();
        app.add_paths(vec![PathBuf::new()], false);
        finish_adds(&mut app);
        let after: usize = app.playlists.iter().map(|p| p.tracks.len()).sum();
        assert_eq!(after, before);
    }

    #[test]
    fn key_check_rows_plays_and_presets_of_0_9_1_are_found() {
        use crate::library::scanner::tests::{run_roots, write_wav};
        use crate::library::tags;
        use crate::paths::tests::relative;
        use std::os::unix::ffi::OsStringExt;

        let dir = crate::config::test_dir("key-check-0-9-1");
        let far_music = dir.join("far/music");
        let plain = dir.join("plain");
        let lists = dir.join("lists");
        let link = dir.join("link");
        for d in [&far_music, &plain, &lists] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::os::unix::fs::symlink(&far_music, &link).unwrap();

        let files = [
            plain.join("a.wav"),
            link.join("l.wav"),
            plain.join(std::ffi::OsString::from_vec(b"b\xff.wav".to_vec())),
        ];
        for f in &files {
            write_wav(f, 800);
        }

        let db_file = dir.join("lib.db");
        let conn = db::open(&db_file).unwrap();
        for f in &files {
            let mut row = tags::read(f);
            row.title = Some("as in 0.9.1".into());
            db::upsert_one(&conn, &row).unwrap();
            db::count_play(&conn, f, 7).unwrap();
            db::eq_auto_set(&conn, f, Some("Rock")).unwrap();
        }

        let roots = [plain.clone(), link.clone()];
        assert_eq!(run_roots(&roots, &db_file), (3, 0, 0, 0));

        let cfg = Config {
            library_roots: roots.to_vec(),
            eq: crate::config::EqConfig {
                auto: true,
                ..Default::default()
            },
            ..Config::default()
        };
        let (mut app, _ports) = App::for_test(cfg, Some(conn));
        app.db_path = db_file;
        app.play_stats = db::load_play_stats(app.db.as_ref().unwrap()).unwrap();

        for f in &files {
            let folder = f.parent().unwrap();
            let spelled = folder
                .join("../lists/..")
                .join(folder.file_name().unwrap())
                .join(f.file_name().unwrap());
            for p in [f.clone(), relative(f), spelled] {
                let before = app.playlists[app.active].len();
                app.add_paths(vec![p], true);
                finish_adds(&mut app);
                assert_eq!(app.playlists[app.active].len(), before + 1);
                let t = app.playlists[app.active].tracks.last().unwrap().clone();
                assert_eq!(t.path.as_os_str(), f.as_os_str());
                assert_eq!(t.title.as_deref(), Some("as in 0.9.1"));
                assert_eq!(app.play_stats[&t.path].plays, 1);
                app.cfg.eq.preset = "Flat".into();
                app.auto_eq_for(&t.path);
                assert_eq!(app.cfg.eq.preset, "Rock");
            }
        }
    }

    #[test]
    fn remove_missing_files_runs_off_thread() {
        let dir = crate::config::test_dir("app-remove-dead");
        let live = dir.join("live.mp3");
        std::fs::write(&live, b"").unwrap();
        let (mut app, _ports) = App::for_test(Config::default(), None);
        app.playlists[0].add([
            Track::from_path(dir.join("dead0.mp3")),
            Track::from_path(live.clone()),
            Track::from_path(dir.join("dead2.mp3")),
        ]);
        app.playlists[0].set_current(1);

        app.remove_missing_files(0);
        assert_eq!(app.playlists[0].len(), 3);

        wait_dead(&mut app);
        assert_eq!(app.playlists[0].len(), 1);
        assert_eq!(app.playlists[0].tracks[0].path, live);
        assert_eq!(app.playlists[0].current, Some(0));
    }

    /// The names of the files in list `i`.
    fn names(app: &App, i: usize) -> Vec<String> {
        let tracks = app.playlists[i].tracks.iter();
        tracks
            .map(|t| t.path.file_name().unwrap().to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn remove_missing_applies_by_path_after_edit() {
        let dir = crate::config::test_dir("app-remove-dead-edit");
        for live in ["live1.mp3", "live3.mp3"] {
            std::fs::write(dir.join(live), b"").unwrap();
        }
        let track = |name: &str| Track::from_path(dir.join(name));
        let (mut app, _ports) = App::for_test(Config::default(), None);
        app.playlists[0].add([track("dead0.mp3"), track("live1.mp3"), track("dead2.mp3")]);

        app.remove_missing_files(0);
        app.playlists[0].remove(&[0].into());
        app.playlists[0].add([track("live3.mp3")]);
        assert_eq!(names(&app, 0), ["live1.mp3", "dead2.mp3", "live3.mp3"]);

        wait_dead(&mut app);
        assert_eq!(names(&app, 0), ["live1.mp3", "live3.mp3"]);
    }

    #[test]
    fn remove_missing_coalesces_per_list() {
        let (mut app, _ports) = App::for_test(Config::default(), None);
        app.playlists = ["A", "B"].map(Playlist::new).into();

        app.remove_missing_files(0);
        app.remove_missing_files(0);
        assert_eq!(app.dead_checks.len(), 1);
        app.remove_missing_files(1);
        assert_eq!(app.dead_checks.len(), 2);

        wait_dead(&mut app);
        app.remove_missing_files(0);
        assert_eq!(app.dead_checks.len(), 1);
    }

    #[test]
    fn remove_missing_follows_list_delete() {
        let dir = crate::config::test_dir("app-remove-dead-delete");
        let live = dir.join("live.mp3");
        std::fs::write(&live, b"").unwrap();
        let abc = || {
            let (mut app, _ports) = App::for_test(Config::default(), None);
            app.playlists = ["A", "B", "C"].map(Playlist::new).into();
            for pl in &mut app.playlists {
                pl.add([
                    Track::from_path(dir.join("dead.mp3")),
                    Track::from_path(live.clone()),
                ]);
            }
            app
        };
        let both = ["dead.mp3", "live.mp3"];

        // A list before the checked one goes: the result follows the checked list.
        let mut app = abc();
        app.remove_missing_files(1);
        app.delete_playlist(0);
        wait_dead(&mut app);
        assert_eq!(app.playlists[0].name, "B");
        assert_eq!(names(&app, 0), ["live.mp3"]);
        assert_eq!(names(&app, 1), both);
        assert_eq!(app.removals.len(), 2);
        app.undo_removal();
        assert_eq!(names(&app, 0), both);
        assert_eq!(names(&app, 1), both);

        // The checked list goes: the result lands nowhere.
        let mut app = abc();
        app.remove_missing_files(1);
        app.delete_playlist(1);
        wait_dead(&mut app);
        assert_eq!(app.playlists[1].name, "C");
        assert_eq!(names(&app, 0), both);
        assert_eq!(names(&app, 1), both);
        assert_eq!(app.removals.len(), 1);
    }

    #[test]
    fn clear_playlist_empties_and_marks_cfg() {
        let mut cfg = crate::config::Config::default();
        cfg.video.enabled = false;
        let (mut app, _ports) = App::for_test(cfg, None);
        let mut pl = Playlist::new("A");
        pl.add(
            (0..3).map(|i| crate::library::Track::from_path(PathBuf::from(format!("/m/{i}.mp3")))),
        );
        app.playlists = vec![pl];
        app.cfg_changed = None;

        app.clear_playlist(5);
        assert!(app.cfg_changed.is_none());
        assert_eq!(app.playlists[0].len(), 3);

        app.clear_playlist(0);
        assert!(app.playlists[0].is_empty());
        assert!(app.cfg_changed.is_some());
    }

    #[test]
    fn playlist_edits_keep_rows_and_run_after_edit_once() {
        use crate::playlist::SortKey;

        // Rows as (path, title, artist, album); every `SortKey` orders them differently.
        const ROWS: [(u32, &str, &str, &str); 6] = [
            (3, "d", "e", "c"),
            (0, "f", "c", "a"),
            (5, "b", "a", "e"),
            (1, "e", "f", "b"),
            (4, "a", "d", "f"),
            (2, "c", "b", "d"),
        ];
        fn list() -> Playlist {
            let mut pl = Playlist::new("A");
            pl.add((0u32..).zip(ROWS).map(|(row, (n, title, artist, album))| {
                let mut t = Track::from_path(PathBuf::from(format!("/m/{n}")));
                t.title = Some(title.into());
                t.artist = Some(artist.into());
                t.album = Some(album.into());
                t.disc_no = Some(1 + row % 2);
                t.track_no = Some(6 - row);
                t
            }));
            pl.set_current(2);
            pl.cursor = Some(4);
            pl.enqueue(5);
            pl.enqueue(1);
            pl
        }
        let paths =
            |p: &Playlist| -> Vec<PathBuf> { p.tracks.iter().map(|t| t.path.clone()).collect() };
        let sorted_paths = |p: &Playlist| {
            let mut v = paths(p);
            v.sort();
            v
        };
        // Current path, cursor path, queued paths in queue order.
        let snapshot = |p: &Playlist| {
            let path = |i: usize| p.tracks[i].path.clone();
            let mut queued: Vec<usize> =
                (0..p.len()).filter(|&i| p.queue_pos(i).is_some()).collect();
            queued.sort_by_key(|&i| p.queue_pos(i));
            (
                p.current.map(path),
                p.cursor.map(path),
                queued.into_iter().map(path).collect::<Vec<_>>(),
            )
        };

        let mut cfg = crate::config::Config::default();
        cfg.video.enabled = false;
        let (mut app, _ports) = App::for_test(cfg, None);

        type Op = fn(&mut Playlist);
        let permutations: [(&str, Op); 6] = [
            ("title", |p| p.sort(SortKey::Title)),
            ("artist", |p| p.sort(SortKey::Artist)),
            ("album", |p| p.sort(SortKey::Album)),
            ("path", |p| p.sort(SortKey::Path)),
            ("reverse", Playlist::reverse),
            ("randomize", Playlist::randomize),
        ];
        for (name, op) in permutations {
            app.playlists = vec![list()];
            let p = &app.playlists[0];
            let (kept, all, input) = (snapshot(p), sorted_paths(p), paths(p));
            let before = app.playlist_edits;
            app.edit_playlist(0, op);
            let p = &app.playlists[0];
            assert_eq!(app.playlist_edits, before + 1, "{name}");
            assert_eq!(snapshot(p), kept, "{name}");
            assert_eq!(sorted_paths(p), all, "{name}");
            // A shuffle may return the input order.
            if name != "randomize" {
                assert_ne!(paths(p), input, "{name}");
            }
        }

        app.playlists = vec![list()];
        app.playlists[0].selected = [1, 2, 5].into();
        let (current, _, queued) = snapshot(&app.playlists[0]);
        let before = app.playlist_edits;
        app.remove_rows(0, Playlist::crop_selected);
        assert_eq!(app.playlist_edits, before + 1, "crop");
        // The cursor lands on the lowest removed row.
        assert_eq!(app.playlists[0].cursor, Some(0), "crop");
        assert_eq!(app.playlists[0].len(), 3);
        let (now_current, _, now_queued) = snapshot(&app.playlists[0]);
        assert_eq!((now_current, now_queued), (current, queued), "crop");

        let kept = snapshot(&app.playlists[0]);
        let before = app.playlist_edits;
        app.remove_rows(0, Playlist::remove_duplicates);
        assert_eq!(app.playlist_edits, before + 1, "no-op remove duplicates");
        assert_eq!(app.playlists[0].len(), 3);
        assert_eq!(snapshot(&app.playlists[0]), kept);

        // A copy of the first row right after it, so dropping it shifts every later row.
        type Dedup = (&'static str, fn(&mut Playlist) -> Removed, &'static str);
        let dedups: [Dedup; 2] = [
            ("remove duplicates", Playlist::remove_duplicates, "/m/3"),
            (
                "remove duplicate songs",
                Playlist::remove_duplicate_songs,
                "/m/9",
            ),
        ];
        for (name, op, copy_path) in dedups {
            let mut pl = list();
            let mut copy = pl.tracks[0].clone();
            copy.path = PathBuf::from(copy_path);
            pl.add([copy]);
            pl.selected = [6].into();
            assert!(pl.move_selected(1));
            app.playlists = vec![pl];
            let p = &app.playlists[0];
            let (current, _, queued) = snapshot(p);
            let mut left = paths(p);
            left.remove(1);
            let queue_len = p.queue_len();
            let before = app.playlist_edits;
            app.remove_rows(0, op);
            let p = &app.playlists[0];
            assert_eq!(app.playlist_edits, before + 1, "{name}");
            // No stale entry past the end: the queue keeps its exact length.
            assert_eq!(p.queue_len(), queue_len, "{name}");
            assert_eq!(paths(p), left, "{name}");
            let (now_current, _, now_queued) = snapshot(p);
            assert_eq!((now_current, now_queued), (current, queued), "{name}");
        }

        app.playlists = vec![list()];
        let before = app.playlist_edits;
        app.clear_playlist(0);
        assert_eq!(app.playlist_edits, before + 1, "clear");
        assert!(app.playlists[0].is_empty());
        assert_eq!(
            (app.playlists[0].current, app.playlists[0].cursor),
            (None, None)
        );
        assert_eq!(app.playlists[0].queue_len(), 0, "clear");

        let before = app.playlist_edits;
        app.edit_playlist(9, Playlist::reverse);
        assert_eq!(app.playlist_edits, before, "no list 9");
    }

    fn two_lists() -> App {
        let (mut app, _ports) = App::for_test(Config::default(), None);
        app.playlists = vec![Playlist::new("A"), Playlist::new("B")];
        app
    }

    #[test]
    fn request_confirm_asks_for_a_non_empty_list() {
        let mut app = two_lists();
        app.playlists[0].add([Track::from_path("/m/0.mp3".into())]);

        app.request_confirm(Confirm::DeletePlaylist(0));

        assert_eq!(app.playlists.len(), 2);
        assert_eq!(app.ui.modals.confirm, Some(Confirm::DeletePlaylist(0)));
        app.run_confirm(Confirm::DeletePlaylist(0));
        assert_eq!(app.playlists.len(), 1);
    }

    #[test]
    fn request_confirm_runs_at_once_for_an_empty_list() {
        let mut app = two_lists();

        app.request_confirm(Confirm::DeletePlaylist(1));

        assert_eq!(app.playlists.len(), 1);
        assert_eq!(app.ui.modals.confirm, None);
    }

    /// List `i` of `app` gets the files `rows` under `/m/`.
    fn fill(app: &mut App, i: usize, rows: &[&str]) {
        let tracks = rows
            .iter()
            .map(|n| Track::from_path(PathBuf::from(format!("/m/{n}"))));
        app.playlists[i].add(tracks);
    }

    #[test]
    fn each_removal_is_one_undo_entry() {
        type Run = fn(&mut App);
        type Case = (&'static str, Run, Run);
        // Name, a selection that leaves the action something to remove, the action.
        let cases: [Case; 5] = [
            (
                "Del",
                |a| a.playlists[0].selected = [0, 1, 3].into(),
                App::remove_selected,
            ),
            (
                "crop",
                |a| a.playlists[0].selected = [1].into(),
                |a| a.remove_rows(0, Playlist::crop_selected),
            ),
            (
                "duplicates",
                |_| {},
                |a| a.remove_rows(0, Playlist::remove_duplicates),
            ),
            (
                "duplicate songs",
                |a| {
                    for t in &mut a.playlists[0].tracks {
                        t.artist = Some("a".into());
                        t.title = Some("t".into());
                    }
                },
                |a| a.remove_rows(0, Playlist::remove_duplicate_songs),
            ),
            (
                "clear",
                |_| {},
                |a| a.run_confirm(Confirm::ClearPlaylist(0)),
            ),
        ];
        for (name, prepare, run) in cases {
            let mut app = two_lists();
            fill(&mut app, 0, &["0", "1", "0", "3"]);
            prepare(&mut app);
            let before = app.playlists[0].len();
            run(&mut app);
            assert!(app.playlists[0].len() < before, "{name}");
            assert_eq!(app.removals.len(), 1, "{name}");

            // Nothing to remove: no selection for Del, all rows selected for crop, no two
            // alike for the duplicate actions, an empty list for Clear.
            let mut app = two_lists();
            if name != "clear" {
                fill(&mut app, 0, &["0", "1"]);
            }
            if name == "crop" {
                app.playlists[0].select_all();
            }
            let before = app.playlists[0].len();
            run(&mut app);
            assert_eq!(app.playlists[0].len(), before, "{name}");
            assert_eq!(app.removals.len(), 0, "{name}: nothing removed");
        }
    }

    #[test]
    fn missing_files_make_an_entry_when_removed() {
        let dir = crate::config::test_dir("app-remove-dead-undo");
        std::fs::write(dir.join("live.mp3"), b"").unwrap();
        let track = |name: &str| Track::from_path(dir.join(name));
        let (mut app, _ports) = App::for_test(Config::default(), None);
        app.playlists[0].add([track("dead0.mp3"), track("live.mp3"), track("dead2.mp3")]);

        app.remove_missing_files(0);
        assert_eq!(app.removals.len(), 0);
        wait_dead(&mut app);
        assert_eq!(app.removals.len(), 1);
        assert_eq!(names(&app, 0), ["live.mp3"]);

        // Every file left exists: no entry.
        app.remove_missing_files(0);
        wait_dead(&mut app);
        assert_eq!(app.removals.len(), 1);

        app.undo_removal();
        assert_eq!(names(&app, 0), ["dead0.mp3", "live.mp3", "dead2.mp3"]);
    }

    #[test]
    fn a_removal_in_the_shown_list_asks_for_the_effect() {
        let dir = crate::config::test_dir("app-remove-effect");
        std::fs::write(dir.join("live.mp3"), b"").unwrap();
        let track = |name: &str| Track::from_path(dir.join(name));
        // Two lists of three rows, the first with a missing file and a duplicate.
        let setup = |show: bool| {
            let mut cfg = Config::default();
            cfg.video.enabled = false;
            cfg.show_playlist = show;
            let (mut app, _ports) = App::for_test(cfg, None);
            app.playlists = vec![Playlist::new("A"), Playlist::new("B")];
            for pl in &mut app.playlists {
                pl.add([track("dead.mp3"), track("live.mp3"), track("live.mp3")]);
            }
            app.playlists[0].selected = [0].into();
            app.playlists[1].selected = [0].into();
            app
        };
        let commands: [fn(&mut App); 6] = [
            App::remove_selected,
            |a| a.remove_rows(a.active, Playlist::crop_selected),
            |a| a.clear_playlist(a.active),
            |a| a.remove_rows(a.active, Playlist::remove_duplicates),
            |a| a.remove_rows(a.active, Playlist::remove_duplicate_songs),
            |a| {
                a.remove_missing_files(a.active);
                wait_dead(a);
            },
        ];
        for (i, command) in commands.iter().enumerate() {
            let mut app = setup(true);
            // The same tags make the two live rows duplicate songs.
            for t in &mut app.playlists[0].tracks {
                t.artist = Some("a".into());
                t.title = Some(t.path.display().to_string());
                t.duration_ms = Some(1000);
            }
            command(&mut app);
            assert!(app.playlists[0].len() < 3, "command {i} removed nothing");
            assert!(app.ui.row_motion.due, "command {i}");
        }

        // Nothing removed: no effect, though the older undo entry is still there.
        let mut app = setup(true);
        app.remove_selected();
        app.playlists[0].selected.clear();
        app.remove_selected();
        assert!(app.last_removed(0).is_some());
        assert!(!app.ui.row_motion.due);

        let mut app = setup(true);
        app.remove_rows(1, Playlist::remove_selected);
        assert!(!app.ui.row_motion.due);
        app.active = 1;
        assert!(!app.ui.row_motion.due);

        let mut app = setup(true);
        app.remove_missing_files(1);
        wait_dead(&mut app);
        assert_eq!(app.playlists[1].len(), 2);
        assert!(!app.ui.row_motion.due);

        let mut app = setup(true);
        app.remove_selected();
        app.undo_removal();
        assert!(!app.ui.row_motion.due);

        // A report that comes while the Clear question is open leaves the question.
        let mut app = setup(true);
        app.request_confirm(Confirm::ClearPlaylist(0));
        app.remove_missing_files(0);
        wait_dead(&mut app);
        assert_eq!(app.playlists[0].len(), 2);
        assert!(app.ui.row_motion.due);
        assert_eq!(app.ui.modals.confirm, Some(Confirm::ClearPlaylist(0)));

        let mut app = setup(false);
        app.remove_missing_files(0);
        wait_dead(&mut app);
        assert_eq!(app.playlists[0].len(), 2);
        assert!(!app.ui.row_motion.due);

        let mut app = setup(false);
        app.remove_selected();
        assert!(!app.ui.row_motion.due);

        // A report that finds nothing is no edit.
        let mut app = setup(true);
        app.remove_missing_files(0);
        wait_dead(&mut app);
        app.ui.row_motion.due = true;
        app.remove_missing_files(0);
        wait_dead(&mut app);
        assert!(app.ui.row_motion.due);
    }

    #[test]
    fn undo_shows_its_list_and_keeps_playback() {
        let mut cfg = Config::default();
        cfg.video.enabled = false;
        // A hidden panel still gets its rows back, and stays hidden.
        cfg.show_playlist = false;
        let (mut app, ports) = App::for_test(cfg, None);
        app.playlists = vec![Playlist::new("A"), Playlist::new("B")];
        fill(&mut app, 0, &["0", "1", "2"]);
        fill(&mut app, 1, &["3", "4", "5"]);
        app.playlists[0].set_current(1);
        app.playing_list = 0;
        app.now = Some(crate::audio::decoder::TrackInfo {
            path: "/m/1".into(),
            sample_rate: Some(48_000),
            channels: Some(2),
            duration: None,
            kbps: None,
            codec: String::new(),
        });
        app.state = PlayerState::Playing;
        app.playlists[0].selected = [1].into();
        app.remove_selected();
        app.active = 1;
        app.playlists[1].selected = [2].into();
        app.remove_selected();
        app.active = 0;
        app.ui.scroll_to = None;
        ports.commands.try_iter().for_each(drop);

        app.undo_removal();
        assert_eq!(names(&app, 1), ["3", "4", "5"]);
        assert_eq!(names(&app, 0), ["0", "2"]);
        assert_eq!(app.active, 1);
        assert_eq!(app.ui.scroll_to, Some((2, ScrollMode::Nearest)));

        app.undo_removal();
        assert_eq!(names(&app, 0), ["0", "1", "2"]);
        assert_eq!(app.active, 0);
        assert_eq!(app.ui.scroll_to, Some((1, ScrollMode::Nearest)));
        assert_eq!(app.playlists[0].current, Some(1));
        assert_eq!(app.playing_list, 0);
        assert_eq!(app.state, PlayerState::Playing);
        let got: Vec<_> = ports.commands.try_iter().collect();
        assert!(
            !got.is_empty()
                && got
                    .iter()
                    .all(|c| matches!(c, crate::audio::Command::PrefetchNext(_))),
            "{got:?}"
        );

        let edits = app.playlist_edits;
        app.ui.scroll_to = None;
        app.undo_removal();
        assert_eq!(app.playlist_edits, edits);
        assert_eq!(app.ui.scroll_to, None);
        assert_eq!(app.active, 0);
        assert_eq!(names(&app, 0), ["0", "1", "2"]);
        assert!(!app.cfg.show_playlist);
        assert_eq!(names(&app, 1), ["3", "4", "5"]);
    }

    #[test]
    fn undo_keeps_the_last_twenty() {
        let rows: Vec<String> = (0..22).map(|i| format!("{i:02}")).collect();
        let mut app = two_lists();
        fill(
            &mut app,
            0,
            &rows.iter().map(String::as_str).collect::<Vec<_>>(),
        );
        for _ in 0..21 {
            app.playlists[0].selected = [0].into();
            app.remove_selected();
        }
        assert_eq!(names(&app, 0), ["21"]);
        for _ in 0..21 {
            app.undo_removal();
        }
        assert_eq!(names(&app, 0), rows[1..]);

        // A deleted list is an entry like any other, and leaves the stack as one.
        let mut app = two_lists();
        fill(
            &mut app,
            0,
            &rows.iter().map(String::as_str).collect::<Vec<_>>(),
        );
        app.delete_playlist(1);
        for _ in 0..20 {
            app.playlists[0].selected = [0].into();
            app.remove_selected();
        }
        for _ in 0..20 {
            app.undo_removal();
        }
        assert_eq!(names(&app, 0), rows);
        let edits = app.playlist_edits;
        app.undo_removal();
        assert_eq!(app.playlist_edits, edits);
        assert_eq!(app.playlists.len(), 1);
    }

    #[test]
    fn undo_follows_list_delete() {
        // Lists A, B, C, each with its second row removed, in that order.
        let abc = || {
            let mut app = two_lists();
            app.playlists.push(Playlist::new("C"));
            for i in 0..3 {
                fill(&mut app, i, &["0", "1"]);
                app.active = i;
                app.playlists[i].selected = [1].into();
                app.remove_selected();
            }
            app
        };
        let lens = |app: &App| -> Vec<(String, usize)> {
            let lists = app.playlists.iter();
            lists.map(|p| (p.name.clone(), p.len())).collect()
        };
        let want = |v: [usize; 3]| {
            let lists = ["A", "B", "C"].into_iter().zip(v);
            lists.map(|(n, l)| (n.to_string(), l)).collect::<Vec<_>>()
        };

        for deleted in [0, 1] {
            let mut app = abc();
            app.delete_playlist(deleted);
            app.undo_removal();
            assert_eq!(lens(&app), want([1, 1, 1]), "{deleted}");
            app.undo_removal();
            assert_eq!(lens(&app), want([1, 1, 2]), "{deleted}");
            app.undo_removal();
            assert_eq!(lens(&app), want([1, 2, 2]), "{deleted}");
            app.undo_removal();
            assert_eq!(lens(&app), want([2, 2, 2]), "{deleted}");
        }

        let mut app = two_lists();
        app.playlists.truncate(1);
        fill(&mut app, 0, &["0"]);
        app.playlists[0].selected = [0].into();
        app.remove_selected();
        app.delete_playlist(0);
        app.undo_removal();
        assert_eq!(lens(&app), [("A".to_string(), 0)]);
        app.undo_removal();
        assert_eq!(names(&app, 0), ["0"]);
    }

    /// What undo must give back: paths, path of current, queued paths in queue order,
    /// queue length and path of the next track.
    type State = (
        Vec<PathBuf>,
        Option<PathBuf>,
        Vec<PathBuf>,
        usize,
        Option<PathBuf>,
    );

    fn state(p: &Playlist) -> State {
        let path = |i: usize| p.tracks[i].path.clone();
        let mut queued: Vec<usize> = (0..p.len()).filter(|&i| p.queue_pos(i).is_some()).collect();
        queued.sort_by_key(|&i| p.queue_pos(i));
        let next = p
            .clone()
            .peek_next(crate::playlist::Repeat::Off, false, true);
        (
            (0..p.len()).map(path).collect(),
            p.current_track().map(|t| t.path.clone()),
            queued.into_iter().map(path).collect(),
            p.queue_len(),
            next.map(path),
        )
    }

    #[test]
    fn undo_restores_every_removal_exactly() {
        // The rows of a subset, as a bit mask; `None` is Clear.
        fn remove(app: &mut App, rows: Option<u32>) {
            match rows {
                Some(mask) => {
                    let n = app.playlists[0].len();
                    app.playlists[0].selected = (0..n).filter(|i| mask >> i & 1 == 1).collect();
                    app.remove_selected();
                }
                None => app.clear_playlist(0),
            }
        }
        fn removals_of(n: usize) -> impl Iterator<Item = Option<u32>> {
            (1..1u32 << n).map(Some).chain([None])
        }

        let mut app = two_lists();
        for current in [None, Some(0), Some(1), Some(2), Some(3), Some(4)] {
            for queue in [&[][..], &[3, 1]] {
                for first in removals_of(5) {
                    let left = first.map_or(0, |mask| 5 - mask.count_ones() as usize);
                    for second in removals_of(left) {
                        let case = format!(
                            "current {current:?}, queue {queue:?}, removed {first:?} then {second:?}"
                        );
                        app.playlists[0] = Playlist::new("A");
                        fill(&mut app, 0, &["0", "1", "2", "3", "4"]);
                        if let Some(c) = current {
                            app.playlists[0].set_current(c);
                        }
                        for &q in queue {
                            app.playlists[0].enqueue(q);
                        }

                        let mut before = Vec::new();
                        for rows in [first, second] {
                            // Clear on an already empty list removes nothing.
                            if !app.playlists[0].is_empty() {
                                before.push(state(&app.playlists[0]));
                            }
                            remove(&mut app, rows);
                        }
                        assert_eq!(app.removals.len(), before.len(), "{case}");
                        while let Some(want) = before.pop() {
                            app.undo_removal();
                            let got = state(&app.playlists[0]);
                            assert_eq!(got, want, "{case}, undo {}", before.len() + 1);
                        }
                    }
                }
            }
        }
    }

    /// The `size` of each row of `p`, which tells rows with one path apart.
    fn ids(p: &Playlist, rows: impl IntoIterator<Item = usize>) -> Vec<i64> {
        let mut ids: Vec<i64> = rows.into_iter().map(|i| p.tracks[i].size).collect();
        ids.sort_unstable();
        ids
    }

    #[test]
    fn undo_after_other_edits_loses_nothing() {
        use crate::playlist::SortKey;

        let dir = crate::config::test_dir("app-undo-after-edits");
        for name in ["a", "b", "c", "d", "e"] {
            std::fs::write(dir.join(name), b"").unwrap();
        }
        let track = |name: &str, size: i64, title: &str, artist: Option<&str>| {
            let mut t = Track::from_path(dir.join(name));
            t.size = size;
            t.title = Some(title.into());
            t.artist = artist.map(Into::into);
            t
        };
        // Sizes 1 and 3 share a path, 2 and 4 are one song, the file of 5 is missing.
        let rows = [
            track("a", 1, "g", None),
            track("b", 2, "f", Some("x")),
            track("a", 3, "e", None),
            track("c", 4, "f", Some("x")),
            track("gone", 5, "d", None),
            track("d", 6, "c", None),
            track("e", 7, "b", None),
        ];

        type Run = fn(&mut App);
        // Name, selection, the action, rows to be current: one it removes, one it keeps.
        type Removing = (
            &'static str,
            &'static [usize],
            Run,
            &'static [(usize, bool)],
        );
        let removals: [Removing; 6] = [
            (
                "Del",
                &[1, 4],
                App::remove_selected,
                &[(1, true), (5, false)],
            ),
            (
                "crop",
                &[1, 5],
                |a| a.remove_rows(1, Playlist::crop_selected),
                &[(0, true), (1, false)],
            ),
            (
                "duplicates",
                &[],
                |a| a.remove_rows(1, Playlist::remove_duplicates),
                &[(2, true), (5, false)],
            ),
            (
                "duplicate songs",
                &[],
                |a| a.remove_rows(1, Playlist::remove_duplicate_songs),
                &[(3, true), (5, false)],
            ),
            (
                "missing files",
                &[],
                |a| {
                    a.remove_missing_files(1);
                    wait_dead(a);
                },
                &[(4, true), (5, false)],
            ),
            ("Clear", &[], |a| a.clear_playlist(1), &[(1, true)]),
        ];
        let edits = [
            "none",
            "add",
            "sort",
            "reverse",
            "randomize",
            "move",
            "show another list",
            "delete the list before",
            "delete the list after",
            "play another row",
        ];

        for (name, selection, remove, currents) in removals {
            for &(current, current_goes) in currents {
                for edit in edits {
                    if name == "Clear" && edit == "play another row" {
                        continue;
                    }
                    let case = format!("{name}, current row {current}, then {edit}");
                    let mut cfg = Config::default();
                    cfg.video.enabled = false;
                    let (mut app, _ports) = App::for_test(cfg, None);
                    app.playlists = ["A", "B", "C"].map(Playlist::new).into();
                    fill(&mut app, 0, &["0", "1"]);
                    app.playlists[1].add(rows.clone());
                    fill(&mut app, 2, &["2", "3"]);
                    app.active = 1;
                    app.playing_list = 1;
                    app.state = PlayerState::Playing;
                    let b = &mut app.playlists[1];
                    b.set_current(current);
                    for q in [2, 4, 1, 3, 6] {
                        b.enqueue(q);
                    }
                    b.selected = selection.iter().copied().collect();

                    let all = ids(b, 0..b.len());
                    let was_current = b.current_track().map(|t| t.size);
                    let queued = ids(b, (0..b.len()).filter(|&i| b.queue_pos(i).is_some()));
                    let others = [
                        ("A", state(&app.playlists[0])),
                        ("C", state(&app.playlists[2])),
                    ];

                    remove(&mut app);
                    let b = &app.playlists[1];
                    let kept = ids(b, 0..b.len());
                    let gone: Vec<i64> =
                        all.iter().copied().filter(|i| !kept.contains(i)).collect();
                    assert!(!gone.is_empty(), "{case}");
                    assert_eq!(kept.is_empty(), name == "Clear", "{case}");
                    assert_eq!(b.current.is_none(), current_goes, "{case}");

                    let mut want = all.clone();
                    let mut want_current = was_current;
                    match edit {
                        "none" => {}
                        "add" => {
                            let added = [track("a", 100, "a", None), track("n", 101, "z", None)];
                            app.edit_playlist(1, |p| p.add(added));
                            want.extend([100, 101]);
                        }
                        "sort" => app.edit_playlist(1, |p| p.sort(SortKey::Title)),
                        "reverse" => app.edit_playlist(1, Playlist::reverse),
                        "randomize" => app.edit_playlist(1, Playlist::randomize),
                        "move" => app.edit_playlist(1, |p| {
                            p.selected = [0].into();
                            p.move_selected(p.len());
                        }),
                        "show another list" => app.active = 0,
                        "delete the list before" => app.delete_playlist(0),
                        "delete the list after" => app.delete_playlist(2),
                        "play another row" => {
                            let p = &mut app.playlists[1];
                            let other = (0..p.len())
                                .find(|&i| p.queue_pos(i).is_none() && p.current != Some(i))
                                .expect(&case);
                            p.set_current(other);
                            want_current = Some(p.tracks[other].size);
                        }
                        _ => unreachable!("{edit}"),
                    }

                    // A deleted list is the newer entry.
                    if edit.starts_with("delete the list") {
                        app.undo_removal();
                        assert_eq!(app.playlists.len(), 3, "{case}");
                    }
                    app.undo_removal();
                    let at = app.playlists.iter().position(|p| p.name == "B");
                    let at = at.expect(&case);
                    let b = &app.playlists[at];
                    assert_eq!(ids(b, 0..b.len()), want, "{case}: rows");
                    assert_eq!(
                        b.current_track().map(|t| t.size),
                        want_current,
                        "{case}: current"
                    );
                    let now_queued = ids(b, (0..b.len()).filter(|&i| b.queue_pos(i).is_some()));
                    assert_eq!(now_queued, queued, "{case}: queue");
                    assert_eq!(b.queue_len(), queued.len(), "{case}: queue length");
                    assert_eq!(app.active, at, "{case}: active");
                    let selected = ids(b, b.selected.iter().copied());
                    assert_eq!(selected, gone, "{case}: selected");
                    for p in app.playlists.iter().filter(|p| p.name != "B") {
                        let (_, before) = others.iter().find(|(n, _)| *n == p.name).expect(&case);
                        assert_eq!(&state(p), before, "{case}: list {}", p.name);
                    }

                    let snapshot = |app: &App| {
                        let lists: Vec<_> = app
                            .playlists
                            .iter()
                            .map(|p| (state(p), p.selected.clone()))
                            .collect();
                        (lists, app.active, app.playlist_edits)
                    };
                    let after = snapshot(&app);
                    app.undo_removal();
                    assert_eq!(snapshot(&app), after, "{case}: second undo");
                }
            }
        }
    }

    #[test]
    fn export_names_the_tracks_it_leaves_out() {
        let dir = crate::config::test_dir("export-left-out");
        let list = dir.join("l.m3u");
        let good = Track::from_path(dir.join("a.mp3"));
        let bad = Track::from_path(dir.join("b\nb.mp3"));
        let other = Track::from_path(dir.join("c\n.mp3"));
        let first = format!("{}/b b.mp3", dir.display());
        let saved = format!("Saved {}", list.display());
        let cut = |n: &str| {
            format!("{saved} without {n}: an M3U list cannot hold a line break in a path ({first})")
        };
        let header = "#EXTM3U\n#EXTENC:UTF-8\n".to_string();
        let one = format!("{header}#EXTINF:-1,a\na.mp3\n");
        let cases = [
            (vec![good.clone()], saved.clone(), Severity::Notice, &one),
            (
                vec![good.clone(), bad.clone()],
                cut("1 track"),
                Severity::Failure,
                &one,
            ),
            (
                vec![bad, other],
                cut("2 tracks"),
                Severity::Failure,
                &header,
            ),
            (vec![], saved.clone(), Severity::Notice, &header),
        ];
        for (tracks, message, severity, text) in cases {
            let mut app = two_lists();
            app.playlists[app.active].add(tracks);
            app.ui.toasts.clear();
            app.export_m3u(&list);
            let told: Vec<_> = app.ui.toasts.iter().map(|t| (t.0.as_str(), t.2)).collect();
            assert_eq!(told, [(message.as_str(), severity)]);
            assert_eq!(&std::fs::read_to_string(&list).unwrap(), text);
        }

        let mut app = two_lists();
        app.playlists[app.active].add(vec![Track::from_path(dir.join("b\nb.mp3"))]);
        app.export_m3u(&dir.join("missing/l.m3u"));
        let told: Vec<_> = app.ui.toasts.iter().map(|t| (t.0.as_str(), t.2)).collect();
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(told[0].0.starts_with("Cannot write "), "{told:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn deleting_a_playlist_offers_undo() {
        for rows in [&["0"][..], &[]] {
            let mut app = two_lists();
            fill(&mut app, 0, rows);
            app.delete_playlist(0);
            assert_eq!(app.removals.len(), 1, "{rows:?}");
            let told: Vec<_> = app.ui.toasts.iter().map(|t| (t.0.as_str(), t.2)).collect();
            assert_eq!(
                told,
                [("Playlist deleted, Ctrl+Z to undo", Severity::Notice)],
                "{rows:?}"
            );
        }
        let mut app = two_lists();
        app.delete_playlist(2);
        assert_eq!(app.removals.len(), 0);
        assert!(app.ui.toasts.is_empty());
    }

    #[test]
    fn undoing_a_deletion_takes_its_message_away() {
        const DELETED: &str = "Playlist deleted, Ctrl+Z to undo";
        let told =
            |app: &App| -> Vec<String> { app.ui.toasts.iter().map(|t| t.0.clone()).collect() };
        let (mut app, _ports) = App::for_test(Config::default(), None);
        lists_of(&mut app, &["A", "B", "C"]);
        app.delete_playlist(0);
        app.notice("other");
        app.delete_playlist(0);
        app.toast("later");
        app.remove_rows(0, |p| p.remove(&[0].into()));
        app.undo_removal();
        assert_eq!(told(&app), [DELETED, "other", DELETED, "later"], "rows");
        app.undo_removal();
        assert_eq!(told(&app), [DELETED, "other", "later"]);
        app.undo_removal();
        assert_eq!(told(&app), ["other", "later"]);
    }

    /// Lists of these names, each with three rows of its own, a current, queued, selected and
    /// cursor row.
    fn lists_of(app: &mut App, lists: &[&str]) {
        app.playlists = lists.iter().map(|n| Playlist::new(*n)).collect();
        for (i, name) in lists.iter().enumerate() {
            let rows: Vec<String> = (0..3).map(|r| format!("{name}{r}")).collect();
            let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
            fill(app, i, &rows);
            let p = &mut app.playlists[i];
            p.set_current(1);
            p.enqueue(2);
            p.selected = [0].into();
            p.cursor = Some(2);
        }
    }

    type Whole = (
        String,
        State,
        std::collections::BTreeSet<usize>,
        Option<usize>,
    );

    fn whole(app: &App) -> Vec<Whole> {
        let lists = app.playlists.iter();
        lists
            .map(|p| (p.name.clone(), state(p), p.selected.clone(), p.cursor))
            .collect()
    }

    fn list_names(app: &App) -> Vec<&str> {
        app.playlists.iter().map(|p| p.name.as_str()).collect()
    }

    #[test]
    fn undo_brings_a_deleted_list_back() {
        for deleted in 0..3 {
            for add_new in [false, true] {
                let case = format!("delete {deleted}, new list {add_new}");
                let (mut app, _ports) = App::for_test(Config::default(), None);
                lists_of(&mut app, &["A", "B", "C"]);
                app.active = (deleted + 1) % 3;
                let mut want = whole(&app);
                app.delete_playlist(deleted);
                if add_new {
                    app.new_playlist("N".into());
                    want.push(whole(&app).pop().unwrap());
                }
                app.ui.scroll_to = None;
                let menu = egui::Id::new("tab menu");
                egui::Popup::open_id(&app.ctx, menu);
                app.undo_removal();
                assert_eq!(whole(&app), want, "{case}");
                assert_eq!(app.active, deleted, "{case}");
                assert_eq!(app.ui.scroll_to, Some((2, ScrollMode::Nearest)), "{case}");
                assert!(!egui::Popup::is_id_open(&app.ctx, menu), "{case}");
                assert_eq!(app.removals.len(), 0, "{case}");
            }
        }

        let (mut app, _ports) = App::for_test(Config::default(), None);
        lists_of(&mut app, &["A", "B", "C"]);
        app.delete_playlist(1);
        app.new_playlist("B".into());
        app.undo_removal();
        assert_eq!(list_names(&app), ["A", "B 2", "C", "B"]);

        // An empty list comes back too.
        let mut app = two_lists();
        fill(&mut app, 0, &["0"]);
        app.delete_playlist(1);
        app.ui.scroll_to = None;
        app.undo_removal();
        assert_eq!(list_names(&app), ["A", "B"]);
        assert!(app.playlists[1].is_empty());
        assert_eq!(app.active, 1);
        assert_eq!(app.ui.scroll_to, None);

        // A hidden playlist panel stays hidden.
        let mut app = two_lists();
        app.cfg.show_playlist = false;
        app.delete_playlist(1);
        app.undo_removal();
        assert!(!app.cfg.show_playlist);
        assert_eq!(list_names(&app), ["A", "B"]);
    }

    #[test]
    fn undo_of_the_playing_list_keeps_playback() {
        for count in [1, 3] {
            for playing in 0..count {
                for deleted in 0..count {
                    for stop_after in [false, true] {
                        let case = format!(
                            "{count} lists, playing {playing}, deleted {deleted}, \
                             stop after {stop_after}"
                        );
                        let mut cfg = Config::default();
                        cfg.video.enabled = false;
                        let (mut app, ports) = App::for_test(cfg, None);
                        lists_of(&mut app, &["A", "B", "C"][..count]);
                        app.active = playing;
                        app.playing_list = playing;
                        let path = app.playlists[playing].tracks[1].path.clone();
                        app.now = Some(crate::audio::decoder::TrackInfo {
                            path: path.clone(),
                            sample_rate: Some(48_000),
                            channels: Some(2),
                            duration: None,
                            kbps: None,
                            codec: String::new(),
                        });
                        app.state = PlayerState::Playing;
                        app.stop_after = stop_after;
                        app.delete_playlist(deleted);
                        let chosen = app.playlists[app.playing_list].name.clone();
                        ports.commands.try_iter().for_each(drop);

                        app.undo_removal();

                        // The playing list, or the one the deletion chose in its place. A
                        // last list takes the place of "Default" and plays on.
                        let want = if count == 1 { "A".to_string() } else { chosen };
                        assert_eq!(app.playlists[app.playing_list].name, want, "{case}");
                        assert_eq!(app.now.as_ref().map(|n| &n.path), Some(&path), "{case}");
                        assert_eq!(app.state, PlayerState::Playing, "{case}");
                        assert_eq!(app.stop_after, stop_after, "{case}");
                        let sent: Vec<_> = ports.commands.try_iter().collect();
                        assert!(
                            !sent.is_empty()
                                && sent
                                    .iter()
                                    .all(|c| matches!(c, crate::audio::Command::PrefetchNext(_))),
                            "{case}: {sent:?}"
                        );
                    }
                }
            }
        }
    }

    fn db_app(lists: &[&str]) -> App {
        let db = db::open_memory().unwrap();
        let mut cfg = Config::default();
        cfg.download.folder = Some(crate::config::test_dir("app-undo-saved"));
        let (mut app, _ports) = App::for_test(cfg, Some(db));
        // The loaded "Default" is not saved yet, so the new lists are the only rows.
        lists_of(&mut app, lists);
        for p in &mut app.playlists {
            p.dirty = true;
        }
        app.save_now();
        app
    }

    type Saved = Vec<(Option<i64>, String, Vec<PathBuf>)>;

    fn saved(lists: &[Playlist]) -> Saved {
        let lists = lists.iter();
        lists
            .map(|p| {
                let paths = p.tracks.iter().map(|t| t.path.clone()).collect();
                (p.id, p.name.clone(), paths)
            })
            .collect()
    }

    /// Undoes once; the database then holds the lists as they are, with no further save.
    fn undo_saved(app: &mut App, case: &str) {
        app.undo_removal();
        let stored = db::load_playlists(app.db.as_ref().unwrap()).unwrap();
        assert!(app.playlists.iter().all(|p| p.id.is_some()), "{case}");
        assert_eq!(saved(&stored), saved(&app.playlists), "{case}");
    }

    #[test]
    fn a_restored_list_is_saved() {
        for deleted in 0..3 {
            for add_new in [false, true] {
                let case = format!("delete {deleted}, new list {add_new}");
                let mut app = db_app(&["A", "B", "C"]);
                app.delete_playlist(deleted);
                if add_new {
                    let new = app.new_playlist("N".into());
                    fill(&mut app, new, &["n"]);
                }
                app.save_now();
                undo_saved(&mut app, &case);
                assert_eq!(app.playlists.len(), 3 + usize::from(add_new), "{case}");
            }
        }

        // An empty list, whose row an old id would update without an error.
        let mut app = db_app(&["A", "E", "C"]);
        app.playlists[1].clear();
        app.playlists[1].dirty = true;
        app.save_now();
        app.delete_playlist(1);
        undo_saved(&mut app, "empty");
        assert_eq!(list_names(&app), ["A", "E", "C"]);

        // The last list takes the place, and the database row, of the "Default" it left.
        for name in ["A", "Default"] {
            for stand_in_saved in [false, true] {
                let case = format!("last list {name}, stand-in saved {stand_in_saved}");
                let mut app = db_app(&[name]);
                app.delete_playlist(0);
                if stand_in_saved {
                    app.save_now();
                }
                let stand_in = app.playlists[0].id;
                undo_saved(&mut app, &case);
                assert_eq!(list_names(&app), [name], "{case}");
                if stand_in_saved {
                    assert_eq!(app.playlists[0].id, stand_in, "{case}");
                }
            }
        }

        let mut app = db_app(&["A"]);
        app.delete_playlist(0);
        app.save_now();
        app.delete_playlist(0);
        app.save_now();
        undo_saved(&mut app, "stand-in deleted, first undo");
        assert_eq!(list_names(&app), ["Default"]);
        undo_saved(&mut app, "stand-in deleted, second undo");
        assert_eq!(list_names(&app), ["A"]);
        assert_eq!(app.playlists[0].len(), 3);

        // A "Default" in use stays, behind the restored list.
        type Use = fn(&mut App);
        let uses: [(&str, Use); 6] = [
            ("a track", |a| fill(a, 0, &["new"])),
            ("renamed", |a| a.rename_playlist(0, "Mine".into())),
            ("queued add", |a| {
                a.add_queue.push_back(AddRequest {
                    paths: Vec::new(),
                    target: AddTarget::List(0),
                    play: false,
                });
            }),
            ("running add", |a| {
                let (_tx, job) = job::fake();
                a.add_job = Some(add_job(job, 0));
            }),
            ("check", |a| {
                let (_tx, job) = job::fake();
                let target = AddTarget::List(0);
                a.dead_checks.push(DeadCheck { job, target });
            }),
            ("download", |a| a.start_download("https://e/x", false)),
        ];
        for (what, make_use) in uses {
            for stand_in_saved in [false, true] {
                let case = format!("{what}, stand-in saved {stand_in_saved}");
                let mut app = db_app(&["A"]);
                app.delete_playlist(0);
                make_use(&mut app);
                if stand_in_saved {
                    app.save_now();
                }
                let stand_in = app.playlists[0].name.clone();
                undo_saved(&mut app, &case);
                assert_eq!(list_names(&app), ["A", stand_in.as_str()], "{case}");
                let aimed: Vec<_> = (app.add_queue.iter().map(|r| r.target))
                    .chain(app.add_job.iter().map(|j| j.target))
                    .chain(app.dead_checks.iter().map(|c| c.target))
                    .collect();
                assert!(aimed.iter().all(|&t| t == AddTarget::List(1)), "{case}");
                if what == "download" {
                    assert!(app.dl.queue.aims_at(1), "{case}");
                    assert!(!app.dl.queue.aims_at(0), "{case}");
                }
            }
        }

        // The row outlives a failed delete: the list stays in it, once.
        for stand_in_saved in [None, Some(false), Some(true)] {
            let case = format!("failed delete, last list and saved: {stand_in_saved:?}");
            let lists: &[&str] = match stand_in_saved {
                None => &["A", "B"],
                Some(_) => &["A"],
            };
            let mut app = db_app(lists);
            let id = app.playlists[0].id;
            let sql = "CREATE TRIGGER keep BEFORE DELETE ON playlists \
                       BEGIN SELECT RAISE(ABORT, 'no'); END;";
            app.db.as_ref().unwrap().execute_batch(sql).unwrap();
            app.delete_playlist(0);
            let told = &app.ui.toasts[0].0;
            assert!(told.starts_with("Could not delete playlist A: "), "{told}");
            if stand_in_saved == Some(true) {
                app.save_now();
            }
            app.db
                .as_ref()
                .unwrap()
                .execute_batch("DROP TRIGGER keep")
                .unwrap();
            undo_saved(&mut app, &case);
            assert_eq!(list_names(&app), lists, "{case}");
            assert_eq!(app.playlists[0].id, id, "{case}");
        }
    }

    fn add_job(job: Job<AddEvent>, target: usize) -> AddJob {
        AddJob {
            job,
            target: AddTarget::List(target),
            play: false,
            played: false,
            unanswered: HashSet::new(),
        }
    }

    #[test]
    fn adds_follow_an_undone_delete() {
        for deleted in 0..3 {
            for target in 0..3 {
                for check_first in [false, true] {
                    let case = format!(
                        "deleted {deleted}, target {target}, check before undo {check_first}"
                    );
                    let (mut app, _ports) = App::for_test(Config::default(), None);
                    lists_of(&mut app, &["A", "B", "C"]);
                    let name = app.playlists[target].name.clone();
                    let gone = target == deleted;
                    let (add_tx, job) = job::fake();
                    app.add_job = Some(add_job(job, target));
                    app.add_queue.push_back(AddRequest {
                        paths: Vec::new(),
                        target: AddTarget::List(target),
                        play: false,
                    });
                    let (dead_tx, job) = job::fake();
                    let check = AddTarget::List(target);
                    app.dead_checks.push(DeadCheck { job, target: check });
                    let dead = app.playlists[target].tracks[0].path.clone();
                    let deliver = |app: &mut App, path: &str| {
                        let tracks = vec![Track::from_path(path.into())];
                        add_tx.send(AddEvent::Tracks(tracks)).unwrap();
                        app.handle_add_events();
                    };
                    let report = |app: &mut App| {
                        // A dropped check has no receiver left.
                        let _ = dead_tx.send(DeadPaths([dead.clone()].into()));
                        app.handle_dead_events();
                    };

                    app.delete_playlist(deleted);
                    deliver(&mut app, "/m/before");
                    if check_first {
                        report(&mut app);
                        // Its removal is the newer entry.
                        if !gone {
                            app.undo_removal();
                        }
                    }
                    app.undo_removal();
                    deliver(&mut app, "/m/after");
                    if !check_first {
                        report(&mut app);
                    }

                    assert_eq!(list_names(&app), ["A", "B", "C"], "{case}");
                    for i in 0..3 {
                        let p = &app.playlists[i];
                        let mut want: Vec<String> =
                            (0..3).map(|r| format!("{}{r}", p.name)).collect();
                        if p.name == name && !gone {
                            if !check_first {
                                want.remove(0);
                            }
                            want.extend(["before".to_string(), "after".to_string()]);
                        }
                        assert_eq!(names(&app, i), want, "{case}: {}", p.name);
                    }
                    let kept = if gone {
                        AddTarget::Dropped
                    } else {
                        AddTarget::List(target)
                    };
                    assert_eq!(app.add_job.as_ref().unwrap().target, kept, "{case}");
                    assert_eq!(app.add_queue[0].target, kept, "{case}");
                    assert!(app.dead_checks.iter().all(|c| c.target == kept), "{case}");
                }
            }
        }
    }

    /// What the key check's model says a held number means.
    #[derive(Debug, Clone, Copy)]
    enum Aim {
        List(u32),
        /// The list of this serial number was deleted under the request.
        Dropped(u32),
    }

    #[derive(Clone)]
    struct ModelList {
        uid: u32,
        name: String,
        rows: HashSet<PathBuf>,
    }

    enum ModelEntry {
        Rows {
            uid: u32,
            rows: Vec<PathBuf>,
        },
        List {
            at: usize,
            list: ModelList,
            stand_in: bool,
            was_playing: bool,
            id: Option<i64>,
        },
    }

    #[derive(Clone, Copy, PartialEq)]
    enum DownloadIs {
        Waiting,
        Running,
        Failed,
        Done,
    }

    struct ModelDownload {
        id: u64,
        aim: Aim,
        is: DownloadIs,
    }

    /// How often the key check met the cases it has to meet.
    #[derive(Debug, Default)]
    struct Met {
        stand_in_replaced: u32,
        stand_in_kept_for_a_track: u32,
        stand_in_kept_for_a_target: u32,
        playing_list_undone: u32,
        new_name_taken: u32,
        undone_name_taken: u32,
        empty_list_deleted: u32,
        oldest_pushed_out: u32,
        dropped_add_after_undo: u32,
        dropped_download_after_undo: u32,
        database_number_reused: u32,
    }

    /// Printed when a run of the key check panics, in its own checks or in the player.
    struct Trace {
        seed: u64,
        step: usize,
        ops: VecDeque<String>,
    }

    impl Drop for Trace {
        fn drop(&mut self) {
            if std::thread::panicking() {
                eprintln!(
                    "seed {}, step {}, last operations: {:#?}",
                    self.seed, self.step, self.ops
                );
            }
        }
    }

    /// The lists and every held number of them, by serial number instead of by place.
    struct Model {
        lists: Vec<ModelList>,
        entries: VecDeque<ModelEntry>,
        active: u32,
        playing: u32,
        add_job: Option<(Sender<AddEvent>, Aim)>,
        add_queue: VecDeque<Aim>,
        checks: Vec<(Sender<DeadPaths>, u32)>,
        downloads: Vec<ModelDownload>,
        waiting: VecDeque<u64>,
        /// Serial numbers of lists and of rows: each is used once.
        last: u32,
        last_deleted: Option<String>,
    }

    impl Model {
        fn next(&mut self) -> u32 {
            self.last += 1;
            self.last
        }

        fn path(&mut self) -> PathBuf {
            PathBuf::from(format!("/m/{}", self.next()))
        }

        fn list(&mut self, uid: u32) -> &mut ModelList {
            self.lists.iter_mut().find(|l| l.uid == uid).unwrap()
        }

        fn has(&self, uid: u32) -> bool {
            self.lists.iter().any(|l| l.uid == uid)
        }

        fn push(&mut self, entry: ModelEntry, met: &mut Met) {
            self.entries.push_back(entry);
            if self.entries.len() > UNDO_DEPTH {
                self.entries.pop_front();
                met.oldest_pushed_out += 1;
            }
        }

        /// Whether anything may still deliver to list `uid`.
        fn targeted(&self, uid: u32) -> bool {
            let aims = |a: &Aim| matches!(a, Aim::List(u) if *u == uid);
            self.add_job.as_ref().is_some_and(|(_, a)| aims(a))
                || self.add_queue.iter().any(aims)
                || self.checks.iter().any(|(_, u)| *u == uid)
                || self
                    .downloads
                    .iter()
                    .any(|d| d.is != DownloadIs::Done && aims(&d.aim))
        }

        fn start_next_download(&mut self) {
            if self.downloads.iter().any(|d| d.is == DownloadIs::Running) {
                return;
            }
            if let Some(id) = self.waiting.pop_front() {
                let next = self.downloads.iter_mut().find(|d| d.id == id).unwrap();
                next.is = DownloadIs::Running;
            }
        }

        /// The name a list that asked for `want` got: `want`, with a number only when taken.
        /// `met_taken` counts the taken ones.
        fn check_name(&self, got: &str, want: &str, met_taken: &mut u32) {
            let taken = |n: &str| self.lists.iter().any(|l| l.name == n);
            if !taken(want) {
                assert_eq!(got, want);
                return;
            }
            *met_taken += 1;
            let number = got
                .strip_prefix(want)
                .and_then(|rest| rest.strip_prefix(' '))
                .and_then(|n| n.parse::<u32>().ok());
            assert!(
                number.is_some_and(|n| n >= 2) && !taken(got),
                "{got} for the taken name {want}"
            );
        }

        fn delete(&mut self, app: &mut App, at: usize, met: &mut Met) {
            let id = app.playlists[at].id;
            app.delete_playlist(at);
            let list = self.lists.remove(at);
            let gone = list.uid;
            let stand_in = self.lists.is_empty();
            if stand_in {
                let uid = self.next();
                self.lists.push(ModelList {
                    uid,
                    name: "Default".into(),
                    rows: HashSet::new(),
                });
            }
            let drop_aim = |a: &mut Aim| {
                if matches!(a, Aim::List(u) if *u == gone) {
                    *a = Aim::Dropped(gone);
                }
            };
            if let Some((_, aim)) = &mut self.add_job {
                drop_aim(aim);
            }
            self.add_queue.iter_mut().for_each(drop_aim);
            self.downloads.iter_mut().for_each(|d| drop_aim(&mut d.aim));
            self.checks.retain(|(_, u)| *u != gone);
            // The place of the deleted list, or the last one when it was the last tab.
            let shown = self.lists[at.min(self.lists.len() - 1)].uid;
            if self.active == gone {
                self.active = shown;
            }
            let was_playing = self.playing == gone;
            if was_playing {
                self.playing = self.active;
            }
            met.empty_list_deleted += u32::from(list.rows.is_empty());
            self.last_deleted = Some(list.name.clone());
            let entry = ModelEntry::List {
                at,
                list,
                stand_in,
                was_playing,
                id,
            };
            self.push(entry, met);
        }

        /// Undoes once; true when a list came back.
        fn undo(&mut self, app: &mut App, met: &mut Met) -> bool {
            let entry = self.entries.pop_back();
            if let Some(ModelEntry::List { id: Some(id), .. }) = &entry {
                let reused = app.playlists.iter().any(|p| p.id == Some(*id));
                met.database_number_reused += u32::from(reused);
            }
            app.undo_removal();
            match entry {
                None => false,
                Some(ModelEntry::Rows { uid, rows }) => {
                    self.list(uid).rows.extend(rows);
                    self.active = uid;
                    false
                }
                Some(ModelEntry::List {
                    at,
                    mut list,
                    stand_in,
                    was_playing,
                    ..
                }) => {
                    if stand_in {
                        let first = &self.lists[0];
                        let unused = first.rows.is_empty() && first.name == "Default";
                        let targeted = self.targeted(first.uid);
                        if unused && !targeted {
                            let first = self.lists.remove(0);
                            if self.playing == first.uid {
                                self.playing = list.uid;
                            }
                            met.stand_in_replaced += 1;
                        } else if unused {
                            met.stand_in_kept_for_a_target += 1;
                        } else {
                            met.stand_in_kept_for_a_track += 1;
                        }
                    }
                    let got = app.playlists[at].name.clone();
                    self.check_name(&got, &list.name, &mut met.undone_name_taken);
                    list.name = got;
                    self.active = list.uid;
                    met.playing_list_undone += u32::from(was_playing);
                    self.lists.insert(at, list);
                    true
                }
            }
        }

        /// Every list and held number of `app` is the one the model means.
        fn compare(&self, app: &App) {
            let got: Vec<(&str, HashSet<PathBuf>)> = app
                .playlists
                .iter()
                .map(|p| {
                    let rows = p.tracks.iter().map(|t| t.path.clone()).collect();
                    (p.name.as_str(), rows)
                })
                .collect();
            let want: Vec<(&str, HashSet<PathBuf>)> = self
                .lists
                .iter()
                .map(|l| (l.name.as_str(), l.rows.clone()))
                .collect();
            assert_eq!(got, want, "lists");
            let names: HashSet<&str> = want.iter().map(|(n, _)| *n).collect();
            assert_eq!(names.len(), want.len(), "names differ");
            assert_eq!(self.lists[app.active].uid, self.active, "active");
            assert_eq!(self.lists[app.playing_list].uid, self.playing, "playing");
            let meant = |got: AddTarget, want: Aim, what: &str| match (got, want) {
                (AddTarget::List(i), Aim::List(u)) => assert_eq!(self.lists[i].uid, u, "{what}"),
                (AddTarget::Dropped, Aim::Dropped(_)) => {}
                _ => panic!("{what}: {got:?}, meant {want:?}"),
            };
            assert_eq!(app.add_job.is_some(), self.add_job.is_some(), "running add");
            if let (Some(j), Some((_, aim))) = (&app.add_job, &self.add_job) {
                meant(j.target, *aim, "running add");
            }
            assert_eq!(app.add_queue.len(), self.add_queue.len(), "queued adds");
            for (r, aim) in app.add_queue.iter().zip(&self.add_queue) {
                meant(r.target, *aim, "queued add");
            }
            assert_eq!(app.dead_checks.len(), self.checks.len(), "checks");
            for (c, (_, uid)) in app.dead_checks.iter().zip(&self.checks) {
                meant(c.target, Aim::List(*uid), "check");
            }
            assert_eq!(app.downloads().len(), self.downloads.len(), "downloads");
            for d in &self.downloads {
                meant(app.dl.queue.target(d.id).unwrap(), d.aim, "download");
            }
            assert_eq!(app.removals.len(), self.entries.len(), "entries");
        }
    }

    /// The database holds the lists of `app`, in their order, with their names and paths.
    fn assert_stored(app: &App) {
        let stored = db::load_playlists(app.db.as_ref().unwrap()).unwrap();
        let but_ids = |lists: &[Playlist]| -> Vec<(String, Vec<PathBuf>)> {
            saved(lists).into_iter().map(|(_, n, p)| (n, p)).collect()
        };
        assert_eq!(but_ids(&stored), but_ids(&app.playlists), "stored");
    }

    /// Lists are saved one by one and their names are unique in the database: the undone list
    /// takes a name that the row of a renamed, not yet saved list still holds.
    #[test]
    fn an_undone_list_saves_over_a_name_not_yet_given_up() {
        let (mut app, _ports) = App::for_test(Config::default(), Some(db::open_memory().unwrap()));
        app.new_playlist("R".into());
        app.new_playlist("Other".into());
        app.save_now();
        app.delete_playlist(1);
        app.rename_playlist(1, "R".into());
        app.save_now();
        app.rename_playlist(1, "S".into());
        app.undo_removal();

        let told: Vec<&str> = app.ui.toasts.iter().map(|t| t.0.as_str()).collect();
        assert_eq!(told, Vec::<&str>::new());
        assert!(app.playlists.iter().all(|p| !p.dirty));
        assert_stored(&app);
    }

    #[derive(Debug, Clone, Copy)]
    enum Op {
        NewList,
        AddRows,
        Delete,
        RemoveRows,
        Show,
        Play,
        StartAdd,
        NextAdd,
        DeliverAdd,
        StartCheck,
        ReportCheck,
        StartDownload,
        DeliverFile,
        EndDownload,
        Retry,
        Save,
        Undo,
    }

    /// Each operation with its weight.
    const OPS: [(Op, u32); 17] = [
        (Op::NewList, 9),
        (Op::AddRows, 9),
        (Op::Delete, 16),
        (Op::RemoveRows, 14),
        (Op::Show, 4),
        (Op::Play, 4),
        (Op::StartAdd, 5),
        (Op::NextAdd, 3),
        (Op::DeliverAdd, 6),
        (Op::StartCheck, 4),
        (Op::ReportCheck, 4),
        (Op::StartDownload, 4),
        (Op::DeliverFile, 6),
        (Op::EndDownload, 4),
        (Op::Retry, 2),
        (Op::Save, 8),
        (Op::Undo, 13),
    ];

    /// Random edits and undos: after each one every held list number names the list it named
    /// before, and what an undo or a save wrote loads back as the same lists.
    #[test]
    fn key_check_list_numbers_after_undo() {
        use rand::{Rng, SeedableRng, rngs::StdRng};

        const SEEDS: u64 = 100;
        const STEPS: usize = 160;
        let folder = crate::config::test_dir("app-key-check");
        let total: u32 = OPS.iter().map(|(_, w)| w).sum();
        let mut met = Met::default();
        for seed in 0..SEEDS {
            let mut rng = StdRng::seed_from_u64(seed);
            let mut cfg = Config::default();
            cfg.download.folder = Some(folder.clone());
            let (mut app, _ports) = App::for_test(cfg, Some(db::open_memory().unwrap()));
            let mut m = Model {
                lists: vec![ModelList {
                    uid: 0,
                    name: "Default".into(),
                    rows: HashSet::new(),
                }],
                entries: VecDeque::new(),
                active: 0,
                playing: 0,
                add_job: None,
                add_queue: VecDeque::new(),
                checks: Vec::new(),
                downloads: Vec::new(),
                waiting: VecDeque::new(),
                last: 0,
                last_deleted: None,
            };
            let mut trace = Trace {
                seed,
                step: 0,
                ops: VecDeque::new(),
            };
            for step in 0..STEPS {
                let mut pick = rng.random_range(0..total);
                let op = OPS
                    .iter()
                    .find(|(_, w)| {
                        let here = pick < *w;
                        pick = pick.wrapping_sub(*w);
                        here
                    })
                    .unwrap()
                    .0;
                let at = rng.random_range(0..app.playlists.len());
                trace.step = step;
                trace.ops.push_back(format!("{op:?} (list {at})"));
                if trace.ops.len() > 10 {
                    trace.ops.pop_front();
                }
                match op {
                    Op::NewList => {
                        let want = match &m.last_deleted {
                            Some(name) if rng.random_bool(0.4) => name.clone(),
                            _ => format!("P{}", m.next()),
                        };
                        app.new_playlist(want.clone());
                        let got = app.playlists.last().unwrap().name.clone();
                        m.check_name(&got, &want, &mut met.new_name_taken);
                        let uid = m.next();
                        m.lists.push(ModelList {
                            uid,
                            name: got,
                            rows: HashSet::new(),
                        });
                        m.active = uid;
                    }
                    Op::AddRows => {
                        let rows: Vec<PathBuf> =
                            (0..rng.random_range(1..4)).map(|_| m.path()).collect();
                        m.lists[at].rows.extend(rows.clone());
                        let tracks = rows.into_iter().map(Track::from_path);
                        app.edit_playlist(at, |p| p.add(tracks));
                    }
                    Op::Delete => m.delete(&mut app, at, &mut met),
                    Op::RemoveRows => {
                        let len = app.playlists[at].len();
                        let picked: std::collections::BTreeSet<usize> =
                            (0..len).filter(|_| rng.random_bool(0.4)).collect();
                        if !picked.is_empty() {
                            let tracks = &app.playlists[at].tracks;
                            let rows: Vec<PathBuf> =
                                picked.iter().map(|&i| tracks[i].path.clone()).collect();
                            for row in &rows {
                                m.lists[at].rows.remove(row);
                            }
                            app.playlists[at].selected = picked;
                            app.remove_rows(at, Playlist::remove_selected);
                            let uid = m.lists[at].uid;
                            m.push(ModelEntry::Rows { uid, rows }, &mut met);
                        }
                    }
                    Op::Show => {
                        app.active = at;
                        m.active = m.lists[at].uid;
                    }
                    Op::Play => {
                        app.playing_list = at;
                        m.playing = m.lists[at].uid;
                    }
                    Op::StartAdd => {
                        let aim = Aim::List(m.lists[at].uid);
                        if app.add_job.is_none() {
                            let (tx, job) = job::fake();
                            app.add_job = Some(add_job(job, at));
                            m.add_job = Some((tx, aim));
                        } else {
                            app.add_queue.push_back(AddRequest {
                                paths: Vec::new(),
                                target: AddTarget::List(at),
                                play: false,
                            });
                            m.add_queue.push_back(aim);
                        }
                    }
                    // The running add ends and the next one starts, without the thread that
                    // `start_next_add` would give it.
                    Op::NextAdd => {
                        app.add_job = app.add_queue.pop_front().map(|r| {
                            let (tx, job) = job::fake();
                            m.add_job = Some((tx, m.add_queue.pop_front().unwrap()));
                            AddJob {
                                target: r.target,
                                ..add_job(job, 0)
                            }
                        });
                        if app.add_job.is_none() {
                            m.add_job = None;
                        }
                    }
                    Op::DeliverAdd => {
                        let row = m.path();
                        if let Some((tx, aim)) = &m.add_job {
                            let (tx, aim) = (tx.clone(), *aim);
                            match aim {
                                Aim::List(uid) => {
                                    m.list(uid).rows.insert(row.clone());
                                }
                                Aim::Dropped(was) => {
                                    met.dropped_add_after_undo += u32::from(m.has(was));
                                }
                            }
                            tx.send(AddEvent::Tracks(vec![Track::from_path(row)]))
                                .unwrap();
                            app.handle_add_events();
                        }
                    }
                    Op::StartCheck => {
                        let (tx, job) = job::fake();
                        let target = AddTarget::List(at);
                        app.dead_checks.push(DeadCheck { job, target });
                        m.checks.push((tx, m.lists[at].uid));
                    }
                    Op::ReportCheck => {
                        if !m.checks.is_empty() {
                            let (tx, uid) = m.checks.remove(rng.random_range(0..m.checks.len()));
                            let list = m.lists.iter().position(|l| l.uid == uid).unwrap();
                            // In row order, so that a seed repeats.
                            let dead: Vec<PathBuf> = app.playlists[list]
                                .tracks
                                .iter()
                                .filter(|_| rng.random_bool(0.3))
                                .map(|t| t.path.clone())
                                .collect();
                            for row in &dead {
                                m.lists[list].rows.remove(row);
                            }
                            tx.send(DeadPaths(dead.iter().cloned().collect())).unwrap();
                            app.handle_dead_events();
                            if !dead.is_empty() {
                                m.push(ModelEntry::Rows { uid, rows: dead }, &mut met);
                            }
                        }
                    }
                    Op::StartDownload => {
                        app.active = at;
                        m.active = m.lists[at].uid;
                        app.start_download("https://e/x", false);
                        let id = app.downloads().last().unwrap().id;
                        m.downloads.push(ModelDownload {
                            id,
                            aim: Aim::List(m.active),
                            is: DownloadIs::Waiting,
                        });
                        m.waiting.push_back(id);
                        m.start_next_download();
                    }
                    Op::DeliverFile => {
                        let row = m.path();
                        let running = m.downloads.iter_mut().find(|d| d.is == DownloadIs::Running);
                        if let Some(d) = running {
                            // A deleted target: the files go to the shown list, said once.
                            let (uid, told) = match d.aim {
                                Aim::List(uid) => (uid, 0),
                                Aim::Dropped(was) => {
                                    d.aim = Aim::List(m.active);
                                    let after = m.lists.iter().any(|l| l.uid == was);
                                    met.dropped_download_after_undo += u32::from(after);
                                    (m.active, 1)
                                }
                            };
                            m.list(uid).rows.insert(row.clone());
                            let notices = |app: &App| {
                                let toasts = app.ui.toasts.iter();
                                toasts
                                    .filter(|t| t.0 == super::super::downloads::DOWNLOAD_LIST_GONE)
                                    .count()
                            };
                            let before = notices(&app);
                            let file = DownloadEvent::File {
                                path: row,
                                track: None,
                            };
                            app.dl.started.last().unwrap().tx.send(file).unwrap();
                            app.handle_download_events();
                            assert_eq!(notices(&app) - before, told, "notices");
                        }
                    }
                    Op::EndDownload => {
                        let running = m.downloads.iter_mut().find(|d| d.is == DownloadIs::Running);
                        if let Some(d) = running {
                            let end = if rng.random_bool(0.5) {
                                d.is = DownloadIs::Failed;
                                DownloadEvent::Failed("no".into())
                            } else {
                                d.is = DownloadIs::Done;
                                DownloadEvent::Done { files: Vec::new() }
                            };
                            app.dl.started.last().unwrap().tx.send(end).unwrap();
                            app.handle_download_events();
                            m.start_next_download();
                        }
                    }
                    Op::Retry => {
                        let failed = m.downloads.iter_mut().find(|d| d.is == DownloadIs::Failed);
                        if let Some(d) = failed {
                            d.is = DownloadIs::Waiting;
                            let id = d.id;
                            app.retry_download(id);
                            m.waiting.push_back(id);
                            m.start_next_download();
                        }
                    }
                    Op::Save => {
                        let (_, error) = save_lists(app.db.as_mut(), true, &mut app.playlists);
                        assert_eq!(error, None);
                        assert_stored(&app);
                    }
                    Op::Undo => {
                        // A list is saved by its undo, rows with the next save.
                        if m.undo(&mut app, &mut met) {
                            assert_stored(&app);
                        }
                    }
                }
                m.compare(&app);
            }
        }
        let counts = [
            met.stand_in_replaced,
            met.stand_in_kept_for_a_track,
            met.stand_in_kept_for_a_target,
            met.playing_list_undone,
            met.new_name_taken,
            met.undone_name_taken,
            met.empty_list_deleted,
            met.oldest_pushed_out,
            met.dropped_add_after_undo,
            met.dropped_download_after_undo,
            met.database_number_reused,
        ];
        assert!(counts.iter().all(|&n| n >= 5), "{met:#?}");
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
