//! Download queue and wiring: one yt-dlp job runs at a time, the rest wait FIFO.

use std::collections::{HashMap, VecDeque};

use super::playlists::{self, AddTarget};
use super::*;
use crate::download::{self, DownloadEvent, ProbeGroups, Request, Tool, ToolStatus, Tools};
use crate::job::{self, Terminal};
use crate::paths::{config_folder, is_below};

#[derive(Debug, Clone, PartialEq)]
pub enum DownloadState {
    Queued,
    Running {
        percent: Option<f32>,
        stage: Option<String>,
        downloaded: Option<u64>,
        total: Option<u64>,
        speed: Option<f64>,
        eta_secs: Option<u64>,
        retry: Option<String>,
    },
    Done,
    Failed(String),
    Cancelled,
}

impl DownloadState {
    /// Waiting or running: the download has not ended.
    pub(crate) fn is_active(&self) -> bool {
        matches!(self, DownloadState::Queued | DownloadState::Running { .. })
    }

    /// A fresh running state with every progress field empty.
    fn running_empty() -> DownloadState {
        DownloadState::Running {
            percent: None,
            stage: None,
            downloaded: None,
            total: None,
            speed: None,
            eta_secs: None,
            retry: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DownloadRow {
    pub id: u64,
    pub url: String,
    pub title: Option<String>,
    pub state: DownloadState,
    pub keep_video: bool,
    pub files: Vec<PathBuf>,
}

pub(super) const DOWNLOAD_LIST_GONE: &str =
    "The playlist of a download was deleted: its files go to the current playlist";

pub(super) struct Queued {
    pub(super) id: u64,
    pub(super) req: Request,
}

/// Rows of this session plus the FIFO of waiting requests. Pure: no threads.
#[derive(Default)]
pub(super) struct DownloadQueue {
    rows: Vec<DownloadRow>,
    waiting: VecDeque<Queued>,
    running: Option<u64>,
    next_id: u64,
    /// The request of every row in the list, by row id, so a failed row can be retried unchanged.
    requests: HashMap<u64, Request>,
    /// The playlist each row's files go to, by row id; kept for retries.
    targets: HashMap<u64, AddTarget>,
    /// The paths each row's download already delivered, by row id; kept for retries.
    delivered: HashMap<u64, HashSet<PathBuf>>,
}

impl DownloadQueue {
    pub(super) fn push(&mut self, req: Request, target: AddTarget) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        self.rows.push(DownloadRow {
            id,
            url: req.url.clone(),
            title: None,
            state: DownloadState::Queued,
            keep_video: req.keep_video,
            files: Vec::new(),
        });
        self.requests.insert(id, req.clone());
        self.targets.insert(id, target);
        self.waiting.push_back(Queued { id, req });
        id
    }

    /// The id of the newest download, cleared or not; 0 before the first.
    pub(super) fn newest(&self) -> u64 {
        self.next_id
    }

    pub(super) fn target(&self, id: u64) -> Option<AddTarget> {
        self.targets.get(&id).copied()
    }

    pub(super) fn set_target(&mut self, id: u64, t: AddTarget) {
        self.targets.insert(id, t);
    }

    /// Shifts every row's target after list `removed` was deleted.
    pub(super) fn retarget(&mut self, removed: usize) {
        for t in self.targets.values_mut() {
            *t = playlists::retarget(*t, removed);
        }
    }

    /// Shifts every row's target after a list was inserted at `at`.
    pub(super) fn retarget_back(&mut self, at: usize) {
        for t in self.targets.values_mut() {
            *t = playlists::retarget_back(*t, at);
        }
    }

    /// Whether a row that can still deliver files (waiting, running or open to a retry) aims
    /// at list `list`.
    pub(super) fn aims_at(&self, list: usize) -> bool {
        let target = Some(AddTarget::List(list));
        self.rows
            .iter()
            .any(|r| r.state != DownloadState::Done && self.target(r.id) == target)
    }

    /// Next waiting request; `None` while one runs. Marks its row running.
    pub(super) fn pop_next(&mut self) -> Option<Queued> {
        if self.running.is_some() {
            return None;
        }
        let q = self.waiting.pop_front()?;
        self.running = Some(q.id);
        self.set_state(q.id, DownloadState::running_empty());
        Some(q)
    }

    /// Event order across the two reader threads is free; only the terminal event is last.
    pub(super) fn apply(&mut self, id: u64, ev: &DownloadEvent) {
        let Some(row) = self.rows.iter_mut().find(|r| r.id == id) else {
            return;
        };
        let (mut percent, mut stage, mut downloaded, mut total, mut speed, mut eta_secs, mut retry) =
            match &row.state {
                DownloadState::Running {
                    percent,
                    stage,
                    downloaded,
                    total,
                    speed,
                    eta_secs,
                    retry,
                } => (
                    *percent,
                    stage.clone(),
                    *downloaded,
                    *total,
                    *speed,
                    *eta_secs,
                    retry.clone(),
                ),
                _ => (None, None, None, None, None, None, None),
            };
        match ev {
            DownloadEvent::Title(t) => row.title = Some(t.clone()),
            DownloadEvent::Progress {
                percent: p,
                downloaded: d,
                total: t,
                speed: sp,
                eta_secs: eta,
            } => {
                percent = *p;
                downloaded = *d;
                total = *t;
                speed = *sp;
                eta_secs = *eta;
                retry = None;
            }
            DownloadEvent::Stage(s) => stage = Some(s.clone()),
            DownloadEvent::File { path: p, .. } => {
                if !row.files.contains(p) {
                    row.files.push(p.clone());
                }
            }
            DownloadEvent::Retrying(t) => retry = Some(t.clone()),
            DownloadEvent::Done { .. } => row.state = DownloadState::Done,
            DownloadEvent::Failed(m) => row.state = DownloadState::Failed(m.clone()),
            DownloadEvent::Cancelled => row.state = DownloadState::Cancelled,
        }
        if !ev.is_terminal() {
            row.state = DownloadState::Running {
                percent,
                stage,
                downloaded,
                total,
                speed,
                eta_secs,
                retry,
            };
        } else if self.running == Some(id) {
            self.running = None;
        }
    }

    /// Whether `path` is new for row `id`'s download; records it in any case.
    pub(super) fn first_delivery(&mut self, id: u64, path: &Path) -> bool {
        self.delivered
            .entry(id)
            .or_default()
            .insert(path.to_path_buf())
    }

    /// Requeues the identical request on a failed or cancelled row; `false` changes nothing.
    pub(super) fn retry(&mut self, id: u64) -> bool {
        let Some(row) = self.rows.iter_mut().find(|r| r.id == id) else {
            return false;
        };
        if !matches!(
            row.state,
            DownloadState::Failed(_) | DownloadState::Cancelled
        ) {
            return false;
        }
        let Some(req) = self.requests.get(&id).cloned() else {
            return false;
        };
        row.state = DownloadState::Queued;
        row.files.clear();
        self.waiting.push_back(Queued { id, req });
        true
    }

    /// Rows still waiting or running.
    pub(super) fn active(&self) -> usize {
        self.rows.iter().filter(|r| r.state.is_active()).count()
    }

    /// Drops the ended rows with their requests and targets; their ids are not used again.
    pub(super) fn clear_ended(&mut self) {
        self.rows.retain(|r| r.state.is_active());
        let kept: HashSet<u64> = self.rows.iter().map(|r| r.id).collect();
        self.requests.retain(|id, _| kept.contains(id));
        self.targets.retain(|id, _| kept.contains(id));
        self.delivered.retain(|id, _| kept.contains(id));
    }

    pub(super) fn lost(&mut self, id: u64) {
        self.set_state(id, DownloadState::Failed("stopped unexpectedly".into()));
        if self.running == Some(id) {
            self.running = None;
        }
    }

    pub(super) fn cancel_waiting(&mut self, id: u64) -> bool {
        let Some(i) = self.waiting.iter().position(|q| q.id == id) else {
            return false;
        };
        self.waiting.remove(i);
        self.set_state(id, DownloadState::Cancelled);
        true
    }

    pub(super) fn rows(&self) -> &[DownloadRow] {
        &self.rows
    }

    pub(super) fn label(&self) -> Option<String> {
        let waiting = self.waiting.len();
        let running = self
            .running
            .and_then(|id| self.rows.iter().find(|r| r.id == id));
        if running.is_none() && waiting == 0 {
            return None;
        }
        if let Some(DownloadRow {
            state: DownloadState::Running {
                percent: Some(p), ..
            },
            ..
        }) = running
        {
            let mut s = format!("DL {:.0}%", p.clamp(0.0, 100.0));
            if waiting > 0 {
                s.push_str(&format!(" +{waiting}"));
            }
            return Some(s);
        }
        Some(format!("DL {}", usize::from(running.is_some()) + waiting))
    }

    fn set_state(&mut self, id: u64, state: DownloadState) {
        if let Some(r) = self.rows.iter_mut().find(|r| r.id == id) {
            r.state = state;
        }
    }
}

/// Download folder: configured one, else `<first root>/Downloads`, else `<audio dir>/Downloads`.
pub(super) fn destination(
    folder: Option<&Path>,
    roots: &[PathBuf],
    audio_dir: Option<PathBuf>,
) -> Option<PathBuf> {
    if let Some(f) = folder {
        return Some(f.to_path_buf());
    }
    if let Some(r) = roots.first() {
        return Some(r.join("Downloads"));
    }
    audio_dir.map(|d| d.join("Downloads"))
}

pub(super) fn inside_root(path: &Path, roots: &[PathBuf]) -> bool {
    roots.iter().any(|r| is_below(path, r))
}

/// Answer of one tool probe.
pub(super) struct Probed(pub(super) Tool, pub(super) Result<String, String>);

impl Terminal for Probed {
    fn is_terminal(&self) -> bool {
        true
    }
}

/// What a `library-upsert` job did: the failed rows and, if it reloaded, the library.
pub(super) struct Upserted {
    failed: Vec<(PathBuf, String)>,
    reload: Option<Result<Vec<Track>, String>>,
}

impl Terminal for Upserted {
    fn is_terminal(&self) -> bool {
        true
    }
}

/// The one `library-upsert` job in flight.
struct Upserting {
    job: Job<Upserted>,
    /// `App::library_gen` at the spawn; a later value makes the reload stale.
    library_gen: u64,
    /// No tracks to write: a lost job of this kind is not retried.
    reload_only: bool,
    /// The job took over an owed reload, which is owed again if it brings none.
    pays: bool,
    /// The files whose rows are not yet written.
    paths: Vec<PathBuf>,
}

/// An upsert "started" in a test: the test sends the result on `tx`.
#[cfg(test)]
pub(super) struct FakeUpsert {
    pub(super) tracks: Vec<Track>,
    pub(super) tx: crossbeam_channel::Sender<Upserted>,
}

pub(super) struct Running {
    id: u64,
    job: Job<DownloadEvent>,
    warned_outside: bool,
}

/// A download "started" in a test: no yt-dlp runs, the test sends its events on `tx`.
#[cfg(test)]
pub(super) struct FakeStart {
    pub(super) id: u64,
    pub(super) req: Request,
    pub(super) tx: crossbeam_channel::Sender<DownloadEvent>,
}

impl Downloads {
    pub(super) fn upserting(&self) -> bool {
        self.upsert.is_some()
    }

    /// Files whose own upsert waits or runs: the database holds an older row for them.
    pub(super) fn unwritten(&self) -> HashSet<&Path> {
        let waiting = self.pending.iter().map(|t| t.path.as_path());
        let running = self.upsert.iter().flat_map(|run| &run.paths);
        waiting.chain(running.map(PathBuf::as_path)).collect()
    }
}

#[derive(Default)]
pub(super) struct Downloads {
    pub(super) queue: DownloadQueue,
    running: Option<Running>,
    /// Library-root files waiting for the scan to end before they are upserted.
    pub(super) pending: Vec<Track>,
    upsert: Option<Upserting>,
    /// The library is older than the database, as after a reload that was dropped or lost;
    /// one runs once no scan and no upsert do.
    reload_owed: bool,
    #[cfg(test)]
    pub(super) upserts_started: Vec<FakeUpsert>,
    /// Version probes still running.
    probes: Vec<(Tool, Job<Probed>)>,
    /// The programs they run, killed on exit.
    probe_groups: ProbeGroups,
    /// A test's own time limit of a probe, in place of `PROBE_LIMIT`.
    #[cfg(test)]
    probe_limit: Option<std::time::Duration>,
    /// `None` until the probes start, which happens once.
    tools: Option<ToolStatus>,
    #[cfg(test)]
    pub(super) started: Vec<FakeStart>,
}

impl Downloads {
    /// One job per tool, so that a slow one holds up no other.
    fn start_probes(&mut self, tools: Tools, repaint: &egui::Context) {
        self.tools = Some(ToolStatus::default());
        let limit = download::PROBE_LIMIT;
        #[cfg(test)]
        let limit = self.probe_limit.unwrap_or(limit);
        for tool in [Tool::Ytdlp, Tool::Ffmpeg, Tool::Mpv] {
            let tools = tools.clone();
            let groups = self.probe_groups.clone();
            let job = job::spawn("tool-probe", repaint.clone(), move |sink, _| {
                let answer = download::probe(tool, &tools, limit, &groups);
                sink.send(Probed(tool, answer));
            });
            self.probes.push((tool, job));
        }
    }
}

impl App {
    pub fn start_download(&mut self, url: &str, keep_video: bool) {
        let url = match download::validate_url(url) {
            Ok(u) => u,
            Err(e) => {
                self.toast(format!("Download: {e}"));
                return;
            }
        };
        let folder = self.cfg.download.folder.as_deref().map(config_folder);
        let roots = self.library_roots();
        let audio = directories::UserDirs::new().and_then(|u| u.audio_dir().map(Path::to_path_buf));
        let Some(dest) = destination(folder.as_deref(), &roots, audio) else {
            self.toast("Download: no destination folder (set download.folder in config.toml)");
            return;
        };
        let req = Request {
            url,
            dest,
            keep_video,
            playlist: self.cfg.download.playlist,
            max_height: self.cfg.download.max_height,
        };
        self.dl.queue.push(req, AddTarget::List(self.active));
        self.start_next_download();
    }

    pub fn cancel_download(&mut self, id: u64) {
        match &self.dl.running {
            Some(r) if r.id == id => r.job.cancel(),
            _ => {
                self.dl.queue.cancel_waiting(id);
            }
        }
    }

    /// Requeues a failed or cancelled download with the request it started with.
    pub fn retry_download(&mut self, id: u64) {
        if self.dl.queue.retry(id) {
            self.start_next_download();
        }
    }

    /// Takes the finished, failed and cancelled downloads off the list; their files stay.
    pub fn clear_downloads(&mut self) {
        self.dl.queue.clear_ended();
    }

    /// Downloads still waiting or running.
    pub fn downloads_active(&self) -> usize {
        self.dl.queue.active()
    }

    pub fn downloads(&self) -> &[DownloadRow] {
        self.dl.queue.rows()
    }

    pub fn download_label(&self) -> Option<String> {
        self.dl.queue.label()
    }

    /// Cached tool versions; the first call starts the probes.
    pub fn tool_status(&mut self) -> &ToolStatus {
        if self.dl.tools.is_none() {
            self.dl.start_probes(Tools::default(), &self.ctx);
        }
        self.dl.tools.get_or_insert_default()
    }

    /// Presets the tool versions: no probe runs after it.
    #[cfg(test)]
    pub(crate) fn set_tool_status(&mut self, tools: ToolStatus) {
        self.dl.tools = Some(tools);
    }

    /// The download started last fails with `reason`.
    #[cfg(test)]
    pub(crate) fn fail_download(&mut self, reason: &str) {
        let last = self.dl.started.last().expect("a started download");
        last.tx
            .send(DownloadEvent::Failed(reason.to_owned()))
            .unwrap();
        self.handle_download_events();
    }

    /// Cancels the running download on exit; the job thread stops its process group.
    pub(super) fn cancel_running_download(&self) {
        if let Some(r) = &self.dl.running {
            r.job.cancel();
        }
    }

    /// Kills the version probes on exit: each runs in its own process group.
    pub(super) fn kill_running_probes(&self) {
        self.dl.probe_groups.close();
    }

    /// Waits up to `timeout` for the running download to finish; logs when it does not.
    pub(super) fn wait_running_download(&mut self, timeout: Duration) {
        if let Some(r) = &mut self.dl.running
            && !r.job.wait_finished(timeout)
        {
            tracing::warn!("download did not stop within {timeout:?}");
        }
    }

    fn start_next_download(&mut self) {
        if self.dl.running.is_some() {
            return;
        }
        if let Some(q) = self.dl.queue.pop_next() {
            let job = self.spawn_download(q.id, q.req);
            self.dl.running = Some(Running {
                id: q.id,
                job,
                warned_outside: false,
            });
        }
    }

    #[cfg(not(test))]
    fn spawn_download(&mut self, _id: u64, req: Request) -> Job<DownloadEvent> {
        download::start(
            req,
            Tools::default(),
            download::temp_root(),
            self.ctx.clone(),
        )
    }

    /// Tests never run yt-dlp: the start is recorded for the test to drive.
    #[cfg(test)]
    fn spawn_download(&mut self, id: u64, req: Request) -> Job<DownloadEvent> {
        let (tx, job) = job::fake();
        self.dl.started.push(FakeStart { id, req, tx });
        job
    }

    pub(super) fn handle_download_events(&mut self) {
        if let Some(run) = &mut self.dl.running {
            let polled = run.job.poll();
            let finished = run.job.is_finished();
            let id = run.id;
            for item in polled {
                match item {
                    Poll::Event(ev) => {
                        if let DownloadEvent::Failed(m) = &ev {
                            self.download_failed(id, m);
                        }
                        self.dl.queue.apply(id, &ev);
                        if let DownloadEvent::File { path, track } = ev {
                            self.download_file(id, path, track);
                        }
                    }
                    Poll::Lost => {
                        self.dl.queue.lost(id);
                        self.download_failed(id, "stopped unexpectedly");
                    }
                }
            }
            if finished {
                self.dl.running = None;
                self.start_next_download();
            }
        }
        self.dl.probes.retain_mut(|(tool, job)| {
            for item in job.poll() {
                let (tool, answer) = match item {
                    Poll::Event(Probed(tool, answer)) => (tool, answer),
                    Poll::Lost => (*tool, Err("probe stopped".into())),
                };
                let status = self.dl.tools.get_or_insert_default();
                let field = match tool {
                    Tool::Ytdlp => &mut status.ytdlp,
                    Tool::Ffmpeg => &mut status.ffmpeg,
                    Tool::Mpv => &mut status.mpv,
                };
                *field = Some(answer);
            }
            !job.is_finished()
        });
        self.handle_upsert_events();
        self.flush_download_pending();
    }

    /// The list row `id`'s files go to. A deleted target falls back to the active
    /// list with one notice, and the row stays on that list.
    fn download_list(&mut self, id: u64) -> usize {
        if let Some(AddTarget::List(i)) = self.dl.queue.target(id)
            && i < self.playlists.len()
        {
            return i;
        }
        self.dl.queue.set_target(id, AddTarget::List(self.active));
        self.notice(DOWNLOAD_LIST_GONE);
        self.active
    }

    fn download_file(&mut self, id: u64, path: PathBuf, track: Option<Track>) {
        let t = track.unwrap_or_else(|| Track::from_path(path.clone()));
        if self.dl.queue.first_delivery(id, &path) {
            let list = self.download_list(id);
            self.playlists[list].add([t.clone()]);
            self.after_playlist_edit();
        }
        let roots = self.library_roots();
        if inside_root(&path, &roots) {
            if self.db.is_some() {
                self.dl.pending.push(t);
            } else {
                tracing::warn!(
                    "no library database: {} added to the playlist only",
                    path.display()
                );
            }
        } else if let Some(r) = &mut self.dl.running
            && !r.warned_outside
        {
            r.warned_outside = true;
            self.notice("Downloaded outside the library folders: added to the playlist only");
        }
    }

    fn flush_download_pending(&mut self) {
        if self.scan.is_some() || self.dl.upserting() || self.tags_busy() || self.db.is_none() {
            return;
        }
        if !self.dl.pending.is_empty() {
            let pending = std::mem::take(&mut self.dl.pending);
            self.start_upsert(pending);
        } else if self.dl.reload_owed {
            self.start_upsert(Vec::new());
        }
    }

    /// Upserts `tracks` and reloads the library on a job; no tracks means reload only.
    fn start_upsert(&mut self, tracks: Vec<Track>) {
        let reload_only = tracks.is_empty();
        let paths = tracks.iter().map(|t| t.path.clone()).collect();
        let job = self.spawn_upsert(tracks);
        self.dl.upsert = Some(Upserting {
            job,
            library_gen: self.library_gen,
            reload_only,
            pays: std::mem::take(&mut self.dl.reload_owed),
            paths,
        });
    }

    /// The database got newer than the library: reload it once no scan and no upsert run.
    pub(super) fn owe_reload(&mut self) {
        self.dl.reload_owed = true;
    }

    #[cfg(not(test))]
    fn spawn_upsert(&mut self, tracks: Vec<Track>) -> Job<Upserted> {
        let db_path = self.db_path.clone();
        job::spawn("library-upsert", self.ctx.clone(), move |sink, _| {
            sink.send(match db::open(&db_path) {
                Ok(conn) => upsert_and_reload(&conn, &tracks),
                Err(e) => Upserted {
                    failed: vec![],
                    reload: Some(Err(e.to_string())),
                },
            });
        })
    }

    /// Tests run no thread: the start is recorded for the test to drive.
    #[cfg(test)]
    fn spawn_upsert(&mut self, tracks: Vec<Track>) -> Job<Upserted> {
        let (tx, job) = job::fake();
        self.dl.upserts_started.push(FakeUpsert { tracks, tx });
        job
    }

    fn handle_upsert_events(&mut self) {
        let Some(run) = &mut self.dl.upsert else {
            return;
        };
        let polled = run.job.poll();
        let finished = run.job.is_finished();
        let spawned_at = run.library_gen;
        let reload_only = run.reload_only;
        let pays = run.pays;
        // Its rows are written or given up, so its own result may refresh them.
        if !polled.is_empty() {
            run.paths.clear();
        }
        for item in polled {
            match item {
                Poll::Event(Upserted { failed, reload }) => {
                    for (path, e) in failed {
                        self.toast(format!("Library update failed for {}: {e}", path.display()));
                    }
                    match reload {
                        Some(Ok(tracks)) => {
                            if self.scan.is_none() && self.library_gen == spawned_at {
                                self.library = tracks;
                                self.library_gen += 1;
                                self.refresh_playlist_metadata();
                            } else {
                                self.dl.reload_owed = true;
                            }
                        }
                        Some(Err(e)) => {
                            self.toast(format!("Library update failed: {e}"));
                            // A reload only is not retried: a broken database would loop.
                            self.dl.reload_owed |= pays && !reload_only;
                        }
                        None => self.dl.reload_owed |= pays && !reload_only,
                    }
                }
                Poll::Lost => {
                    self.toast("Library update stopped unexpectedly");
                    // The write may have committed. A lost reload is not retried: no loop.
                    self.dl.reload_owed |= !reload_only;
                }
            }
        }
        if finished {
            self.dl.upsert = None;
        }
    }
}

/// Upserts every track; a failure does not stop the rest.
/// Returns the number of successful upserts and each failure with its path.
fn upsert_each(db: &Connection, tracks: &[Track]) -> (usize, Vec<(PathBuf, rusqlite::Error)>) {
    let mut ok = 0;
    let mut failed = Vec::new();
    for t in tracks {
        match db::upsert_one(db, t) {
            Ok(()) => ok += 1,
            Err(e) => failed.push((t.path.clone(), e)),
        }
    }
    (ok, failed)
}

/// The body of a `library-upsert` job. An empty batch is a reload only.
fn upsert_and_reload(conn: &Connection, tracks: &[Track]) -> Upserted {
    let (ok, failed) = upsert_each(conn, tracks);
    let reload =
        (ok > 0 || tracks.is_empty()).then(|| db::load_tracks(conn).map_err(|e| e.to_string()));
    Upserted {
        failed: failed
            .into_iter()
            .map(|(path, e)| (path, e.to_string()))
            .collect(),
        reload,
    }
}

/// Runs the upserts that a test recorded and hands their results to the app.
#[cfg(test)]
pub(super) fn finish_upserts(app: &mut App) {
    for f in std::mem::take(&mut app.dl.upserts_started) {
        let done = upsert_and_reload(app.db.as_ref().unwrap(), &f.tracks);
        f.tx.send(done).unwrap();
    }
    app.handle_download_events();
}

/// The next tracks announced since the last look, as path and gain. A measurement or a
/// reload never loads the playing track again.
#[cfg(test)]
#[track_caller]
pub(super) fn announced(
    ports: &crate::app::TestPorts,
) -> Vec<(PathBuf, crate::library::ReplayGain)> {
    use crate::audio::Command;
    let mut next = Vec::new();
    for command in ports.commands.try_iter() {
        match command {
            Command::PrefetchNext(Some((path, gain, _))) => next.push((path, gain)),
            Command::Load { .. } | Command::Resume { .. } => panic!("loaded again"),
            _ => {}
        }
    }
    next
}

#[cfg(test)]
pub(super) fn now_playing(path: &Path) -> crate::audio::decoder::TrackInfo {
    crate::audio::decoder::TrackInfo {
        path: path.to_path_buf(),
        sample_rate: Some(48_000),
        channels: Some(2),
        duration: None,
        kbps: None,
        codec: String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Meta;
    use crate::library::scanner::ScanEvent;

    const T: AddTarget = AddTarget::List(0);

    /// A `File` event without tags.
    fn file_event(p: &Path) -> DownloadEvent {
        DownloadEvent::File {
            path: p.to_path_buf(),
            track: None,
        }
    }

    fn track(p: &str, title: &str) -> Track {
        Track {
            path: PathBuf::from(p),
            meta: Meta::Read { mtime: 1 },
            title: Some(title.into()),
            ..Default::default()
        }
    }

    /// Makes every insert of a track titled `bad` fail.
    const FAIL_BAD: &str = "CREATE TEMP TRIGGER fail_bad BEFORE INSERT ON tracks \
         WHEN NEW.title = 'bad' BEGIN SELECT RAISE(ABORT, 'boom'); END;";

    fn failing_db() -> Connection {
        let conn = db::open_memory().unwrap();
        conn.execute_batch(FAIL_BAD).unwrap();
        conn
    }

    #[test]
    fn upsert_each_continues_past_a_failure() {
        let conn = failing_db();
        let tracks = [
            track("/m/a.opus", "a"),
            track("/m/b.opus", "bad"),
            track("/m/c.opus", "c"),
        ];
        let (ok, failed) = upsert_each(&conn, &tracks);
        assert_eq!(ok, 2);
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].0, PathBuf::from("/m/b.opus"));
        let mut paths: Vec<PathBuf> = db::load_tracks(&conn)
            .unwrap()
            .into_iter()
            .map(|t| t.path)
            .collect();
        paths.sort();
        assert_eq!(
            paths,
            [PathBuf::from("/m/a.opus"), PathBuf::from("/m/c.opus")]
        );
    }

    #[test]
    fn upsert_each_all_fail() {
        let conn = failing_db();
        let (ok, failed) = upsert_each(&conn, &[track("/m/b.opus", "bad")]);
        assert_eq!(ok, 0);
        assert_eq!(failed.len(), 1);
        assert!(db::load_tracks(&conn).unwrap().is_empty());
    }

    fn req(url: &str) -> Request {
        Request {
            url: url.into(),
            dest: PathBuf::from("/d"),
            keep_video: false,
            playlist: false,
            max_height: 1080,
        }
    }

    fn done() -> DownloadEvent {
        DownloadEvent::Done { files: vec![] }
    }

    fn prog(p: f32) -> DownloadEvent {
        DownloadEvent::Progress {
            percent: Some(p),
            downloaded: None,
            total: None,
            speed: None,
            eta_secs: None,
        }
    }

    #[test]
    fn queue_runs_one_at_a_time_fifo() {
        let mut q = DownloadQueue::default();
        assert_eq!(q.push(req("a"), T), 1);
        q.push(req("b"), T);
        q.push(req("c"), T);
        assert_eq!(q.pop_next().map(|x| x.id), Some(1));
        assert!(q.pop_next().is_none());
        q.apply(1, &done());
        assert_eq!(q.pop_next().map(|x| x.id), Some(2));
        assert!(q.pop_next().is_none());
    }

    #[test]
    fn clear_drops_only_ended_rows() {
        let mut q = DownloadQueue::default();
        for (i, url) in ["a", "b", "c", "d", "e", "f"].into_iter().enumerate() {
            q.push(req(url), AddTarget::List(i + 1));
        }
        q.pop_next();
        q.apply(1, &done());
        assert!(q.cancel_waiting(3));
        q.pop_next();
        q.apply(2, &DownloadEvent::Failed("x".into()));
        assert_eq!(q.pop_next().map(|x| x.id), Some(4));

        let kept = q.rows()[3..].to_vec();
        let check = |q: &DownloadQueue| {
            assert_eq!(q.rows(), kept);
            let mut ids: Vec<u64> = q.requests.keys().copied().collect();
            ids.sort_unstable();
            assert_eq!(ids, [4, 5, 6]);
            let mut ids: Vec<u64> = q.targets.keys().copied().collect();
            ids.sort_unstable();
            assert_eq!(ids, [4, 5, 6]);
            assert_eq!(q.active(), 3);
        };
        assert!(q.aims_at(2));
        q.clear_ended();
        check(&q);
        assert!(!q.aims_at(2));
        assert!(!q.retry(2));
        q.clear_ended();
        check(&q);

        assert_eq!(q.push(req("g"), T), 7);
        assert!(q.pop_next().is_none());
        q.apply(4, &done());
        for id in [5, 6, 7] {
            assert_eq!(q.pop_next().map(|x| x.id), Some(id));
            assert!(q.pop_next().is_none());
            q.apply(id, &done());
        }
    }

    #[test]
    fn events_in_any_order() {
        let mut q = DownloadQueue::default();
        let id = q.push(req("a"), T);
        q.pop_next();
        q.apply(id, &prog(10.0));
        q.apply(id, &file_event(Path::new("/d/x.opus")));
        q.apply(id, &DownloadEvent::Stage("ExtractAudio".into()));
        q.apply(id, &DownloadEvent::Title("T".into()));
        q.apply(id, &prog(55.0));
        let row = &q.rows()[0];
        assert_eq!(row.title.as_deref(), Some("T"));
        assert_eq!(
            row.state,
            DownloadState::Running {
                percent: Some(55.0),
                stage: Some("ExtractAudio".into()),
                downloaded: None,
                total: None,
                speed: None,
                eta_secs: None,
                retry: None,
            }
        );
        let id2 = q.push(req("b"), T);
        q.apply(id, &done());
        q.pop_next();
        q.apply(id2, &prog(1.0));
        assert_eq!(q.rows()[1].title, None);
    }

    #[test]
    fn terminal_states() {
        let mut q = DownloadQueue::default();
        for u in ["a", "b", "c"] {
            q.push(req(u), T);
        }
        q.pop_next();
        q.apply(1, &DownloadEvent::Failed("boom".into()));
        assert_eq!(q.rows()[0].state, DownloadState::Failed("boom".into()));
        q.pop_next();
        q.apply(2, &DownloadEvent::Cancelled);
        assert_eq!(q.rows()[1].state, DownloadState::Cancelled);
        q.pop_next();
        q.lost(3);
        assert_eq!(
            q.rows()[2].state,
            DownloadState::Failed("stopped unexpectedly".into())
        );
        assert_eq!(q.label(), None);
    }

    #[test]
    fn cancel_waiting_skips_request() {
        let mut q = DownloadQueue::default();
        q.push(req("a"), T);
        q.push(req("b"), T);
        q.push(req("c"), T);
        q.pop_next();
        assert!(q.cancel_waiting(2));
        assert_eq!(q.rows()[1].state, DownloadState::Cancelled);
        assert!(!q.cancel_waiting(1), "running id");
        assert!(!q.cancel_waiting(99), "unknown id");
        q.apply(1, &done());
        assert_eq!(q.pop_next().map(|x| x.id), Some(3));
    }

    #[test]
    fn label_rules() {
        let mut q = DownloadQueue::default();
        assert_eq!(q.label(), None);
        q.push(req("a"), T);
        assert_eq!(q.label().as_deref(), Some("DL 1"));
        q.pop_next();
        assert_eq!(q.label().as_deref(), Some("DL 1"));
        q.apply(1, &prog(42.4));
        assert_eq!(q.label().as_deref(), Some("DL 42%"));
        q.push(req("b"), T);
        q.push(req("c"), T);
        assert_eq!(q.label().as_deref(), Some("DL 42% +2"));
        q.apply(1, &done());
        assert_eq!(q.label().as_deref(), Some("DL 2"));
        q.pop_next();
        assert_eq!(q.label().as_deref(), Some("DL 2"));
        q.push(req("d"), T);
        assert_eq!(q.label().as_deref(), Some("DL 3"));
    }

    #[test]
    fn progress_fields_and_retry_text() {
        let mut q = DownloadQueue::default();
        let id = q.push(req("a"), T);
        q.pop_next();
        q.apply(id, &DownloadEvent::Retrying("r".into()));
        q.apply(id, &DownloadEvent::Stage("Merger".into()));
        let DownloadState::Running { stage, retry, .. } = &q.rows()[0].state else {
            panic!("still running");
        };
        assert_eq!(retry.as_deref(), Some("r"));
        assert_eq!(stage.as_deref(), Some("Merger"));
        q.apply(
            id,
            &DownloadEvent::Progress {
                percent: Some(1.5),
                downloaded: Some(2),
                total: Some(3),
                speed: Some(4.5),
                eta_secs: Some(5),
            },
        );
        let DownloadState::Running {
            percent,
            downloaded,
            total,
            speed,
            eta_secs,
            retry,
            ..
        } = &q.rows()[0].state
        else {
            panic!("still running");
        };
        assert_eq!(*percent, Some(1.5));
        assert_eq!(*downloaded, Some(2));
        assert_eq!(*total, Some(3));
        assert_eq!(*speed, Some(4.5));
        assert_eq!(*eta_secs, Some(5));
        assert_eq!(*retry, None, "a Progress clears the retry text");
        let p = PathBuf::from("/d/x.opus");
        q.apply(id, &file_event(&p));
        q.apply(id, &file_event(&p));
        assert_eq!(q.rows()[0].files, vec![p]);
    }

    #[test]
    fn retry_requeues_identical_request_on_same_row() {
        let mut q = DownloadQueue::default();
        let req = Request {
            url: "a".into(),
            dest: PathBuf::from("/d"),
            keep_video: true,
            playlist: true,
            max_height: 720,
        };
        assert_eq!(q.push(req.clone(), T), 1);
        let popped = q.pop_next().expect("starts");
        assert_eq!(popped.req, req);
        q.apply(1, &DownloadEvent::Failed("boom".into()));
        assert!(q.retry(1));
        assert_eq!(q.rows().len(), 1, "retry keeps the same row");
        let row = &q.rows()[0];
        assert_eq!(row.id, 1);
        assert_eq!(row.state, DownloadState::Queued);
        assert!(row.keep_video);
        assert!(row.files.is_empty());
        let popped = q.pop_next().expect("runs again");
        assert_eq!(popped.id, 1);
        assert_eq!(popped.req, req);
    }

    #[test]
    fn a_cleared_download_is_no_new_one() {
        let mut app = app_abc(Path::new("/d"), 0);
        for i in 0..2 {
            app.start_download(&format!("https://e/{i}"), false);
        }
        app.open_jobs();
        let seen = app.ui.modals.jobs_newest;
        app.cancel_download(2);
        app.clear_downloads();
        app.ui.modals.jobs_open = false;
        app.open_jobs();
        assert_eq!(app.ui.modals.jobs_newest, seen);

        app.start_download("https://e/2", false);
        app.open_jobs();
        assert_eq!(app.ui.modals.jobs_newest, seen, "the open list moves");
        app.ui.modals.jobs_open = false;
        app.open_jobs();
        assert_ne!(app.ui.modals.jobs_newest, seen);
    }

    #[test]
    fn retry_requires_failed_or_cancelled() {
        let mut q = DownloadQueue::default();
        let id = q.push(req("a"), T);
        assert!(!q.retry(id), "queued");
        assert_eq!(q.rows()[0].state, DownloadState::Queued);
        q.pop_next();
        q.apply(id, &prog(10.0));
        assert!(!q.retry(id), "running");
        assert!(matches!(q.rows()[0].state, DownloadState::Running { .. }));
        q.apply(id, &done());
        assert!(!q.retry(id), "done");
        assert_eq!(q.rows()[0].state, DownloadState::Done);
        assert!(!q.retry(99), "unknown id");
        assert_eq!(q.rows().len(), 1);
    }

    #[test]
    fn retry_cancelled_waiting_and_fifo() {
        let mut q = DownloadQueue::default();
        q.push(req("a"), T);
        q.push(req("b"), T);
        q.pop_next();
        assert!(q.cancel_waiting(2));
        assert!(q.retry(2));
        assert_eq!(q.rows()[1].state, DownloadState::Queued);
        q.apply(1, &done());
        assert_eq!(q.pop_next().map(|x| x.id), Some(2));

        let mut q = DownloadQueue::default();
        q.push(req("a"), T);
        q.push(req("b"), T);
        q.pop_next();
        q.apply(1, &DownloadEvent::Failed("boom".into()));
        q.push(req("c"), T);
        assert!(q.retry(1));
        assert_eq!(q.pop_next().map(|x| x.id), Some(2), "queues behind b");
        q.apply(2, &done());
        assert_eq!(q.pop_next().map(|x| x.id), Some(3));
        q.apply(3, &done());
        assert_eq!(q.pop_next().map(|x| x.id), Some(1));
    }

    #[test]
    fn active_counts_queued_and_running() {
        let mut q = DownloadQueue::default();
        assert_eq!(q.active(), 0);
        q.push(req("a"), T);
        assert_eq!(q.active(), 1);
        q.push(req("b"), T);
        assert_eq!(q.active(), 2);
        q.pop_next();
        assert_eq!(q.active(), 2, "running plus queued");
        q.apply(1, &done());
        assert_eq!(q.active(), 1);
        q.pop_next();
        q.apply(2, &DownloadEvent::Failed("x".into()));
        assert_eq!(q.active(), 0);
    }

    #[test]
    fn destination_rule() {
        let roots = vec![PathBuf::from("/m/a"), PathBuf::from("/m/b")];
        let audio = Some(PathBuf::from("/home/u/Music"));
        assert_eq!(
            destination(Some(Path::new("/f")), &roots, audio.clone()),
            Some(PathBuf::from("/f"))
        );
        assert_eq!(
            destination(None, &roots, audio.clone()),
            Some(PathBuf::from("/m/a/Downloads"))
        );
        assert_eq!(
            destination(None, &[], audio),
            Some(PathBuf::from("/home/u/Music/Downloads"))
        );
        assert_eq!(destination(None, &[], None), None);
    }

    #[test]
    fn relative_config_folders_count_from_home() {
        let home = directories::BaseDirs::new()
            .unwrap()
            .home_dir()
            .to_path_buf();
        let mut cfg = Config {
            library_roots: vec![PathBuf::from("khz-test-none")],
            ..Config::default()
        };
        cfg.download.folder = Some(PathBuf::from("khz-test-dl"));
        let mut app = App::for_test(cfg, None).0;
        app.start_download("https://example.com/a", false);
        assert_eq!(app.dl.started[0].req.dest, home.join("khz-test-dl"));
        assert_eq!(app.cfg.library_roots, [PathBuf::from("khz-test-none")]);

        let cfg = Config {
            library_roots: vec![PathBuf::from("khz-test-none")],
            ..Config::default()
        };
        let mut app = App::for_test(cfg, None).0;
        app.start_download("https://example.com/a", false);
        assert_eq!(
            app.dl.started[0].req.dest,
            home.join("khz-test-none/Downloads")
        );
        assert_eq!(app.cfg.library_roots, [PathBuf::from("khz-test-none")]);
    }

    #[test]
    fn inside_root_rule() {
        let roots = vec![PathBuf::from("/m/a")];
        assert!(inside_root(Path::new("/m/a/x.opus"), &roots));
        assert!(!inside_root(Path::new("/m/ab/x.opus"), &roots));
        assert!(!inside_root(Path::new("/m/a/../b/x.opus"), &roots));
        assert!(inside_root(Path::new("/m/a"), &roots));
        assert!(!inside_root(Path::new("/m/a/x.opus"), &[PathBuf::new()]));
    }

    #[test]
    fn key_check_failure_cause_and_retry_identical_request() {
        use crate::job::Poll;
        use crate::ui::jobs_dialog::{RowButton, details, row_button, state_text};
        use std::io::Write;
        use std::os::unix::fs::PermissionsExt;
        use std::time::{Duration, Instant};

        let dir = crate::config::test_dir("dl-keycheck");
        let script = dir.join("yt-dlp");
        let body = "#!/bin/sh\n\
                    echo 'WARNING: [youtube] x: Read timed out. Retrying (1/3)...' >&2\n\
                    echo 'ERROR: [youtube] x: Read timed out' >&2\n\
                    exit 1\n";
        let mut f = std::fs::File::create(&script).unwrap();
        f.write_all(body.as_bytes()).unwrap();
        drop(f);
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

        let original = Request {
            url: "https://example.com/v".into(),
            dest: dir.join("dest"),
            keep_video: true,
            playlist: true,
            max_height: 720,
        };
        let mut q = DownloadQueue::default();
        let id = q.push(original.clone(), T);
        let first = q.pop_next().expect("starts");
        let mut job = download::start(
            first.req,
            Tools {
                ytdlp: script,
                ffmpeg: "ffmpeg".into(),
            },
            dir.join("root"),
            egui::Context::default(),
        );
        let start = Instant::now();
        while !job.is_finished() {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "download job did not finish"
            );
            for item in job.poll() {
                match item {
                    Poll::Event(ev) => q.apply(id, &ev),
                    Poll::Lost => panic!("download job lost"),
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }

        let cause = "[youtube] x: Read timed out";
        let row = q.rows().iter().find(|r| r.id == id).expect("row");
        assert_eq!(row.state, DownloadState::Failed(cause.into()));
        assert_eq!(state_text(&row.state), "failed");
        assert!(
            details(row)
                .iter()
                .any(|(k, v)| *k == "Error" && v == cause),
            "details show the cause: {:?}",
            details(row)
        );
        assert_eq!(row_button(&row.state), Some(RowButton::Retry));

        assert!(q.retry(id), "a failed row can be retried");
        assert_eq!(q.rows().len(), 1, "retry keeps the same row");
        let row = &q.rows()[0];
        assert_eq!(row.id, id);
        assert_eq!(row.state, DownloadState::Queued);
        assert!(row.keep_video, "retry keeps the original request");
        let again = q.pop_next().expect("requeued request runs");
        assert_eq!(again.id, id);
        assert_eq!(again.req, original);
    }

    #[test]
    fn queue_retarget_shifts_and_drops() {
        let mut q = DownloadQueue::default();
        let ids = [0, 1, 2].map(|i| q.push(req("a"), AddTarget::List(i)));
        q.retarget(1);
        assert_eq!(
            ids.map(|id| q.target(id)),
            [
                Some(AddTarget::List(0)),
                Some(AddTarget::Dropped),
                Some(AddTarget::List(1))
            ]
        );
        q.retarget_back(1);
        assert_eq!(
            ids.map(|id| q.target(id)),
            [
                Some(AddTarget::List(0)),
                Some(AddTarget::Dropped),
                Some(AddTarget::List(2))
            ]
        );
        assert!(q.aims_at(2) && !q.aims_at(1));
    }

    /// An App with lists A, B, C and `active` one of them; the download folder is `dir`.
    fn app_abc(dir: &Path, active: usize) -> App {
        let mut cfg = Config::default();
        cfg.download.folder = Some(dir.to_path_buf());
        let (mut app, _ports) = App::for_test(cfg, None);
        app.playlists = vec![Playlist::new("A"), Playlist::new("B"), Playlist::new("C")];
        app.active = active;
        app
    }

    /// Sends `ev` on the `k`-th started download and lets the App handle it.
    fn send(app: &mut App, k: usize, ev: DownloadEvent) {
        app.dl.started[k].tx.send(ev).unwrap();
        app.handle_download_events();
    }

    fn paths_in(app: &App, name: &str) -> Vec<PathBuf> {
        let list = app.playlists.iter().find(|p| p.name == name).unwrap();
        list.tracks.iter().map(|t| t.path.clone()).collect()
    }

    fn gone_notices(app: &App) -> usize {
        let toasts = app.ui.toasts.iter();
        toasts.filter(|(m, ..)| m == DOWNLOAD_LIST_GONE).count()
    }

    #[test]
    fn delete_before_target_keeps_list() {
        let dir = crate::config::test_dir("dl-delete-before");
        let file = dir.join("x.opus");
        let mut app = app_abc(&dir, 2);
        app.start_download("https://e/x", false);
        app.delete_playlist(0);
        send(&mut app, 0, file_event(&file));
        assert_eq!(paths_in(&app, "C"), [file]);
        assert!(paths_in(&app, "B").is_empty());
        assert_eq!(gone_notices(&app), 0);
    }

    #[test]
    fn deleted_target_falls_back_once() {
        let dir = crate::config::test_dir("dl-deleted-target");
        let files = [dir.join("x.opus"), dir.join("y.opus")];
        let mut app = app_abc(&dir, 0);
        app.start_download("https://e/x", false);
        app.active = 2;
        app.delete_playlist(0);
        send(&mut app, 0, file_event(&files[0]));
        // The row is now pinned to C: another tab switch does not move the next file.
        app.active = 0;
        send(&mut app, 0, file_event(&files[1]));
        assert_eq!(paths_in(&app, "C"), files);
        assert!(paths_in(&app, "B").is_empty());
        assert_eq!(gone_notices(&app), 1);
    }

    #[test]
    fn waiting_request_retargets() {
        let dir = crate::config::test_dir("dl-waiting");
        let file = dir.join("x.opus");
        let mut app = app_abc(&dir, 0);
        app.start_download("https://e/1", false);
        app.active = 2;
        app.start_download("https://e/2", false);
        app.delete_playlist(1);
        app.active = 0;
        send(&mut app, 0, DownloadEvent::Done { files: vec![] });
        assert_eq!(app.dl.started[1].req.url, "https://e/2");
        send(&mut app, 1, file_event(&file));
        assert_eq!(paths_in(&app, "C"), [file]);
        assert!(paths_in(&app, "A").is_empty());
        assert_eq!(gone_notices(&app), 0);
    }

    #[test]
    fn failed_download_starts_the_next() {
        let dir = crate::config::test_dir("dl-failed-next");
        let mut app = app_abc(&dir, 0);
        app.start_download("https://e/1", false);
        app.start_download("https://e/2", false);
        send(&mut app, 0, DownloadEvent::Failed("no progress".into()));
        assert_eq!(app.dl.started[1].req.url, "https://e/2");
    }

    #[test]
    fn a_failed_download_is_told_in_plain_words() {
        let dir = crate::config::test_dir("dl-plain-words");
        let mut app = app_abc(&dir, 0);
        let messages = |app: &App| -> Vec<(String, Severity)> {
            let toasts = app.ui.toasts.iter();
            toasts.map(|(m, _, s)| (m.clone(), *s)).collect()
        };
        let told = |id, sentence: &str| {
            let text = format!("Download failed: {sentence}");
            (text, Severity::DownloadFailed(id))
        };
        let raw = "[generic] x: Unable to download webpage: HTTP Error 502: Bad Gateway";
        app.start_download("https://e/1", false);
        send(&mut app, 0, DownloadEvent::Failed(raw.into()));
        assert_eq!(messages(&app), [told(1, "the server did not answer")]);
        assert_eq!(app.downloads()[0].state, DownloadState::Failed(raw.into()));

        app.ui.toasts.clear();
        app.start_download("https://e/2", false);
        // Waits behind it, so the lost row is not the newest one.
        app.start_download("https://e/3", false);
        // The download thread is lost: its sender is gone without a last event.
        drop(app.dl.started.pop());
        app.handle_download_events();
        assert_eq!(messages(&app), [told(2, "yt-dlp stopped unexpectedly")]);

        app.ui.toasts.clear();
        send(&mut app, 1, DownloadEvent::Cancelled);
        assert_eq!(messages(&app), []);

        // Row 1 fails again after a retry: both messages lead to it.
        app.retry_download(1);
        send(&mut app, 2, DownloadEvent::Failed(raw.into()));
        app.retry_download(1);
        send(&mut app, 3, DownloadEvent::Failed(raw.into()));
        let twice = told(1, "the server did not answer");
        assert_eq!(messages(&app), [twice.clone(), twice]);
    }

    #[test]
    fn open_jobs_at_only_for_rows_that_matter() {
        let dir = crate::config::test_dir("dl-open-at");
        let mut app = app_abc(&dir, 0);
        for i in 1..=5 {
            app.start_download(&format!("https://e/{i}"), false);
        }
        // Row 1 fails, row 2 ends, row 3 runs, row 4 waits and row 5 is cancelled while waiting.
        send(&mut app, 0, DownloadEvent::Failed("x".into()));
        send(&mut app, 1, DownloadEvent::Done { files: vec![] });
        app.cancel_download(5);
        let states: Vec<DownloadState> = app.downloads().iter().map(|r| r.state.clone()).collect();
        assert!(
            matches!(
                states.as_slice(),
                [
                    DownloadState::Failed(_),
                    DownloadState::Done,
                    DownloadState::Running { .. },
                    DownloadState::Queued,
                    DownloadState::Cancelled
                ]
            ),
            "{states:?}"
        );
        for (id, row) in [
            (1, Some(1)),
            (2, None),
            (3, Some(3)),
            (4, Some(4)),
            (5, None),
            (9, None),
        ] {
            app.ui.modals.jobs_open = false;
            app.open_jobs_at(id);
            assert!(app.ui.modals.jobs_open, "row {id}");
            assert_eq!(app.ui.modals.jobs_row, row, "row {id}");
        }
        // A retried row waits behind the running one and is still scrolled to.
        app.retry_download(1);
        assert_eq!(app.downloads()[0].state, DownloadState::Queued);
        app.open_jobs_at(1);
        assert_eq!(app.ui.modals.jobs_row, Some(1));
        // A dialog closed before the scroll is done leaves nothing for the next opening.
        app.ui.modals.jobs_open = false;
        app.open_jobs();
        assert_eq!(app.ui.modals.jobs_row, None);
    }

    #[test]
    fn retry_keeps_target() {
        let dir = crate::config::test_dir("dl-retry");
        let file = dir.join("x.opus");
        let mut app = app_abc(&dir, 0);
        app.start_download("https://e/x", false);
        send(&mut app, 0, DownloadEvent::Failed("x".into()));
        app.active = 2;
        app.retry_download(1);
        assert_eq!(app.dl.started[1].id, 1);
        send(&mut app, 1, file_event(&file));
        assert_eq!(paths_in(&app, "A"), std::slice::from_ref(&file));
        assert!(paths_in(&app, "C").is_empty());
        assert_eq!(gone_notices(&app), 0);

        // Same, but the target is deleted before the retry.
        let mut app = app_abc(&dir, 0);
        app.start_download("https://e/x", false);
        send(&mut app, 0, DownloadEvent::Failed("x".into()));
        app.active = 2;
        app.delete_playlist(0);
        app.retry_download(1);
        send(&mut app, 1, file_event(&file));
        assert_eq!(paths_in(&app, "C"), [file]);
        assert!(paths_in(&app, "B").is_empty());
        assert_eq!(gone_notices(&app), 1);
    }

    #[test]
    fn a_retry_adds_a_delivered_file_once() {
        for end in ["failed", "cancelled"] {
            let root = crate::config::test_dir(&format!("dl-retry-once-{end}"));
            let dest = root.join("Downloads");
            let files = [dest.join("a.opus"), dest.join("b.opus")];
            let mut app = app_with_root(&root, &dest);
            app.start_download("https://e/x", false);
            send(&mut app, 0, file_event(&files[0]));
            send(
                &mut app,
                0,
                if end == "failed" {
                    DownloadEvent::Failed("boom".into())
                } else {
                    DownloadEvent::Cancelled
                },
            );
            app.retry_download(1);
            send(&mut app, 1, file_event(&files[0]));
            send(&mut app, 1, file_event(&files[1]));
            send(&mut app, 1, done());
            let listed: Vec<PathBuf> = app.playlists[0]
                .tracks
                .iter()
                .map(|t| t.path.clone())
                .collect();
            assert_eq!(listed, files, "{end}");
            assert_eq!(app.downloads()[0].files, files, "{end}");
            // The library still gets the file from the retry.
            finish_upserts(&mut app);
            let retried: Vec<PathBuf> = app
                .dl
                .upserts_started
                .iter()
                .flat_map(|u| u.tracks.iter().map(|t| t.path.clone()))
                .collect();
            assert!(retried.contains(&files[0]), "{end}: {retried:?}");
        }

        // The row of `a` removed before the retry does not come back.
        let root = crate::config::test_dir("dl-retry-once-removed");
        let dest = root.join("Downloads");
        let a = dest.join("a.opus");
        let b = dest.join("b.opus");
        let mut app = app_with_root(&root, &dest);
        app.start_download("https://e/x", false);
        send(&mut app, 0, file_event(&a));
        send(&mut app, 0, DownloadEvent::Failed("boom".into()));
        app.playlists[0].tracks.retain(|t| t.path != a);
        app.retry_download(1);
        send(&mut app, 1, file_event(&a));
        send(&mut app, 1, file_event(&b));
        send(&mut app, 1, done());
        let listed: Vec<PathBuf> = app.playlists[0]
            .tracks
            .iter()
            .map(|t| t.path.clone())
            .collect();
        assert_eq!(listed, [b]);

        // "Clear" drops the memory of a delivered file.
        let root = crate::config::test_dir("dl-retry-once-clear");
        let dest = root.join("Downloads");
        let a = dest.join("a.opus");
        let mut app = app_with_root(&root, &dest);
        app.start_download("https://e/x", false);
        send(&mut app, 0, file_event(&a));
        send(&mut app, 0, done());
        app.clear_downloads();
        assert!(app.downloads().is_empty());
        assert!(app.dl.queue.delivered.is_empty());

        // A target playlist deleted before the retry adds no second row anywhere.
        let root = crate::config::test_dir("dl-retry-once-target-gone");
        let dest = root.join("Downloads");
        let a = dest.join("a.opus");
        let b = dest.join("b.opus");
        let mut cfg = Config {
            library_roots: vec![root.clone()],
            ..Config::default()
        };
        cfg.download.folder = Some(dest.clone());
        let (mut app, _ports) = App::for_test(cfg, Some(db::open_memory().unwrap()));
        app.playlists = vec![Playlist::new("A"), Playlist::new("B")];
        app.active = 0;
        app.start_download("https://e/x", false);
        send(&mut app, 0, file_event(&a));
        send(&mut app, 0, DownloadEvent::Failed("boom".into()));
        app.delete_playlist(0);
        app.retry_download(1);
        send(&mut app, 1, file_event(&a));
        send(&mut app, 1, file_event(&b));
        send(&mut app, 1, done());
        assert_eq!(paths_in(&app, "B"), [b]);
        assert!(
            !app.playlists
                .iter()
                .any(|p| p.tracks.iter().any(|t| t.path == a))
        );
        assert_eq!(gone_notices(&app), 1);
    }

    #[test]
    fn download_target_survives_tab_switch() {
        let dir = crate::config::test_dir("dl-tab-switch");
        let file = dir.join("x.opus");
        let mut app = app_abc(&dir, 0);
        app.playlists = vec![Playlist::new("A"), Playlist::new("B")];
        app.start_download("https://e/x", false);
        app.active = 1;
        send(&mut app, 0, file_event(&file));
        let files = vec![file.clone()];
        send(&mut app, 0, DownloadEvent::Done { files });
        assert_eq!(paths_in(&app, "A"), std::slice::from_ref(&file));
        assert!(paths_in(&app, "B").is_empty());
        assert_eq!(app.downloads()[0].files, [file]);
    }

    /// An App with the library root `root`, a database and downloads going to `dest`.
    fn app_with_root(root: &Path, dest: &Path) -> App {
        let mut cfg = Config {
            library_roots: vec![root.to_path_buf()],
            ..Config::default()
        };
        cfg.download.folder = Some(dest.to_path_buf());
        App::for_test(cfg, Some(db::open_memory().unwrap())).0
    }

    #[test]
    fn download_inside_root_waits_for_scan() {
        let root = crate::config::test_dir("dl-scan-root");
        let file = root.join("in.opus");
        let mut app = app_with_root(&root, &root);
        let (_scan_tx, scan) = job::fake::<crate::library::scanner::ScanEvent>();
        app.scan = Some(scan);
        let library_gen = app.library_gen;
        let in_library = |app: &App| app.library.iter().any(|t| t.path == file);

        app.start_download("https://e/x", false);
        send(&mut app, 0, read_event(&file));
        assert!(!in_library(&app), "upserted while the scan runs");
        assert_eq!(app.library_gen, library_gen);

        app.scan = None;
        app.handle_download_events();
        assert!(!in_library(&app), "upserted on the UI thread");
        assert_eq!(app.dl.upserts_started.len(), 1);

        finish_upserts(&mut app);
        assert!(in_library(&app));
        assert_eq!(app.library_gen, library_gen + 1);
    }

    /// A `File` event as the job sends it: an existing file with its tags read.
    fn read_event(p: &Path) -> DownloadEvent {
        std::fs::write(p, b"not audio").unwrap();
        DownloadEvent::File {
            path: p.to_path_buf(),
            track: Some(tags::read(p)),
        }
    }

    #[test]
    fn a_measurement_reaches_the_library_and_the_playlists() {
        for during in ["nothing", "scan", "upsert"] {
            let root = crate::config::test_dir(&format!("dl-measure-end-{during}"));
            let files = [root.join("a.wav"), root.join("b.wav")];
            for (file, amplitude) in files.iter().zip([0.5_f32, 0.1]) {
                let samples: Vec<f32> = (0..44100)
                    .map(|i| amplitude * (i as f32 * 0.142).sin())
                    .collect();
                crate::audio::decoder::fixtures::write_float_wav(file, 44100, &samples);
            }
            let mut cfg = Config {
                library_roots: vec![root.clone()],
                ..Config::default()
            };
            cfg.video.enabled = false;
            let (mut app, ports) = App::for_test(cfg, None);
            app.db_path = root.join("library.db");
            let conn = db::open(&app.db_path).unwrap();
            for file in &files {
                db::upsert_one(&conn, &tags::read(file)).unwrap();
            }
            app.library = db::load_tracks(&conn).unwrap();
            app.db = Some(conn);
            app.playlists[0].add(app.library.clone());
            app.playlists[0].set_current(0);
            app.playing_list = 0;
            app.now = Some(now_playing(&files[0]));
            app.now_track = Some(app.library[0].clone());
            app.refresh_prefetch();
            assert_eq!(
                announced(&ports).pop(),
                Some((files[1].clone(), Default::default())),
                "{during}"
            );

            // An upsert that reads the database before anything is measured.
            let early = (during == "upsert").then(|| {
                let next = track(root.join("c.opus").to_str().unwrap(), "c");
                app.dl.pending.push(next);
                app.handle_download_events();
                let started = app.dl.upserts_started.remove(0);
                let done = upsert_and_reload(app.db.as_ref().unwrap(), &started.tracks);
                (started.tx, done)
            });
            let scan = (during == "scan").then(|| {
                let (tx, job) = job::fake::<ScanEvent>();
                app.scan = Some(job);
                tx
            });

            app.start_loudness();
            let start = Instant::now();
            while app.loudness.is_some() {
                assert!(start.elapsed() < Duration::from_secs(20), "{during}: hangs");
                app.handle_loudness_events();
                std::thread::sleep(Duration::from_millis(1));
            }
            app.handle_download_events();
            if let Some(tx) = scan {
                assert!(app.dl.upserts_started.is_empty(), "a reload during a scan");
                tx.send(ScanEvent::Error("boom".into())).unwrap();
                app.handle_scan_events();
                app.handle_download_events();
            }
            if let Some((tx, done)) = early {
                tx.send(done).unwrap();
                app.handle_download_events();
            }
            finish_upserts(&mut app);

            for (i, file) in files.iter().enumerate() {
                let in_library = app.library.iter().find(|t| &t.path == file).unwrap();
                let gain = in_library.measured;
                assert!(gain.track_gain_db.is_some(), "{during}: {file:?}");
                assert_eq!(app.playlists[0].tracks[i].measured, gain, "{during}");
            }
            let next = app.playlists[0].tracks[1].measured;
            assert_eq!(
                announced(&ports).pop(),
                Some((files[1].clone(), next)),
                "{during}"
            );
        }
    }

    /// The old row of a file downloaded again must not replace its new entry before its own
    /// upsert has ended.
    #[test]
    fn a_reload_leaves_a_file_that_is_still_to_be_written() {
        use crate::library::ReplayGain;

        for during in ["waits", "runs", "measured"] {
            for playing in [true, false] {
                let what = format!("{during}, playing {playing}");
                let root = crate::config::test_dir(&format!("dl-unwritten-{during}-{playing}"));
                let file = root.join("b.opus");
                let other = root.join("other.opus");
                let version = |title: &str, mtime, size| {
                    let mut t = track(file.to_str().unwrap(), title);
                    t.meta = Meta::Read { mtime };
                    t.size = size;
                    t
                };
                let mut cfg = Config {
                    library_roots: vec![root.clone()],
                    ..Config::default()
                };
                cfg.download.folder = Some(root.clone());
                cfg.video.enabled = false;
                let (mut app, ports) = App::for_test(cfg, Some(db::open_memory().unwrap()));
                let conn = app.db.as_ref().unwrap();
                db::upsert_one(conn, &version("old", 1, 10)).unwrap();
                let loudness = db::Loudness {
                    path: file.clone(),
                    stamp: (1, 10),
                    gain: ReplayGain {
                        track_gain_db: Some(-4.0),
                        ..Default::default()
                    },
                };
                db::store_loudness(conn, &[loudness]).unwrap();
                let tags = ReplayGain {
                    track_gain_db: Some(-7.0),
                    ..Default::default()
                };
                let mut new = version("new", 2, 20);
                new.replay_gain = tags;
                app.start_download("https://e/x", false);
                let download = |app: &mut App, t: Track| {
                    let path = t.path.clone();
                    send(
                        app,
                        0,
                        DownloadEvent::File {
                            path,
                            track: Some(t),
                        },
                    );
                };
                match during {
                    "waits" => {
                        let a = track(root.join("a.opus").to_str().unwrap(), "a");
                        download(&mut app, a);
                    }
                    "measured" => {
                        app.owe_reload();
                        app.handle_download_events();
                    }
                    _ => {}
                }
                download(&mut app, new);

                let list = app.active;
                app.playlists[list].tracks.retain(|t| t.path == file);
                let at = usize::from(!playing);
                if !playing {
                    app.playlists[list]
                        .tracks
                        .insert(0, Track::from_path(other.clone()));
                }
                app.playlists[list].set_current(0);
                app.playing_list = list;
                app.now = Some(now_playing(if playing { &file } else { &other }));
                app.now_track = Some(app.playlists[list].tracks[0].clone());
                announced(&ports);
                app.refresh_prefetch();

                if during == "runs" {
                    let (tx, scan) = job::fake::<ScanEvent>();
                    app.scan = Some(scan);
                    // As a real start would, so that its end asks for no further scan.
                    app.scan_roots = app.library_roots();
                    let tracks = db::load_tracks(app.db.as_ref().unwrap()).unwrap();
                    tx.send(ScanEvent::Done {
                        tracks,
                        updated: 0,
                        removed: 0,
                        errors: Vec::new(),
                    })
                    .unwrap();
                    app.handle_scan_events();
                } else {
                    finish_upserts(&mut app);
                }
                let row = app.library.iter().find(|t| t.path == file).unwrap();
                assert_eq!(row.title.as_deref(), Some("old"), "{what}: no old row");
                let entry = &app.playlists[list].tracks[at];
                assert_eq!(entry.title.as_deref(), Some("new"), "{what}");
                assert_eq!(entry.measured, ReplayGain::default(), "{what}");
                if playing {
                    let now = app.now_track.as_ref().unwrap();
                    assert_eq!(now.title.as_deref(), Some("new"), "{what}");
                } else {
                    // The one in force is the last one sent, before the old reload or after it.
                    let next = announced(&ports).pop();
                    assert_eq!(next, Some((file.clone(), tags)), "{what}");
                }

                // Its own upsert ends, and with it the reload that has its new row.
                for _ in 0..3 {
                    finish_upserts(&mut app);
                }
                assert!(app.dl.upserts_started.is_empty(), "{what}");
                // `added_at` comes only from the database, which keeps the first one.
                let row = app.library.iter().find(|t| t.path == file).unwrap();
                assert!(row.added_at.is_some(), "{what}");
                let entry = &app.playlists[list].tracks[at];
                assert_eq!(
                    (entry.title.as_deref(), entry.added_at),
                    (Some("new"), row.added_at),
                    "{what}"
                );
                if playing {
                    let now = app.now_track.as_ref().unwrap();
                    assert_eq!(now.added_at, row.added_at, "{what}");
                }
            }
        }
    }

    #[test]
    fn a_failed_reload_of_its_own_is_not_retried() {
        let root = crate::config::test_dir("dl-failed-reload");
        let mut app = app_with_root(&root, &root);
        app.owe_reload();
        app.handle_download_events();
        let started = app.dl.upserts_started.remove(0);
        assert!(started.tracks.is_empty());
        let done = Upserted {
            failed: Vec::new(),
            reload: Some(Err("broken".into())),
        };
        started.tx.send(done).unwrap();
        app.handle_download_events();
        assert!(
            app.dl.upserts_started.is_empty(),
            "a broken database looped"
        );
        assert_eq!(app.ui.toasts.len(), 1);
    }

    #[test]
    fn second_flush_waits_for_running_upsert() {
        let root = crate::config::test_dir("dl-second-flush");
        let files = [root.join("a.opus"), root.join("b.opus")];
        let mut app = app_with_root(&root, &root);
        app.start_download("https://e/x", false);
        let in_library = |app: &App, p: &Path| app.library.iter().any(|t| t.path == p);
        let started = |app: &App| -> Vec<Vec<PathBuf>> {
            let jobs = app.dl.upserts_started.iter();
            jobs.map(|f| f.tracks.iter().map(|t| t.path.clone()).collect())
                .collect()
        };

        send(&mut app, 0, read_event(&files[0]));
        send(&mut app, 0, read_event(&files[1]));
        assert_eq!(started(&app), [[files[0].clone()]]);

        finish_upserts(&mut app);
        assert!(in_library(&app, &files[0]));
        assert!(!in_library(&app, &files[1]));
        assert_eq!(started(&app), [[files[1].clone()]]);

        finish_upserts(&mut app);
        assert!(in_library(&app, &files[1]));
        assert!(app.dl.upserts_started.is_empty());
    }

    /// An App with one upsert started for `file` inside the library root.
    fn app_with_upsert(root: &Path, file: &Path) -> App {
        let mut app = app_with_root(root, root);
        app.start_download("https://e/x", false);
        send(&mut app, 0, read_event(file));
        assert_eq!(app.dl.upserts_started.len(), 1);
        app
    }

    #[test]
    fn stale_reload_after_scan_is_replaced() {
        let root = crate::config::test_dir("dl-stale-reload");
        let file = root.join("in.opus");
        let mut app = app_with_upsert(&root, &file);
        let in_library = |app: &App| app.library.iter().any(|t| t.path == file);

        // A scan ended while the upsert ran.
        app.library = Vec::new();
        app.library_gen += 1;
        let library_gen = app.library_gen;

        finish_upserts(&mut app);
        assert!(!in_library(&app), "a stale reload was applied");
        assert_eq!(app.library_gen, library_gen);
        assert_eq!(app.dl.upserts_started.len(), 1);
        assert!(app.dl.upserts_started[0].tracks.is_empty());

        finish_upserts(&mut app);
        assert!(in_library(&app));
        assert_eq!(app.library_gen, library_gen + 1);
    }

    #[test]
    fn reload_dropped_while_scan_runs() {
        let root = crate::config::test_dir("dl-reload-during-scan");
        let file = root.join("in.opus");
        let mut app = app_with_upsert(&root, &file);
        let library_gen = app.library_gen;
        let (scan_tx, scan) = job::fake::<ScanEvent>();
        app.scan = Some(scan);
        let library = app.library.clone();

        finish_upserts(&mut app);
        assert_eq!(app.library, library, "applied while the scan runs");
        assert_eq!(app.library_gen, library_gen);
        assert!(app.dl.upserts_started.is_empty());

        // The scan fails: it reloads nothing, so the owed reload runs.
        scan_tx.send(ScanEvent::Error("boom".into())).unwrap();
        app.handle_scan_events();
        app.handle_download_events();
        assert_eq!(app.dl.upserts_started.len(), 1);
        assert!(app.dl.upserts_started[0].tracks.is_empty());
        finish_upserts(&mut app);
        assert!(app.library.iter().any(|t| t.path == file));
        assert!(app.dl.upserts_started.is_empty());
    }

    #[test]
    fn a_file_downloaded_again_gets_its_measured_gain() {
        use crate::audio::Command;
        use crate::library::ReplayGain;

        let measured = ReplayGain {
            track_gain_db: Some(-4.0),
            ..Default::default()
        };
        for owed in [false, true] {
            let row = if owed { "owed reload" } else { "reload" };
            let root = crate::config::test_dir(&format!("dl-measured-gain-{owed}"));
            let file = root.join("in.opus");
            let mut cfg = Config {
                library_roots: vec![root.clone()],
                ..Config::default()
            };
            cfg.download.folder = Some(root.clone());
            cfg.video.enabled = false;
            let (mut app, ports) = App::for_test(cfg, Some(db::open_memory().unwrap()));
            let DownloadEvent::File { track, .. } = read_event(&file) else {
                unreachable!()
            };
            let conn = app.db.as_ref().unwrap();
            db::upsert_one(conn, track.as_ref().unwrap()).unwrap();
            let loudness = db::Loudness {
                path: file.clone(),
                stamp: tags::file_stamp(&file).unwrap(),
                gain: measured,
            };
            db::store_loudness(conn, &[loudness]).unwrap();

            app.start_download("https://e/x", false);
            // Not written again: in the next second the file would be another one.
            let path = file.clone();
            send(&mut app, 0, DownloadEvent::File { path, track });
            let (list, at) = app
                .playlists
                .iter()
                .enumerate()
                .find_map(|(i, p)| Some((i, p.tracks.iter().position(|t| t.path == file)?)))
                .unwrap();
            assert_eq!(
                app.playlists[list].tracks[at].measured,
                ReplayGain::default()
            );
            // Another row is current, so that the entry is the next track.
            let other = root.join("other.opus");
            app.playlists[list]
                .tracks
                .insert(at, Track::from_path(other.clone()));
            app.playlists[list].set_current(at);
            app.playing_list = list;
            app.now = Some(crate::audio::decoder::TrackInfo {
                path: other,
                sample_rate: Some(48_000),
                channels: Some(2),
                duration: None,
                kbps: None,
                codec: String::new(),
            });
            while ports.commands.try_recv().is_ok() {}

            if owed {
                let (scan_tx, scan) = job::fake::<ScanEvent>();
                app.scan = Some(scan);
                finish_upserts(&mut app);
                scan_tx.send(ScanEvent::Error("boom".into())).unwrap();
                app.handle_scan_events();
                app.handle_download_events();
            }
            finish_upserts(&mut app);

            let entry = &app.playlists[list].tracks[at + 1];
            assert_eq!(entry.measured, measured, "{row}");
            let announced = ports
                .commands
                .try_iter()
                .filter_map(|c| match c {
                    Command::PrefetchNext(next) => Some(next.map(|(p, g, _)| (p, g))),
                    _ => None,
                })
                .last();
            assert_eq!(announced, Some(Some((file.clone(), measured))), "{row}");
        }
    }

    /// An App that owes a reload and has `next` pending: a scan dropped the first
    /// upsert's reload, then failed. The upsert of `next` is started.
    fn app_owing_with_pending(root: &Path, next: Track) -> App {
        let mut app = app_with_upsert(root, &root.join("in.opus"));
        let (scan_tx, scan) = job::fake::<ScanEvent>();
        app.scan = Some(scan);
        finish_upserts(&mut app);
        let path = next.path.clone();
        send(
            &mut app,
            0,
            DownloadEvent::File {
                path,
                track: Some(next),
            },
        );
        scan_tx.send(ScanEvent::Error("boom".into())).unwrap();
        app.handle_scan_events();
        app.handle_download_events();
        assert_eq!(app.dl.upserts_started.len(), 1);
        assert_eq!(app.dl.upserts_started[0].tracks.len(), 1);
        app
    }

    #[test]
    fn pending_upsert_reload_pays_the_owed_one() {
        let root = crate::config::test_dir("dl-owed-pending");
        let next = track(root.join("next.opus").to_str().unwrap(), "next");
        let mut app = app_owing_with_pending(&root, next);

        finish_upserts(&mut app);
        assert_eq!(app.library.len(), 2);
        assert!(app.dl.upserts_started.is_empty(), "a redundant reload");
    }

    #[test]
    fn failed_pending_upsert_keeps_the_owed_reload() {
        let root = crate::config::test_dir("dl-owed-failed-pending");
        let next = track(root.join("next.opus").to_str().unwrap(), "bad");
        let mut app = app_owing_with_pending(&root, next);
        app.db.as_ref().unwrap().execute_batch(FAIL_BAD).unwrap();

        finish_upserts(&mut app);
        assert_eq!(app.dl.upserts_started.len(), 1);
        assert!(app.dl.upserts_started[0].tracks.is_empty());
        finish_upserts(&mut app);
        assert!(app.library.iter().any(|t| t.path == root.join("in.opus")));
    }

    #[test]
    fn lost_upsert_toasts_and_reloads_once() {
        let root = crate::config::test_dir("dl-lost-upsert");
        let mut app = app_with_upsert(&root, &root.join("in.opus"));
        let lost_toasts = |app: &App| {
            let toasts = app.ui.toasts.iter();
            toasts
                .filter(|(m, ..)| m == "Library update stopped unexpectedly")
                .count()
        };

        app.dl.upserts_started.clear();
        app.handle_download_events();
        assert_eq!(lost_toasts(&app), 1);
        assert_eq!(app.dl.upserts_started.len(), 1);
        assert!(app.dl.upserts_started[0].tracks.is_empty());

        app.dl.upserts_started.clear();
        app.handle_download_events();
        assert!(app.dl.upserts_started.is_empty(), "a lost reload looped");
    }

    #[test]
    fn file_event_track_is_used() {
        let dir = crate::config::test_dir("dl-event-track");
        let path = dir.join("x.opus");
        let mut app = app_abc(&dir, 0);
        app.start_download("https://e/x", false);
        let event = DownloadEvent::File {
            path: path.clone(),
            track: Some(track(path.to_str().unwrap(), "T")),
        };
        send(&mut app, 0, event);
        assert_eq!(app.playlists[0].tracks[0].title.as_deref(), Some("T"));
    }

    fn outside_notices(app: &App) -> usize {
        let toasts = app.ui.toasts.iter();
        toasts
            .filter(|(m, ..)| m.contains("outside the library folders"))
            .count()
    }

    #[test]
    fn outside_notice_once_per_job() {
        let root = crate::config::test_dir("dl-outside-root");
        let dest = crate::config::test_dir("dl-outside-dest");
        let mut app = app_with_root(&root, &dest);

        app.start_download("https://e/1", false);
        send(&mut app, 0, file_event(&dest.join("a.opus")));
        send(&mut app, 0, file_event(&dest.join("b.opus")));
        assert_eq!(outside_notices(&app), 1);

        send(&mut app, 0, DownloadEvent::Done { files: vec![] });
        app.start_download("https://e/2", false);
        send(&mut app, 1, file_event(&dest.join("c.opus")));
        assert_eq!(outside_notices(&app), 2);
    }

    fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let p = dir.join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    #[test]
    fn a_hung_tool_does_not_hold_up_the_others() {
        let dir = crate::config::test_dir("tool-probes");
        let tools = Tools {
            ytdlp: script(&dir, "yt-dlp", "sleep 3"),
            ffmpeg: script(&dir, "ffmpeg", "echo ffmpeg version 1"),
        };
        let (mut app, _ports) = App::for_test(Config::default(), None);
        app.dl.start_probes(tools, &app.ctx);
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            app.handle_download_events();
            let st = app.tool_status();
            if st.ffmpeg.is_some() && st.mpv.is_some() {
                assert_eq!(st.ytdlp, None);
                break;
            }
            assert!(Instant::now() < deadline, "held up: {st:?}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn exit_kills_a_running_probe() {
        let dir = crate::config::test_dir("tool-probe-exit");
        let pid_file = dir.join("sleep.pid");
        let tools = Tools {
            ytdlp: script(
                &dir,
                "yt-dlp",
                &format!("sleep 120 & echo $! > {}; wait", pid_file.display()),
            ),
            ffmpeg: script(&dir, "ffmpeg", "echo ffmpeg version 1"),
        };
        let (mut app, _ports) = App::for_test(Config::default(), None);
        // Far above the wait of `assert_dies`: only the exit ends this probe in time.
        app.dl.probe_limit = Some(Duration::from_secs(3600));
        app.dl.start_probes(tools, &app.ctx);
        // Only a hang reaches this.
        let deadline = Instant::now() + Duration::from_secs(30);
        while !std::fs::read_to_string(&pid_file).is_ok_and(|s| s.ends_with('\n')) {
            assert!(Instant::now() < deadline, "the probe did not start");
            std::thread::sleep(Duration::from_millis(10));
        }

        eframe::App::on_exit(&mut app, None);

        download::assert_dies(&pid_file);
    }

    #[test]
    fn probes_start_once() {
        let (mut app, _ports) = App::for_test(Config::default(), None);
        let (ytdlp, job) = job::fake();
        app.dl.probes.push((Tool::Ytdlp, job));
        let (ffmpeg, job) = job::fake();
        app.dl.probes.push((Tool::Ffmpeg, job));
        app.dl.tools = Some(ToolStatus::default());

        app.tool_status();
        app.tool_status();
        assert_eq!(app.dl.probes.len(), 2);

        drop(ytdlp);
        app.handle_download_events();
        let st = app.tool_status();
        assert_eq!(st.ytdlp, Some(Err("probe stopped".into())));
        assert_eq!(st.ffmpeg, None);
        assert_eq!(app.dl.probes.len(), 1);

        ffmpeg.send(Probed(Tool::Ffmpeg, Ok("7".into()))).unwrap();
        app.handle_download_events();
        assert_eq!(app.tool_status().ffmpeg, Some(Ok("7".into())));
        assert!(app.dl.probes.is_empty());
    }

    #[test]
    fn downloads_follow_an_undone_delete() {
        let dir = crate::config::test_dir("dl-undone-delete");
        let file = |n: &str| dir.join(n);
        let names = ["A", "B", "C"];
        // Three rows aimed at `target`: one failed and retried, one running, one waiting.
        let three = |target: usize| {
            let mut app = app_abc(&dir, target);
            for url in ["https://e/1", "https://e/2", "https://e/3"] {
                app.start_download(url, false);
            }
            send(&mut app, 0, DownloadEvent::Failed("x".into()));
            app
        };
        // The files of the running, then the waiting, then the retried row.
        let finish = |app: &mut App| {
            for (k, name) in [(1, "running"), (2, "waiting"), (3, "retried")] {
                if k == 3 {
                    app.retry_download(1);
                }
                send(app, k, file_event(&file(name)));
                send(app, k, DownloadEvent::Done { files: vec![] });
            }
        };
        let all = [file("running"), file("waiting"), file("retried")];

        // Another list: the files land there before and after the undo.
        for deleted in 0..3 {
            for target in (0..3).filter(|&t| t != deleted) {
                let case = format!("deleted {deleted}, target {target}");
                let mut app = three(target);
                app.delete_playlist(deleted);
                send(&mut app, 1, file_event(&file("early")));
                app.undo_removal();
                finish(&mut app);
                let mut want = vec![file("early")];
                want.extend(all.clone());
                assert_eq!(paths_in(&app, names[target]), want, "{case}");
                for other in names.iter().filter(|&&n| n != names[target]) {
                    assert!(paths_in(&app, other).is_empty(), "{case}: {other}");
                }
                assert_eq!(gone_notices(&app), 0, "{case}");
            }
        }

        // The deleted list, first file after the undo: the list then shown.
        for deleted in 0..3 {
            let case = format!("deleted {deleted}, files after the undo");
            let mut app = three(deleted);
            app.delete_playlist(deleted);
            app.undo_removal();
            let shown = (deleted + 1) % 3;
            app.active = shown;
            finish(&mut app);
            assert_eq!(paths_in(&app, names[shown]), all, "{case}");
            assert!(paths_in(&app, names[deleted]).is_empty(), "{case}");
            assert_eq!(gone_notices(&app), 3, "{case}");
        }

        // First file before the undo: the shown list, and the row stays on it.
        for (deleted, gone) in names.iter().enumerate() {
            for shown in 0..2 {
                let case = format!("deleted {deleted}, shown {shown} at the first file");
                let mut app = three(deleted);
                app.delete_playlist(deleted);
                app.active = shown;
                let name = app.playlists[shown].name.clone();
                send(&mut app, 1, file_event(&file("early")));
                app.undo_removal();
                send(&mut app, 1, file_event(&file("late")));
                let want = [file("early"), file("late")];
                assert_eq!(paths_in(&app, &name), want, "{case}");
                assert!(paths_in(&app, gone).is_empty(), "{case}");
                assert_eq!(gone_notices(&app), 1, "{case}");
            }
        }
    }

    #[test]
    fn key_check_clear_keeps_the_queue() {
        // The starts after the running one, as id and request, and the files of each list.
        let run = |clear: bool, undo: bool| {
            let dir = crate::config::test_dir(&format!("dl-key-queue-{clear}-{undo}"));
            let file = |id: u64| dir.join(format!("{id}.opus"));
            let mut app = app_abc(&dir, 0);
            for (list, n) in [(0, 1), (0, 2), (0, 3), (1, 4), (1, 5), (2, 6)] {
                app.active = list;
                app.start_download(&format!("https://e/{n}"), false);
            }
            app.cancel_download(3);
            send(&mut app, 0, file_event(&file(1)));
            send(&mut app, 0, done());
            send(&mut app, 1, DownloadEvent::Failed("x".into()));
            if clear {
                app.clear_downloads();
                let rows: Vec<u64> = app.downloads().iter().map(|r| r.id).collect();
                assert_eq!(rows, [4, 5, 6]);
                let mut ids: Vec<u64> = app.dl.queue.requests.keys().copied().collect();
                ids.sort_unstable();
                assert_eq!(ids, [4, 5, 6]);
                let mut ids: Vec<u64> = app.dl.queue.targets.keys().copied().collect();
                ids.sort_unstable();
                assert_eq!(ids, [4, 5, 6]);
            }
            app.active = 1;
            app.start_download("https://e/7", false);
            app.cancel_download(5);
            app.retry_download(5);
            app.delete_playlist(0);
            if undo {
                app.undo_removal();
            }

            // The third start is the one that runs since before the clear.
            let mut starts = Vec::new();
            let mut k = 2;
            while k < app.dl.started.len() {
                let id = app.dl.started[k].id;
                let mut req = app.dl.started[k].req.clone();
                req.dest = req.dest.strip_prefix(&dir).unwrap().to_path_buf();
                starts.push((id, req));
                send(&mut app, k, file_event(&file(id)));
                send(&mut app, k, done());
                k += 1;
            }
            let lists: Vec<(String, Vec<PathBuf>)> = app
                .playlists
                .iter()
                .map(|p| {
                    let paths = paths_in(&app, &p.name);
                    let strip = |f: &PathBuf| f.strip_prefix(&dir).unwrap().to_path_buf();
                    (p.name.clone(), paths.iter().map(strip).collect())
                })
                .collect();
            (starts, lists)
        };
        let list = |name: &str, ids: &[u64]| {
            let files = ids.iter().map(|id| PathBuf::from(format!("{id}.opus")));
            (name.to_string(), files.collect::<Vec<_>>())
        };

        for undo in [false, true] {
            let (starts, lists) = run(false, undo);
            assert_eq!(
                run(true, undo),
                (starts.clone(), lists.clone()),
                "undo {undo}"
            );
            let ids: Vec<u64> = starts.iter().map(|(id, _)| *id).collect();
            assert_eq!(ids, [4, 6, 7, 5], "undo {undo}");
            let mut want = vec![list("B", &[4, 7, 5]), list("C", &[6])];
            if undo {
                want.insert(0, list("A", &[1]));
            }
            assert_eq!(lists, want, "undo {undo}");
        }
    }

    #[test]
    fn key_check_clear_touches_no_file() {
        let dir = crate::config::test_dir("dl-key-files");
        let file = dir.join("in.opus");
        let mut app = app_with_root(&dir, &dir);
        let (_scan_tx, scan) = job::fake::<ScanEvent>();
        app.scan = Some(scan);
        app.start_download("https://e/1", false);
        app.start_download("https://e/2", false);
        send(&mut app, 0, read_event(&file));
        send(&mut app, 0, done());
        send(&mut app, 1, DownloadEvent::Failed("x".into()));

        let kept = |app: &App| {
            let toasts = app.ui.toasts.iter();
            (
                app.playlists[app.active].tracks.clone(),
                app.dl.pending.clone(),
                toasts.map(|(m, _, s)| (m.clone(), *s)).collect::<Vec<_>>(),
                std::fs::read(&file).unwrap(),
            )
        };
        let before = kept(&app);
        assert_eq!((before.0.len(), before.1.len()), (1, 1));
        assert!(!before.2.is_empty());
        app.clear_downloads();
        assert_eq!(kept(&app), before);
        assert!(app.downloads().is_empty());

        app.scan = None;
        app.handle_download_events();
        finish_upserts(&mut app);
        assert!(app.library.iter().any(|t| t.path == file));
    }

    #[test]
    fn key_check_clear_before_the_end_is_handled() {
        let dir = crate::config::test_dir("dl-key-late-end");
        let ids = |app: &App| -> Vec<u64> { app.downloads().iter().map(|r| r.id).collect() };
        for (end, state) in [
            (done(), DownloadState::Done),
            (
                DownloadEvent::Failed("x".into()),
                DownloadState::Failed("x".into()),
            ),
            (DownloadEvent::Cancelled, DownloadState::Cancelled),
        ] {
            let mut app = app_abc(&dir, 0);
            app.start_download("https://e/1", false);
            app.start_download("https://e/2", false);
            app.dl.started[0].tx.send(end).unwrap();
            app.clear_downloads();
            assert_eq!(ids(&app), [1, 2], "{state:?}");

            app.handle_download_events();
            assert_eq!(app.downloads()[0].state, state);
            let second = &app.downloads()[1].state;
            assert_eq!(*second, DownloadState::running_empty(), "{state:?}");
            assert_eq!(app.dl.started.len(), 2, "{state:?}");
            app.clear_downloads();
            assert_eq!(ids(&app), [2], "{state:?}");

            send(&mut app, 1, done());
            for _ in 0..2 {
                app.clear_downloads();
                assert!(app.downloads().is_empty(), "{state:?}");
            }

            app.start_download("https://e/3", false);
            assert_eq!(ids(&app), [3], "{state:?}");
            assert_eq!(app.dl.started.len(), 3, "{state:?}");
            assert_eq!(app.dl.started[2].id, 3, "{state:?}");
        }
    }
}
