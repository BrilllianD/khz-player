//! Tag writes of the app: a queue of runs and the one `tag-write` job. Scans, upserts and tag
//! runs never overlap: the others wait while `App::tags_busy` holds, and a run starts only when
//! no scan and no upsert are active.

use std::collections::{HashMap, HashSet, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};

use super::playlists::refresh_entries;
use super::*;
use crate::job::{self, Terminal};
use crate::library::tag_write::{self, TagEdit};

/// Names one run of `write_tags`, so that whoever asked for it sees and stops only its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TagRunId(u64);

/// What one run of `write_tags` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagReport {
    pub written: usize,
    pub failed: Vec<(PathBuf, String)>,
    /// Files left as they were because the run was cancelled or lost.
    pub not_tried: usize,
}

/// A written file as read after the write.
struct Followed {
    track: Track,
    /// The database took the new tags.
    stored: bool,
}

enum TagEvent {
    /// One per path, in the order of the run.
    File(Result<Box<Followed>, String>),
    /// The library as loaded after the last file; `None` without a database.
    Done(Option<Result<Vec<Track>, String>>),
}

impl Terminal for TagEvent {
    fn is_terminal(&self) -> bool {
        matches!(self, Self::Done(_))
    }
}

/// The run whose job is active.
struct Run {
    id: TagRunId,
    job: Job<TagEvent>,
    paths: Vec<PathBuf>,
    /// Files finished, written or failed.
    done: usize,
    written: usize,
    failed: Vec<(PathBuf, String)>,
    followed: Vec<Followed>,
}

impl Run {
    fn new(id: TagRunId, job: Job<TagEvent>, paths: Vec<PathBuf>) -> Self {
        Self {
            id,
            job,
            paths,
            done: 0,
            written: 0,
            failed: Vec::new(),
            followed: Vec::new(),
        }
    }

    fn record(&mut self, result: Result<Box<Followed>, String>) {
        match result {
            Ok(followed) => {
                self.written += 1;
                self.followed.push(*followed);
            }
            Err(why) => self.failed.push((self.paths[self.done].clone(), why)),
        }
        self.done += 1;
    }
}

#[derive(Default)]
pub(super) struct TagRuns {
    /// The id of the last run asked for.
    last: u64,
    waiting: VecDeque<(TagRunId, Vec<PathBuf>, TagEdit)>,
    active: Option<Run>,
    /// Of the runs that ended, until each is taken.
    reports: HashMap<TagRunId, TagReport>,
    /// Runs that have not ended and whose report nobody will take.
    unread: HashSet<TagRunId>,
    /// Written tracks by path, for the running add job: it may have read a file before the write.
    pub(super) overtaken: HashMap<PathBuf, Track>,
    /// Run by the next job thread before its first file.
    #[cfg(test)]
    before_run: Option<Box<dyn FnOnce() + Send>>,
}

impl TagRuns {
    fn keep_report(&mut self, id: TagRunId, report: TagReport) {
        if !self.unread.remove(&id) {
            self.reports.insert(id, report);
        }
    }

    /// The run is active or waits.
    fn has(&self, id: TagRunId) -> bool {
        self.active.as_ref().is_some_and(|run| run.id == id)
            || self.waiting.iter().any(|(waits, ..)| *waits == id)
    }
}

impl App {
    /// Writes `edit` to each of `paths` on a job, once per path and in their order. A run waits
    /// for the scan, the upsert and the runs before it. `None`: there is nothing to do.
    pub fn write_tags(&mut self, paths: Vec<PathBuf>, edit: TagEdit) -> Option<TagRunId> {
        let mut seen = HashSet::new();
        let paths: Vec<PathBuf> = paths
            .into_iter()
            .filter(|p| seen.insert(p.clone()))
            .collect();
        if paths.is_empty() || edit.is_empty() {
            return None;
        }
        self.tags.last += 1;
        let id = TagRunId(self.tags.last);
        self.tags.waiting.push_back((id, paths, edit));
        self.start_next_tag_run();
        Some(id)
    }

    /// Files done and in all of the run; `None` once it has ended.
    pub fn tag_run(&self, id: TagRunId) -> Option<(usize, usize)> {
        if let Some(run) = self.tags.active.as_ref().filter(|run| run.id == id) {
            return Some((run.done, run.paths.len()));
        }
        let waiting = self.tags.waiting.iter().find(|(waits, ..)| *waits == id);
        waiting.map(|(_, paths, _)| (0, paths.len()))
    }

    /// The run has not started: a scan, an upsert or another run is before it.
    pub fn tag_run_waits(&self, id: TagRunId) -> bool {
        self.tags.waiting.iter().any(|(waits, ..)| *waits == id)
    }

    /// Ends the run after the file in work, or drops it while it waits.
    pub fn cancel_tag_run(&mut self, id: TagRunId) {
        if let Some(run) = self.tags.active.as_ref().filter(|run| run.id == id) {
            run.job.cancel();
            return;
        }
        let at = self
            .tags
            .waiting
            .iter()
            .position(|(waits, ..)| *waits == id);
        let Some((_, paths, _)) = at.and_then(|at| self.tags.waiting.remove(at)) else {
            return;
        };
        let report = TagReport {
            written: 0,
            failed: Vec::new(),
            not_tried: paths.len(),
        };
        self.tags.keep_report(id, report);
        self.release_queued_scan();
    }

    /// The report of the run once it has ended, once.
    pub fn take_tag_report(&mut self, id: TagRunId) -> Option<TagReport> {
        self.tags.reports.remove(&id)
    }

    /// The window of the run is gone: the run goes on, and its report is not kept.
    pub(crate) fn forget_tag_run(&mut self, id: TagRunId) {
        if self.tags.reports.remove(&id).is_none() && self.tags.has(id) {
            self.tags.unread.insert(id);
        }
    }

    /// How many runs were ever asked for.
    #[cfg(test)]
    pub(crate) fn tag_runs_asked(&self) -> u64 {
        self.tags.last
    }

    /// A run is active or waits.
    pub(super) fn tags_busy(&self) -> bool {
        self.tags.active.is_some() || !self.tags.waiting.is_empty()
    }

    /// Starts no further run and asks the active one to stop after its file.
    pub(super) fn quit_tag_runs(&mut self) {
        self.tags.waiting.clear();
        if let Some(run) = &self.tags.active {
            run.job.cancel();
        }
    }

    /// For shutdown only: waits for the active job, whose events are lost.
    pub(super) fn wait_tag_run(&mut self, timeout: Duration) {
        if let Some(run) = &mut self.tags.active {
            run.job.wait_finished(timeout);
        }
    }

    /// Hands on the scan that waited for the runs.
    fn release_queued_scan(&mut self) {
        if !self.tags_busy()
            && self.scan.is_none()
            && let Some(ask) = self.scan_queued.take()
        {
            self.request_scan(ask.request, ask.quiet);
        }
    }

    fn start_next_tag_run(&mut self) {
        if self.tags.active.is_some() || self.scan.is_some() || self.dl.upserting() {
            return;
        }
        let Some((id, paths, edit)) = self.tags.waiting.pop_front() else {
            return;
        };
        let job = self.spawn_tag_job(paths.clone(), edit);
        self.tags.active = Some(Run::new(id, job, paths));
    }

    fn spawn_tag_job(&mut self, paths: Vec<PathBuf>, edit: TagEdit) -> Job<TagEvent> {
        let db_path = self.db.is_some().then(|| self.db_path.clone());
        #[cfg(test)]
        let before_run = self.tags.before_run.take();
        job::spawn("tag-write", self.ctx.clone(), move |sink, cancel| {
            #[cfg(test)]
            if let Some(hook) = before_run {
                hook();
            }
            let conn = db_path.map(|path| {
                db::open(&path).map_err(|e| {
                    tracing::warn!("tag write: {e}");
                    e.to_string()
                })
            });
            for path in &paths {
                if cancel.is_set() {
                    break;
                }
                let open = conn.as_ref().and_then(|c| c.as_ref().ok());
                sink.send(TagEvent::File(write_one(open, path, &edit)));
            }
            let library =
                conn.map(|c| c.and_then(|c| db::load_tracks(&c).map_err(|e| e.to_string())));
            sink.send(TagEvent::Done(library));
        })
    }

    /// Takes what the active run did, ends it when its job has, and starts the next one.
    pub(crate) fn handle_tag_events(&mut self) {
        if let Some(run) = &mut self.tags.active {
            // `Some(None)`: the job is lost.
            let mut end = None;
            for item in run.job.poll() {
                match item {
                    Poll::Event(TagEvent::File(result)) => run.record(result),
                    Poll::Event(TagEvent::Done(library)) => end = Some(Some(library)),
                    Poll::Lost => end = Some(None),
                }
            }
            if let Some(end) = end {
                self.end_tag_run(end);
                return;
            }
        }
        self.start_next_tag_run();
    }

    /// Shows the new tags everywhere, stores the report and lets what waited go on.
    fn end_tag_run(&mut self, end: Option<Option<Result<Vec<Track>, String>>>) {
        let Some(mut run) = self.tags.active.take() else {
            return;
        };
        // The new library, or whether the one shown is now older than the files.
        let (library, outdated) = match end {
            Some(Some(Ok(tracks))) => (Some(tracks), false),
            Some(Some(Err(e))) => {
                tracing::error!("library reload after a tag write: {e}");
                self.owe_reload();
                (None, true)
            }
            Some(None) => (None, false),
            None => {
                tracing::warn!("tag writing stopped unexpectedly");
                if let Some(path) = run.paths.get(run.done) {
                    let why = "stopped unexpectedly".to_string();
                    run.failed.push((path.clone(), why));
                }
                if run.written > 0 {
                    self.owe_reload();
                }
                (None, run.written > 0)
            }
        };
        let loaded = library.is_some();
        if let Some(tracks) = library {
            self.library = tracks;
            self.library_gen += 1;
        }
        // The row of the new library where it has the new tags, as it holds the measured gain
        // too; else the track read from the file.
        let rows: HashMap<&Path, &Track> = if loaded {
            let written: HashSet<&Path> = run
                .followed
                .iter()
                .filter(|f| f.stored)
                .map(|f| f.track.path.as_path())
                .collect();
            self.library
                .iter()
                .filter(|t| written.contains(t.path.as_path()))
                .map(|t| (t.path.as_path(), t))
                .collect()
        } else {
            HashMap::new()
        };
        let fresh: Vec<(Track, bool)> = run
            .followed
            .iter()
            .map(|f| match rows.get(f.track.path.as_path()) {
                Some(row) => ((*row).clone(), true),
                None => (f.track.clone(), false),
            })
            .collect();
        // Older reads that wait must not bring the old tags back.
        for (track, _) in &fresh {
            for pending in self.dl.pending.iter_mut().filter(|t| t.path == track.path) {
                *pending = track.clone();
            }
            if self.add_job.is_some() {
                self.tags
                    .overtaken
                    .insert(track.path.clone(), track.clone());
            }
        }
        if loaded {
            self.refresh_playlist_metadata();
        }
        // What the reload of the library does not reach.
        let unwritten = self.dl.unwritten();
        let overlay: Vec<Track> = fresh
            .iter()
            .filter(|(t, in_library)| {
                outdated || !in_library || unwritten.contains(t.path.as_path())
            })
            .map(|(t, _)| t.clone())
            .collect();
        if !overlay.is_empty() {
            let now = self.now.as_ref().map(|n| n.path.clone());
            let r = refresh_entries(&mut self.playlists, now.as_deref(), &overlay, |old, new| {
                old != new
            });
            self.after_entries_refreshed(r);
        }
        if let Some(info) = &mut self.ui.modals.info
            && let Some((track, _)) = fresh.iter().find(|(t, _)| t.path == info.path)
        {
            *info = track.clone();
        }
        let not_tried = run.paths.len() - run.written - run.failed.len();
        let report = TagReport {
            written: run.written,
            failed: run.failed,
            not_tried,
        };
        self.tags.keep_report(run.id, report);
        self.start_next_tag_run();
        self.release_queued_scan();
        // An owed reload starts only in the next frame.
        self.ctx.request_repaint();
    }
}

/// Writes one file and takes it into the database.
fn write_one(
    conn: Option<&Connection>,
    path: &Path,
    edit: &TagEdit,
) -> Result<Box<Followed>, String> {
    let written = catch_unwind(AssertUnwindSafe(|| tag_write::write(path, edit)))
        .map_err(|_| "the tag writer panicked".to_string())?
        .map_err(|e| e.to_string())?;
    let stored = conn.is_some_and(|conn| {
        db::tags_written(conn, written.old_stamp, &written.track)
            .inspect_err(|e| tracing::warn!("{}: {e}", path.display()))
            .is_ok()
    });
    Ok(Box::new(Followed {
        track: written.track,
        stored,
    }))
}

#[cfg(test)]
mod tests;
