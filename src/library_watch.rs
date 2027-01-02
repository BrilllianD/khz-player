//! Watches the library folders and hands over what changed in them.
//!
//! One thread owns the watcher and makes every file system call; the owner only drains a channel.
//! The folders are walked here and each is watched on its own: a recursive watch of `notify` ends
//! at the first unreadable folder and follows a link to a folder above.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ffi::OsString;
use std::io;
use std::ops::Bound;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, select, unbounded};
use notify::event::{CreateKind, ModifyKind, RemoveKind, RenameMode};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use walkdir::WalkDir;

use crate::library::scanner::{
    Changes, Left, can_leave, folders_above, leads_above, missing, under_root,
};
use crate::library::tags;

/// File systems that report no change made by another computer.
const NETWORK: &[&str] = &[
    "nfs",
    "nfs4",
    "cifs",
    "smb3",
    "9p",
    "fuse.sshfs",
    "fuse.rclone",
    "fuse.davfs2",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchEvent {
    /// The first arming ended, whatever its result.
    Ready,
    /// Audio files and folders that are new, changed or gone.
    Changed(Changes),
    /// Events were lost, so anything may have changed.
    Overflow,
    Limited(Limit),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Limit {
    /// The system allows no more watches, or no watcher at all.
    Inotify,
    /// This root is on a network file system.
    NoEvents(PathBuf),
}

pub struct LibraryWatcher {
    pub events: Receiver<WatchEvent>,
    roots: Sender<Vec<PathBuf>>,
    _alive: Arc<()>,
}

impl LibraryWatcher {
    /// Replaces the watched folders; never blocks.
    pub fn set_roots(&self, roots: Vec<PathBuf>) {
        let _ = self.roots.send(roots);
    }
}

/// Starts the watcher thread; `None` when there is no thread.
pub fn start(roots: Vec<PathBuf>, repaint: egui::Context) -> Option<LibraryWatcher> {
    start_with(roots, repaint, Times::default(), mount_table)
}

/// A watcher with short times, for tests.
#[cfg(test)]
pub(crate) fn start_fast(roots: Vec<PathBuf>) -> LibraryWatcher {
    let times = Times {
        quiet: Duration::from_millis(100),
        latest: Duration::from_secs(2),
        tick: Duration::from_millis(200),
    };
    start_with(roots, egui::Context::default(), times, mount_table).expect("watcher thread")
}

/// A watcher without a thread: the test sends the events and reads the new roots.
#[cfg(test)]
pub(crate) fn fake() -> (LibraryWatcher, Sender<WatchEvent>, Receiver<Vec<PathBuf>>) {
    let (event_tx, events) = unbounded();
    let (roots, roots_rx) = unbounded();
    let watcher = LibraryWatcher {
        events,
        roots,
        _alive: Arc::new(()),
    };
    (watcher, event_tx, roots_rx)
}

fn mount_table() -> io::Result<Vec<u8>> {
    std::fs::read("/proc/self/mountinfo")
}

fn start_with(
    roots: Vec<PathBuf>,
    repaint: egui::Context,
    times: Times,
    mounts: impl FnMut() -> io::Result<Vec<u8>> + Send + 'static,
) -> Option<LibraryWatcher> {
    let (event_tx, events) = unbounded();
    let (roots_tx, roots_rx) = unbounded();
    let alive = Arc::new(());
    let weak = Arc::downgrade(&alive);
    std::thread::Builder::new()
        .name("library-watch".into())
        .spawn(move || {
            let send = |list: Vec<WatchEvent>| {
                list.into_iter().all(|ev| {
                    let sent = event_tx.send(ev).is_ok();
                    repaint.request_repaint();
                    sent
                })
            };
            run(roots, &roots_rx, send, weak, times, mounts);
        })
        .map_err(|e| tracing::warn!("library watcher: {e}"))
        .ok()?;
    Some(LibraryWatcher {
        events,
        roots: roots_tx,
        _alive: alive,
    })
}

/// The body of the thread; ends when the owner drops the watcher.
fn run(
    roots: Vec<PathBuf>,
    new_roots: &Receiver<Vec<PathBuf>>,
    send: impl Fn(Vec<WatchEvent>) -> bool,
    alive: Weak<()>,
    times: Times,
    mounts: impl FnMut() -> io::Result<Vec<u8>>,
) {
    let (raw_tx, raw_rx) = unbounded::<notify::Result<Event>>();
    let watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
        // Reading a file or folder, ours included, is no change.
        if !res.as_ref().is_ok_and(|ev| ev.kind.is_access()) {
            let _ = raw_tx.send(res);
        }
    });
    let watcher = match watcher {
        Ok(watcher) => watcher,
        Err(e) => {
            tracing::warn!("library watcher: {e}");
            send(vec![WatchEvent::Limited(Limit::Inotify), WatchEvent::Ready]);
            return;
        }
    };
    let mut state = State::new(watcher, alive, times, mounts);
    state.start(roots);
    let mut tick = Instant::now() + times.tick;
    while send(state.take_out()) {
        let wake = state
            .folders
            .pending
            .due()
            .map_or(tick, |due| due.min(tick));
        select! {
            recv(raw_rx) -> res => match res {
                Ok(res) => state.on_raw(res, Instant::now()),
                Err(_) => return,
            },
            recv(new_roots) -> roots => match roots {
                Ok(roots) => state.set_roots(roots),
                Err(_) => return,
            },
            default(wake.saturating_duration_since(Instant::now())) => {}
        }
        // Checked after every wake-up: a stream of events must not put them off.
        let now = Instant::now();
        if now >= tick {
            state.tick(now);
            tick = now + times.tick;
        }
        if state.folders.pending.due().is_some_and(|due| now >= due) {
            state.hand_over(now);
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Times {
    /// A hand-over comes after this long without a new change.
    quiet: Duration,
    /// And at the latest this long after the first one.
    latest: Duration,
    /// How often mounts and missing roots are looked at.
    tick: Duration,
}

impl Default for Times {
    fn default() -> Self {
        Self {
            quiet: Duration::from_secs(2),
            latest: Duration::from_secs(60),
            tick: Duration::from_secs(5),
        }
    }
}

/// A change that waits.
struct Waiting {
    /// When the path changed last.
    at: Instant,
    /// Nothing was there when it changed last.
    gone: bool,
}

/// Changes that wait to be handed over.
struct Pending {
    paths: BTreeMap<PathBuf, Waiting>,
    /// Those of `paths` that were seen leaving.
    left: Left,
    /// What was found on disk since the last hand-over. It outlives its path in `paths`, as the
    /// drive may be gone by then.
    found: BTreeSet<PathBuf>,
    first: Option<Instant>,
    newest: Option<Instant>,
    overflow: bool,
    times: Times,
}

impl Pending {
    fn new(times: Times) -> Self {
        Self {
            paths: BTreeMap::new(),
            left: Left::default(),
            found: BTreeSet::new(),
            first: None,
            newest: None,
            overflow: false,
            times,
        }
    }

    /// A change at `path`, which is on disk.
    fn note(&mut self, path: PathBuf, now: Instant) {
        self.note_found(&path, now);
        self.insert(path, now, false);
    }

    /// Something was at `path` after all that was noted before.
    fn note_found(&mut self, path: &Path, now: Instant) {
        self.left.found(path);
        self.found.insert(path.to_path_buf());
        self.first.get_or_insert(now);
        self.newest.get_or_insert(now);
    }

    /// Nothing is at `path` any more; `left` when it was seen leaving.
    fn note_missing(&mut self, path: PathBuf, now: Instant, left: bool) {
        if left {
            self.left.add(path.clone());
        }
        self.insert(path, now, true);
    }

    fn insert(&mut self, path: PathBuf, now: Instant, gone: bool) {
        self.paths.insert(path, Waiting { at: now, gone });
        self.first.get_or_insert(now);
        self.newest = Some(now);
    }

    fn overflowed(&mut self, now: Instant) {
        self.overflow = true;
        self.first.get_or_insert(now);
        self.newest = Some(now);
    }

    /// Drops the changes of which `keep` is false, not what was found.
    fn retain(&mut self, mut keep: impl FnMut(&Path) -> bool) {
        self.paths.retain(|path, _| keep(path));
        self.left.retain(|path| self.paths.contains_key(path));
        if self.paths.is_empty() && self.found.is_empty() && !self.overflow {
            self.first = None;
            self.newest = None;
        }
    }

    /// Looks for what is there, reported or not. A path that is back frees what left, as a
    /// report of it would; one that never went frees nothing.
    fn check_left(&mut self) {
        for (path, waiting) in &mut self.paths {
            if (waiting.gone || !self.found.contains(path)) && !missing(path) {
                if std::mem::take(&mut waiting.gone) {
                    self.left.found(path);
                }
                self.found.insert(path.clone());
            }
        }
    }

    fn due(&self) -> Option<Instant> {
        Some((self.newest? + self.times.quiet).min(self.first? + self.times.latest))
    }

    /// What is due at `now`.
    fn take(&mut self, now: Instant) -> Option<WatchEvent> {
        if now < self.due()? {
            return None;
        }
        let quiet = self.times.quiet;
        let fresh = |at: Instant| now.saturating_duration_since(at) < quiet;
        // Forced by the latest time: what is still changing, itself or below, waits.
        let held: BTreeSet<PathBuf> = if self.newest.is_some_and(fresh) {
            self.paths
                .keys()
                .filter(|path| {
                    self.paths
                        .range::<PathBuf, _>(*path..)
                        .take_while(|(below, _)| below.starts_with(path))
                        .any(|(_, waiting)| fresh(waiting.at))
                })
                .cloned()
                .collect()
        } else {
            BTreeSet::new()
        };
        let mut changes = Changes {
            // Also of a path that is held: an older request must know at once.
            found: std::mem::take(&mut self.found).into_iter().collect(),
            ..Changes::default()
        };
        for path in self.paths.keys() {
            if held.contains(path) {
                continue;
            }
            changes.paths.push(path.clone());
            if self.left.contains(path) {
                changes.left.push(path.clone());
            }
        }
        // Sorted, so what lies under a kept path follows it. What left stays whole: a folder that
        // left takes no rows of a root inside it along, a file of that root does.
        changes.paths.dedup_by(|next, kept| next.starts_with(kept));
        self.paths.retain(|path, _| held.contains(path));
        self.left.retain(|path| held.contains(path));
        self.first = (!held.is_empty()).then_some(now);
        if std::mem::take(&mut self.overflow) {
            Some(WatchEvent::Overflow)
        } else {
            (!changes.paths.is_empty() || !changes.found.is_empty())
                .then_some(WatchEvent::Changed(changes))
        }
    }
}

/// The calls of the watcher, so that tests can record them.
trait Watches {
    fn watch(&mut self, path: &Path) -> notify::Result<()>;
    fn unwatch(&mut self, path: &Path) -> notify::Result<()>;
}

impl Watches for RecommendedWatcher {
    fn watch(&mut self, path: &Path) -> notify::Result<()> {
        Watcher::watch(self, path, RecursiveMode::NonRecursive)
    }

    fn unwatch(&mut self, path: &Path) -> notify::Result<()> {
        Watcher::unwatch(self, path)
    }
}

/// The watched folders and what their events mean.
struct Folders<W: Watches> {
    watches: W,
    roots: Vec<PathBuf>,
    /// Each watched folder with its device and inode.
    armed: BTreeMap<PathBuf, (u64, u64)>,
    /// Paths where a link to a folder was seen last, also when it led nowhere.
    linked: BTreeSet<PathBuf>,
    /// Gone when the owner dropped the watcher.
    alive: Weak<()>,
    /// The system limit was reached.
    out_of_watches: bool,
    pending: Pending,
}

impl<W: Watches> Folders<W> {
    fn above(&self, path: &Path) -> Vec<PathBuf> {
        under_root(&self.roots, path).map_or_else(Vec::new, |(_, root)| folders_above(path, root))
    }

    /// Whether the folder at `path` is one to watch: not a link to a folder above it.
    fn follows(&self, path: &Path) -> bool {
        !(path.is_symlink() && leads_above(path, &self.above(path)))
    }

    /// Remembers whether a link to a folder is at `path`; when nothing is there, the last answer
    /// stays.
    fn note_link(&mut self, path: &Path) {
        let Ok(entry) = std::fs::symlink_metadata(path) else {
            return;
        };
        // A link that leads nowhere is taken for one to a folder unless its name is a file's.
        if entry.is_symlink()
            && std::fs::metadata(path).map_or(!tags::is_audio(path), |m| m.is_dir())
        {
            self.linked.insert(path.to_path_buf());
        } else {
            self.linked.remove(path);
        }
    }

    /// Watches `top` and the folders under it, each before the walk reads it.
    fn arm(&mut self, top: &Path) {
        let above = self.above(top);
        let mut walk = WalkDir::new(top)
            .follow_links(true)
            .into_iter()
            .filter_entry(|e| {
                e.file_type().is_dir() && !(e.path_is_symlink() && leads_above(e.path(), &above))
            });
        while self.alive.strong_count() > 0 {
            let entry = match walk.next() {
                Some(Ok(entry)) => entry,
                Some(Err(e)) => {
                    tracing::debug!("library watch: {e}");
                    if let Some(path) = e.path() {
                        self.note_link(path);
                    }
                    continue;
                }
                None => break,
            };
            self.note_link(entry.path());
            match self.watches.watch(entry.path()) {
                Ok(()) => {
                    if let Ok(m) = entry.metadata() {
                        self.armed.insert(entry.into_path(), (m.dev(), m.ino()));
                    }
                }
                Err(e) => {
                    if self.refused(entry.path(), &e) {
                        break;
                    }
                }
            }
        }
    }

    /// Records a watch that failed; `true` at the system limit.
    fn refused(&mut self, path: &Path, e: &notify::Error) -> bool {
        let limit = matches!(e.kind, notify::ErrorKind::MaxFilesWatch);
        if !limit {
            tracing::debug!("library watch: {}: {e}", path.display());
        } else if !std::mem::replace(&mut self.out_of_watches, true) {
            // Once: every tick tries a root that is not watched.
            tracing::warn!("library watch: {e}");
        }
        limit
    }

    /// Stops watching the folders of `gone`. Two paths of one folder share its watch, so the
    /// paths that stay are watched again.
    fn drop_folders(&mut self, gone: Vec<PathBuf>) {
        if gone.is_empty() {
            return;
        }
        let mut shared = HashSet::new();
        for path in gone {
            // An error: the watcher dropped it already, or stopped half way.
            let _ = self.watches.unwatch(&path);
            shared.extend(self.armed.remove(&path));
        }
        let mut failed = Vec::new();
        for (path, id) in &self.armed {
            if shared.contains(id)
                && let Err(e) = self.watches.watch(path)
            {
                failed.push((path.clone(), e));
            }
        }
        for (path, e) in failed {
            self.armed.remove(&path);
            self.refused(&path, &e);
        }
    }

    /// Stops watching everything at and under `path`.
    fn forget(&mut self, path: &Path) {
        let gone = self
            .armed
            .range::<Path, _>((Bound::Included(path), Bound::Unbounded))
            .take_while(|(below, _)| below.starts_with(path))
            .map(|(below, _)| below.clone())
            .collect();
        self.drop_folders(gone);
    }

    /// Judges an event by what is on disk now, not by its kind alone.
    fn on_event(&mut self, ev: &Event, now: Instant) {
        if ev.need_rescan() {
            self.pending.overflowed(now);
            return;
        }
        match ev.kind {
            // A rename within the watched folders: its two halves came before.
            EventKind::Access(_) | EventKind::Modify(ModifyKind::Name(RenameMode::Both)) => {}
            kind => {
                for path in &ev.paths {
                    // Queued before its root left the list: it must arm nothing.
                    if !self.roots.iter().any(|root| path.starts_with(root)) {
                        continue;
                    }
                    match kind {
                        EventKind::Modify(ModifyKind::Data(_)) => self.modified(path, false, now),
                        EventKind::Modify(ModifyKind::Metadata(_)) => {
                            self.modified(path, true, now);
                        }
                        _ => self.moved(path, kind, now),
                    }
                }
            }
        }
    }

    fn modified(&mut self, path: &Path, metadata: bool, now: Instant) {
        let Ok(m) = std::fs::metadata(path) else {
            return;
        };
        if m.is_file() && tags::is_audio(path) {
            self.pending.note(path.to_path_buf(), now);
        } else if metadata && m.is_dir() && !self.armed.contains_key(path) && self.follows(path) {
            // It became readable.
            self.arm(path);
            self.pending.note(path.to_path_buf(), now);
        }
    }

    /// Something was created, removed or renamed at `path`.
    fn moved(&mut self, path: &Path, kind: EventKind, now: Instant) {
        let from = matches!(kind, EventKind::Modify(ModifyKind::Name(RenameMode::From)));
        let was_armed = self.armed.contains_key(path);
        if from || matches!(kind, EventKind::Remove(_)) {
            self.forget(path);
        }
        self.note_link(path);
        let changed = match std::fs::metadata(path) {
            Ok(m) if m.is_dir() => {
                let follows = self.follows(path);
                if follows {
                    self.arm(path);
                }
                follows
            }
            Ok(m) => m.is_file() && tags::is_audio(path),
            Err(_) => {
                was_armed
                    || tags::is_audio(path)
                    || from
                    || kind == EventKind::Remove(RemoveKind::Folder)
            }
        };
        let gone = missing(path);
        // It was there when this was reported, whatever happened since. What cannot be music,
        // such as a temporary file, tells nothing.
        let came = matches!(
            kind,
            EventKind::Create(CreateKind::Folder)
                | EventKind::Modify(ModifyKind::Name(RenameMode::To))
        ) || changed && matches!(kind, EventKind::Create(_));
        if gone && came {
            self.pending.note_found(path, now);
        }
        if !changed {
            return;
        }
        if gone {
            // Not `Remove(Folder)`: the folder of a drive is removed after the drive went. Not a
            // link to a folder: what it led to may only be away.
            let leaves = from || kind == EventKind::Remove(RemoveKind::File);
            let left =
                leaves && !self.linked.contains(path) && can_leave(&self.roots, path).is_some();
            self.pending.note_missing(path.to_path_buf(), now, left);
        } else {
            self.pending.note(path.to_path_buf(), now);
        }
    }
}

/// One line of the mount table.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Mount {
    id: String,
    device: String,
    point: PathBuf,
    kind: String,
}

fn parse_mounts(table: &[u8]) -> Vec<Mount> {
    table
        .split(|&byte| byte == b'\n')
        .filter_map(|line| {
            // id parent major:minor root point options [optional...] - type source options
            let dash = line.windows(3).position(|at| at == b" - ")?;
            let mut head = line[..dash].split(|&byte| byte == b' ');
            let text = |field: &[u8]| String::from_utf8_lossy(field).into_owned();
            let id = text(head.next()?);
            let device = text(head.nth(1)?);
            let point = unescape(head.nth(1)?);
            let kind = text(line[dash + 3..].split(|&byte| byte == b' ').next()?);
            Some(Mount {
                id,
                device,
                point,
                kind,
            })
        })
        .collect()
}

/// A path of the mount table, where space, tab, newline and backslash are written as `\ooo`.
fn unescape(field: &[u8]) -> PathBuf {
    let mut bytes = Vec::with_capacity(field.len());
    let mut rest = field;
    while let Some((&byte, tail)) = rest.split_first() {
        let octal = (byte == b'\\')
            .then(|| tail.get(..3))
            .flatten()
            .and_then(|digits| std::str::from_utf8(digits).ok())
            .and_then(|digits| u8::from_str_radix(digits, 8).ok());
        match octal {
            Some(value) => {
                bytes.push(value);
                rest = &tail[3..];
            }
            None => {
                bytes.push(byte);
                rest = tail;
            }
        }
    }
    PathBuf::from(OsString::from_vec(bytes))
}

/// Everything the thread knows.
struct State<W: Watches, M> {
    folders: Folders<W>,
    mounts: M,
    /// The mount table as last read; `None` before the first read that worked.
    table: Option<Vec<Mount>>,
    /// The last known canonical path of each root.
    real: BTreeMap<PathBuf, PathBuf>,
    /// Mount points that went away, as the mount table writes them.
    away: BTreeSet<PathBuf>,
    /// Where each root that is a link pointed when it was armed.
    links: BTreeMap<PathBuf, PathBuf>,
    told_limit: bool,
    told_network: BTreeSet<PathBuf>,
    out: Vec<WatchEvent>,
}

impl<W: Watches, M: FnMut() -> io::Result<Vec<u8>>> State<W, M> {
    fn new(watches: W, alive: Weak<()>, times: Times, mounts: M) -> Self {
        Self {
            folders: Folders {
                watches,
                roots: Vec::new(),
                armed: BTreeMap::new(),
                linked: BTreeSet::new(),
                alive,
                out_of_watches: false,
                pending: Pending::new(times),
            },
            mounts,
            table: None,
            real: BTreeMap::new(),
            away: BTreeSet::new(),
            links: BTreeMap::new(),
            told_limit: false,
            told_network: BTreeSet::new(),
            out: Vec::new(),
        }
    }

    /// The events to send now.
    fn take_out(&mut self) -> Vec<WatchEvent> {
        if self.folders.out_of_watches && !self.told_limit {
            self.told_limit = true;
            self.out.insert(0, WatchEvent::Limited(Limit::Inotify));
        }
        std::mem::take(&mut self.out)
    }

    fn start(&mut self, roots: Vec<PathBuf>) {
        self.table = self.read_table();
        self.folders.roots = roots.clone();
        for root in &roots {
            self.arm_root(root);
        }
        self.out.push(WatchEvent::Ready);
    }

    fn read_table(&mut self) -> Option<Vec<Mount>> {
        (self.mounts)()
            .map_err(|e| tracing::debug!("library watch: mount table: {e}"))
            .ok()
            .map(|table| parse_mounts(&table))
    }

    fn arm_root(&mut self, root: &Path) {
        // Before arming, so that a change meanwhile is seen at the next tick.
        match std::fs::read_link(root) {
            Ok(target) => self.links.insert(root.to_path_buf(), target),
            Err(_) => self.links.remove(root),
        };
        self.folders.arm(root);
        let Ok(real) = std::fs::canonicalize(root) else {
            return;
        };
        // The last of the longest mount points is the one in effect.
        let network = self
            .table
            .iter()
            .flatten()
            .filter(|mount| real.starts_with(&mount.point))
            .max_by_key(|mount| mount.point.components().count())
            .is_some_and(|mount| NETWORK.contains(&mount.kind.as_str()));
        self.real.insert(root.to_path_buf(), real);
        if network && self.told_network.insert(root.to_path_buf()) {
            let limit = Limit::NoEvents(root.to_path_buf());
            self.out.push(WatchEvent::Limited(limit));
        }
    }

    /// Replaces the roots; only the difference is armed, and nothing is noted.
    fn set_roots(&mut self, roots: Vec<PathBuf>) {
        let under = |path: &Path| roots.iter().any(|root| path.starts_with(root));
        let gone = self
            .folders
            .armed
            .keys()
            .filter(|path| !under(path))
            .cloned()
            .collect();
        self.folders.drop_folders(gone);
        self.folders.pending.found.retain(|path| under(path));
        self.folders.pending.retain(under);
        self.folders.linked.retain(|path| under(path));
        self.real.retain(|root, _| roots.contains(root));
        self.links.retain(|root, _| roots.contains(root));
        let old = std::mem::replace(&mut self.folders.roots, roots.clone());
        for root in roots.iter().filter(|root| !old.contains(root)) {
            self.arm_root(root);
        }
    }

    fn on_raw(&mut self, res: notify::Result<Event>, now: Instant) {
        match res {
            Ok(ev) => self.folders.on_event(&ev, now),
            Err(e) => {
                tracing::warn!("library watch: {e}");
                if matches!(e.kind, notify::ErrorKind::MaxFilesWatch) {
                    self.folders.out_of_watches = true;
                }
            }
        }
    }

    /// Arms and notes what a changed mount covers or uncovers.
    fn check_mounts(&mut self, now: Instant) {
        let Some(new) = self.read_table() else {
            return;
        };
        let Some(old) = self.table.replace(new.clone()) else {
            return;
        };
        let gone = old.iter().filter(|mount| !new.contains(mount));
        let came = new.iter().filter(|mount| !old.contains(mount));
        let changed: Vec<(&Mount, bool)> = gone
            .map(|mount| (mount, true))
            .chain(came.map(|mount| (mount, false)))
            .collect();
        if changed.is_empty() {
            return;
        }
        for &(mount, went) in &changed {
            if !went {
                self.away.remove(&mount.point);
            } else if !new.iter().any(|other| other.point == mount.point) {
                self.away.insert(mount.point.clone());
            }
        }
        for root in self.folders.roots.clone() {
            let before = self.real.get(&root).unwrap_or(&root).clone();
            let after = std::fs::canonicalize(&root).unwrap_or_else(|_| before.clone());
            let mut whole = false;
            let mut inside = BTreeSet::new();
            for &(mount, _) in &changed {
                if before.starts_with(&mount.point) || after.starts_with(&mount.point) {
                    whole = true;
                    continue;
                }
                let Ok(rest) = mount
                    .point
                    .strip_prefix(&before)
                    .or_else(|_| mount.point.strip_prefix(&after))
                else {
                    continue;
                };
                inside.insert(root.join(rest));
            }
            if whole {
                self.folders.forget(&root);
                self.arm_root(&root);
                // A root that went with its mount is not handed over.
                if root.is_dir() {
                    self.folders.pending.note(root.clone(), now);
                }
            }
            for path in inside {
                self.folders.forget(&path);
                self.folders.arm(&path);
                if missing(&path) {
                    self.folders.pending.note_missing(path, now, false);
                } else {
                    self.folders.pending.note(path, now);
                }
            }
        }
    }

    fn tick(&mut self, now: Instant) {
        self.check_mounts(now);
        for root in self.folders.roots.clone() {
            // Only a link is read, so that no tick touches a drive or a share.
            let moved = self
                .links
                .get(&root)
                .is_some_and(|target| std::fs::read_link(&root).ok().as_ref() != Some(target));
            if moved {
                self.folders.forget(&root);
            }
            if moved || !self.folders.armed.contains_key(&root) {
                self.arm_root(&root);
                if self.folders.armed.contains_key(&root) {
                    self.folders.pending.note(root, now);
                }
            }
        }
    }

    fn hand_over(&mut self, now: Instant) {
        // First: the folder of a mount that went may be among the changes.
        self.check_mounts(now);
        if self.folders.pending.due().is_none_or(|due| now < due) {
            return;
        }
        let away = &self.away;
        self.folders.pending.retain(|path| {
            if away.is_empty() || !missing(path) {
                return true;
            }
            let real = resolved(path);
            !away
                .iter()
                .any(|gone| real.starts_with(gone) || gone.starts_with(&real))
        });
        self.folders.pending.check_left();
        match self.folders.pending.take(now) {
            Some(WatchEvent::Overflow) => {
                // Created folders were lost too, and moved ones keep their watch.
                let armed = self.folders.armed.keys().cloned().collect();
                self.folders.drop_folders(armed);
                for root in self.folders.roots.clone() {
                    self.arm_root(&root);
                }
                self.out.push(WatchEvent::Overflow);
            }
            event => self.out.extend(event),
        }
    }
}

/// The canonical path of the nearest folder above `path` that exists, plus the rest.
fn resolved(path: &Path) -> PathBuf {
    path.ancestors()
        .skip(1)
        .find_map(|up| {
            let real = std::fs::canonicalize(up).ok()?;
            Some(real.join(path.strip_prefix(up).ok()?))
        })
        .unwrap_or_else(|| path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::BTreeSet;
    use std::fs;
    use std::io::ErrorKind;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::rc::Rc;

    use notify::event::{AccessKind, AccessMode, DataChange, Flag, MetadataKind};

    use super::*;
    use crate::config::test_dir;
    use crate::library::db;
    use crate::library::scanner::tests::{run_changes, run_roots, write_wav};

    const LIMIT: Duration = Duration::from_secs(10);

    fn ms(base: Instant, ms: u64) -> Instant {
        base + Duration::from_millis(ms)
    }

    fn changed(paths: &[&str]) -> Option<WatchEvent> {
        changed_left(paths, &[])
    }

    fn changed_left(paths: &[&str], left: &[&str]) -> Option<WatchEvent> {
        let list = |paths: &[&str]| paths.iter().map(PathBuf::from).collect();
        Some(WatchEvent::Changed(Changes {
            paths: list(paths),
            left: list(left),
            found: Vec::new(),
        }))
    }

    /// Takes what was found out of `event`; `None` when it told nothing else.
    fn split(event: WatchEvent) -> (Option<WatchEvent>, Vec<PathBuf>) {
        match event {
            WatchEvent::Changed(mut changes) => {
                let found = std::mem::take(&mut changes.found);
                let rest = changes != Changes::default();
                (rest.then_some(WatchEvent::Changed(changes)), found)
            }
            other => (Some(other), Vec::new()),
        }
    }

    /// What is due at `now`, without what was found.
    fn take(pending: &mut Pending, now: Instant) -> Option<WatchEvent> {
        split(pending.take(now)?).0
    }

    #[test]
    fn hand_over_times() {
        type Case<'a> = (
            &'a str,
            &'a [(u64, &'a str)],
            &'a [(u64, Option<WatchEvent>)],
        );
        let writes: Vec<(u64, &str)> = (0..=10).map(|s| (s * 1000, "/m/a.mp3")).collect();
        // A file that changes every second, and one that was finished early.
        let mut long: Vec<(u64, &str)> = (0..=70).map(|s| (s * 1000, "/m/long.mp3")).collect();
        long.insert(1, (500, "/m/done.mp3"));
        // A new folder whose files keep coming.
        let mut folder = long.clone();
        folder.insert(0, (0, "/m/new"));
        for (at, path) in &mut folder {
            if *path == "/m/long.mp3" {
                *path = if *at < 30_000 {
                    "/m/new/1.mp3"
                } else {
                    "/m/new/2.mp3"
                };
            }
        }
        let cases: &[Case] = &[
            (
                "quiet for 2 s",
                &[(0, "/m/a.mp3")],
                &[(1999, None), (2000, changed(&["/m/a.mp3"])), (99_000, None)],
            ),
            (
                "written for 10 s",
                &writes,
                &[(11_999, None), (12_000, changed(&["/m/a.mp3"]))],
            ),
            (
                "under a handed folder",
                &[(0, "/m/a"), (0, "/m/a/1.mp3"), (0, "/m/ab.mp3")],
                &[(2000, changed(&["/m/a", "/m/ab.mp3"]))],
            ),
            (
                "forced at 60 s, the file still written waits",
                &long,
                &[
                    (60_000, changed(&["/m/done.mp3"])),
                    (71_999, None),
                    (72_000, changed(&["/m/long.mp3"])),
                ],
            ),
            (
                "forced at 60 s, the folder still filled waits",
                &folder,
                &[
                    (60_000, changed(&["/m/done.mp3", "/m/new/1.mp3"])),
                    (72_000, changed(&["/m/new"])),
                ],
            ),
        ];
        for (name, notes, takes) in cases {
            let base = Instant::now();
            let mut pending = Pending::new(Times::default());
            let mut notes = notes.iter().peekable();
            for (at, expected) in *takes {
                while let Some((t, path)) = notes.next_if(|(t, _)| t <= at) {
                    pending.note(path.into(), ms(base, *t));
                }
                assert_eq!(
                    take(&mut pending, ms(base, *at)),
                    *expected,
                    "{name} at {at}"
                );
            }
        }
    }

    #[test]
    fn what_was_seen_leaving_goes_with_its_path() {
        let base = Instant::now();
        let at = |s: u64| ms(base, s * 1000);
        let mut pending = Pending::new(Times::default());
        // The list is cut to its top folders, what was seen leaving is not.
        for (path, left) in [
            ("/m/a", false),
            ("/m/a/1.mp3", true),
            ("/m/b", true),
            ("/m/b/2.mp3", true),
            ("/m/bc.mp3", true),
            ("/m/d.mp3", false),
        ] {
            pending.note_missing(path.into(), at(0), left);
        }
        assert_eq!(
            take(&mut pending, at(2)),
            changed_left(
                &["/m/a", "/m/b", "/m/bc.mp3", "/m/d.mp3"],
                &["/m/a/1.mp3", "/m/b", "/m/b/2.mp3", "/m/bc.mp3"]
            )
        );

        // Another report of a path that is missing takes nothing back, one that finds it does.
        pending.note_missing("/m/a.mp3".into(), at(10), true);
        pending.note_missing("/m/a.mp3".into(), at(10), false);
        pending.note_missing("/m/b.mp3".into(), at(10), true);
        pending.note("/m/b.mp3".into(), at(10));
        assert_eq!(
            take(&mut pending, at(12)),
            changed_left(&["/m/a.mp3", "/m/b.mp3"], &["/m/a.mp3"])
        );

        // Forced by the latest time: what left just now waits for the next one.
        pending.note_missing("/m/early.mp3".into(), at(20), true);
        for s in 21..79 {
            pending.note("/m/long.mp3".into(), at(s));
        }
        pending.note_missing("/m/late.mp3".into(), at(79), true);
        assert_eq!(
            take(&mut pending, at(80)),
            changed_left(&["/m/early.mp3", "/m/long.mp3"], &["/m/early.mp3"])
        );
        assert_eq!(
            take(&mut pending, at(81)),
            changed_left(&["/m/late.mp3"], &["/m/late.mp3"])
        );

        // Lost events: a full scan decides, and nothing is remembered.
        pending.note_missing("/m/a.mp3".into(), at(90), true);
        pending.overflowed(at(90));
        assert_eq!(pending.take(at(92)), Some(WatchEvent::Overflow));
        pending.note_missing("/m/a.mp3".into(), at(93), false);
        assert_eq!(take(&mut pending, at(95)), changed(&["/m/a.mp3"]));
    }

    #[test]
    fn overflow_replaces_the_list_and_keeps_what_still_changes() {
        let base = Instant::now();
        let mut pending = Pending::new(Times::default());
        pending.overflowed(base);
        assert_eq!(pending.take(ms(base, 2000)), Some(WatchEvent::Overflow));
        assert_eq!(pending.due(), None);

        pending.note("/m/done.mp3".into(), base);
        pending.overflowed(ms(base, 1000));
        for s in 2..=60 {
            pending.note("/m/long.mp3".into(), ms(base, s * 1000));
        }
        assert_eq!(pending.take(ms(base, 60_000)), Some(WatchEvent::Overflow));
        assert_eq!(
            take(&mut pending, ms(base, 62_000)),
            changed(&["/m/long.mp3"])
        );
    }

    #[test]
    fn two_thousand_files_over_100_s_make_few_events() {
        let base = Instant::now();
        let mut pending = Pending::new(Times::default());
        let mut events = Vec::new();
        pending.note("/m/new".into(), base);
        for i in 0..2000u64 {
            let at = ms(base, i * 50);
            if pending.due().is_some_and(|due| due <= at) {
                events.extend(take(&mut pending, at));
            }
            pending.note(format!("/m/new/{i:04}.mp3").into(), at);
        }
        let due = pending.due().unwrap();
        events.extend(take(&mut pending, due));
        assert!(events.len() <= 3, "{} events", events.len());
        assert_eq!(events.last().cloned(), changed(&["/m/new"]));
        assert_eq!(pending.due(), None);
    }

    /// Records the calls; like inotify it cannot watch an unreadable folder.
    #[derive(Default)]
    struct Fake {
        /// `true` for a watch.
        log: Vec<(bool, PathBuf)>,
        /// How many watches work before the system limit.
        limit: Option<usize>,
    }

    impl Watches for Fake {
        fn watch(&mut self, path: &Path) -> notify::Result<()> {
            if self.limit.is_some_and(|n| self.log.len() >= n) {
                return Err(notify::Error::new(notify::ErrorKind::MaxFilesWatch));
            }
            fs::read_dir(path).map_err(notify::Error::io)?;
            self.log.push((true, path.to_path_buf()));
            Ok(())
        }

        fn unwatch(&mut self, path: &Path) -> notify::Result<()> {
            self.log.push((false, path.to_path_buf()));
            Ok(())
        }
    }

    type Table = Rc<RefCell<Option<Vec<u8>>>>;

    type Reader = Box<dyn FnMut() -> io::Result<Vec<u8>>>;

    struct Bed {
        dir: PathBuf,
        /// The mount table; `None` cannot be read.
        table: Table,
        state: State<Fake, Reader>,
        /// What the last `hand_over` told as found.
        found: Vec<PathBuf>,
        _alive: Arc<()>,
    }

    impl Bed {
        /// A state over a fresh directory, not started.
        fn new(name: &str) -> Self {
            let dir = fs::canonicalize(test_dir(name)).unwrap();
            let table: Table = Rc::new(RefCell::new(Some(line(1, "/", "ext4").into_bytes())));
            let alive = Arc::new(());
            let read = table.clone();
            let mounts: Reader =
                Box::new(move || read.borrow().clone().ok_or_else(|| ErrorKind::Other.into()));
            let state = State::new(
                Fake::default(),
                Arc::downgrade(&alive),
                Times::default(),
                mounts,
            );
            Self {
                dir,
                table,
                state,
                found: Vec::new(),
                _alive: alive,
            }
        }

        fn path(&self, rel: &str) -> PathBuf {
            self.dir.join(rel)
        }

        fn mkdir(&self, rel: &str) {
            fs::create_dir_all(self.path(rel)).unwrap();
        }

        fn file(&self, rel: &str) {
            write_wav(&self.path(rel), 10);
        }

        fn start(&mut self, roots: &[&str]) {
            let roots = roots.iter().map(|r| self.path(r)).collect();
            self.state.start(roots);
            self.state.take_out();
            self.log();
        }

        fn event(&mut self, kind: EventKind, rel: &str) {
            self.event_at(kind, rel, Instant::now());
        }

        fn event_at(&mut self, kind: EventKind, rel: &str, now: Instant) {
            let ev = Event::new(kind).add_path(self.path(rel));
            self.state.folders.on_event(&ev, now);
        }

        fn armed(&self) -> Vec<PathBuf> {
            self.state.folders.armed.keys().cloned().collect()
        }

        fn paths(&self, rels: &[&str]) -> Vec<PathBuf> {
            rels.iter().map(|r| self.path(r)).collect()
        }

        /// What waits, and forgets it.
        fn noted(&mut self) -> Vec<PathBuf> {
            let pending = &mut self.state.folders.pending;
            let list = pending.paths.keys().cloned().collect();
            *pending = Pending::new(pending.times);
            list
        }

        /// The hand-over of `paths`, of which `left` were seen leaving.
        fn left(&self, paths: &[&str], left: &[&str]) -> WatchEvent {
            WatchEvent::Changed(Changes {
                paths: self.paths(paths),
                left: self.paths(left),
                found: Vec::new(),
            })
        }

        fn log(&mut self) -> Vec<(bool, PathBuf)> {
            std::mem::take(&mut self.state.folders.watches.log)
        }

        /// The hand-over when everything is quiet, without what was found.
        fn hand_over(&mut self) -> Vec<WatchEvent> {
            self.found.clear();
            let mut list = Vec::new();
            for event in self.hand_over_whole() {
                let (rest, found) = split(event);
                list.extend(rest);
                self.found.extend(found);
            }
            list
        }

        /// The one hand-over of changes when everything is quiet, as the app gets it.
        fn changes(&mut self) -> Changes {
            match <[_; 1]>::try_from(self.hand_over_whole()) {
                Ok([WatchEvent::Changed(changes)]) => changes,
                other => panic!("{other:?}"),
            }
        }

        fn hand_over_whole(&mut self) -> Vec<WatchEvent> {
            self.state
                .hand_over(Instant::now() + Duration::from_secs(3));
            // A mount seen only now waits for its own quiet time.
            self.state
                .hand_over(Instant::now() + Duration::from_secs(6));
            self.state.take_out()
        }

        /// Sets the table to the root mount and `points`, each with its id.
        fn mounted(&self, points: &[(u32, &str)]) {
            let mut table = line(1, "/", "ext4");
            for (id, rel) in points {
                table += &line(*id, self.path(rel).to_str().unwrap(), "vfat");
            }
            *self.table.borrow_mut() = Some(table.into_bytes());
        }
    }

    fn line(id: u32, point: &str, kind: &str) -> String {
        let point = point.replace(' ', "\\040");
        format!("{id} 1 8:{id} / {point} rw shared:1 - {kind} src rw\n")
    }

    const CREATE_DIR: EventKind = EventKind::Create(CreateKind::Folder);
    const CREATE_FILE: EventKind = EventKind::Create(CreateKind::File);
    const REMOVE_DIR: EventKind = EventKind::Remove(RemoveKind::Folder);
    const REMOVE_FILE: EventKind = EventKind::Remove(RemoveKind::File);
    const DATA: EventKind = EventKind::Modify(ModifyKind::Data(DataChange::Any));
    const ATTRIB: EventKind = EventKind::Modify(ModifyKind::Metadata(MetadataKind::Any));
    const FROM: EventKind = EventKind::Modify(ModifyKind::Name(RenameMode::From));
    const TO: EventKind = EventKind::Modify(ModifyKind::Name(RenameMode::To));
    const BOTH: EventKind = EventKind::Modify(ModifyKind::Name(RenameMode::Both));

    #[test]
    fn audio_files_and_folders_are_noted() {
        let mut bed = Bed::new("watch-kinds");
        bed.mkdir("m");
        bed.start(&["m"]);
        bed.file("m/a.wav");
        for kind in [CREATE_FILE, DATA, ATTRIB, TO] {
            bed.event(kind, "m/a.wav");
            assert_eq!(bed.noted(), bed.paths(&["m/a.wav"]), "{kind:?}");
        }
        for kind in [REMOVE_FILE, FROM] {
            bed.event(kind, "m/gone.wav");
            assert_eq!(bed.noted(), bed.paths(&["m/gone.wav"]), "{kind:?}");
        }
        bed.event(BOTH, "m/a.wav");
        assert_eq!(bed.noted(), Vec::<PathBuf>::new());
        // Renamed away, or a folder that was never watched: whatever the name.
        for (kind, rel) in [(FROM, "m/x.part"), (REMOVE_DIR, "m/locked")] {
            bed.event(kind, rel);
            assert_eq!(bed.noted(), bed.paths(&[rel]), "{kind:?}");
        }

        bed.mkdir("m/new/sub");
        for kind in [CREATE_DIR, TO] {
            bed.event(kind, "m/new");
            assert_eq!(bed.noted(), bed.paths(&["m/new"]), "{kind:?}");
            assert_eq!(bed.armed(), bed.paths(&["m", "m/new", "m/new/sub"]));
        }
        fs::remove_dir_all(bed.path("m/new")).unwrap();
        bed.event(FROM, "m/new");
        assert_eq!(bed.noted(), bed.paths(&["m/new"]));
        assert_eq!(bed.armed(), bed.paths(&["m"]));
    }

    #[test]
    fn deleted_and_renamed_paths_were_seen_leaving() {
        struct Case {
            name: &'static str,
            /// After the events; everything they name is missing before.
            after: fn(&Bed),
            events: &'static [(EventKind, &'static str)],
            paths: &'static [&'static str],
            left: &'static [&'static str],
        }
        let nothing: fn(&Bed) = |_| {};
        let cases = [
            Case {
                name: "deleted",
                after: nothing,
                events: &[(REMOVE_FILE, "m/a.wav")],
                paths: &["m/a.wav"],
                left: &["m/a.wav"],
            },
            Case {
                name: "renamed, the halves and both",
                after: nothing,
                events: &[(FROM, "m/a.wav"), (TO, "m/there.wav"), (BOTH, "m/a.wav")],
                paths: &["m/a.wav", "m/there.wav"],
                left: &["m/a.wav"],
            },
            Case {
                name: "folder moved out",
                after: nothing,
                events: &[(FROM, "m/album"), (FROM, "m/album")],
                paths: &["m/album"],
                left: &["m/album"],
            },
            Case {
                name: "folder deleted with its files",
                after: nothing,
                events: &[
                    (REMOVE_FILE, "m/album/a.wav"),
                    (REMOVE_FILE, "m/album/b.wav"),
                    (REMOVE_DIR, "m/album"),
                ],
                paths: &["m/album"],
                left: &["m/album/a.wav", "m/album/b.wav"],
            },
            Case {
                name: "folder removed",
                after: nothing,
                events: &[(REMOVE_DIR, "m/album")],
                paths: &["m/album"],
                left: &[],
            },
            Case {
                name: "created and gone again",
                after: nothing,
                events: &[(CREATE_FILE, "m/a.wav"), (DATA, "m/a.wav")],
                paths: &["m/a.wav"],
                left: &[],
            },
            Case {
                name: "back before the hand-over, no event yet",
                after: |bed| bed.file("m/a.wav"),
                events: &[(REMOVE_FILE, "m/a.wav")],
                paths: &["m/a.wav"],
                left: &[],
            },
            Case {
                name: "a dangling link in its place",
                after: |bed| symlink("nowhere", bed.path("m/a.wav")).unwrap(),
                events: &[(REMOVE_FILE, "m/a.wav")],
                paths: &["m/a.wav"],
                left: &[],
            },
            Case {
                name: "a root, and a file in it",
                after: nothing,
                events: &[(FROM, "m/root"), (REMOVE_FILE, "m/root/a.wav")],
                paths: &["m/root"],
                left: &["m/root/a.wav"],
            },
        ];
        for (i, case) in cases.iter().enumerate() {
            let mut bed = Bed::new(&format!("watch-left-{i}"));
            bed.mkdir("m");
            bed.start(&["m", "m/root"]);
            // On disk when it is reported.
            bed.file("m/there.wav");
            for &(kind, rel) in case.events {
                bed.event(kind, rel);
            }
            (case.after)(&bed);
            let expected = bed.left(case.paths, case.left);
            assert_eq!(bed.hand_over(), [expected], "{}", case.name);
        }
    }

    #[test]
    fn a_path_that_came_back_did_not_leave() {
        let mut bed = Bed::new("watch-back");
        bed.mkdir("m");
        bed.start(&["m"]);
        for kind in [CREATE_FILE, DATA, ATTRIB, TO] {
            bed.event(REMOVE_FILE, "m/a.wav");
            bed.file("m/a.wav");
            bed.event(kind, "m/a.wav");
            // Gone in a way that was not reported, so it may be only away.
            fs::remove_file(bed.path("m/a.wav")).unwrap();
            assert_eq!(bed.hand_over(), [bed.left(&["m/a.wav"], &[])], "{kind:?}");
        }
    }

    #[test]
    fn what_is_found_takes_back_what_left_at_it_under_it_and_above_it() {
        let base = Instant::now();
        let at = |s: u64| ms(base, s * 1000);
        let gone = ["/m/a", "/m/a/x", "/m/a/x/1.mp3", "/m/a/x/2.mp3", "/m/ab"];
        let cases: [(&str, &[&str]); 5] = [
            ("/m/a", &["/m/ab"]),
            ("/m/a/x", &["/m/ab"]),
            ("/m/a/x/1.mp3", &["/m/a/x/2.mp3", "/m/ab"]),
            (
                "/m/a/y",
                &["/m/a/x", "/m/a/x/1.mp3", "/m/a/x/2.mp3", "/m/ab"],
            ),
            ("/m/b", &gone),
        ];
        for (found, left) in cases {
            let mut pending = Pending::new(Times::default());
            let mut older = Changes::default();
            for path in gone {
                pending.note_missing(path.into(), at(0), true);
                older.left.push(path.into());
            }
            pending.note_found(found.as_ref(), at(1));
            let Some(WatchEvent::Changed(changes)) = pending.take(at(3)) else {
                panic!("{found}");
            };
            let left: Vec<PathBuf> = left.iter().map(PathBuf::from).collect();
            assert_eq!(changes.left, left, "{found}");
            assert_eq!(changes.found, [PathBuf::from(found)]);
            // The same for what was handed over before.
            older.extend(Changes {
                found: changes.found,
                ..Changes::default()
            });
            assert_eq!(older.left, left, "{found}, handed over before");
        }
    }

    #[test]
    fn a_folder_that_is_back_without_a_report_frees_what_left_under_it() {
        let bed = Bed::new("watch-back-unreported");
        bed.mkdir("m/album");
        let (album, file) = (bed.path("m/album"), bed.path("m/album/a.wav"));
        let base = Instant::now();
        let mut failed = Vec::new();
        // Also when the folder was reported as found before all that.
        for found_before in [false, true] {
            let mut pending = Pending::new(Times::default());
            if found_before {
                pending.note(album.clone(), base);
            }
            pending.note_missing(file.clone(), base, true);
            pending.note_missing(album.clone(), base, false);
            pending.check_left();
            let Some(WatchEvent::Changed(changes)) = pending.take(ms(base, 3000)) else {
                panic!("found before {found_before}");
            };
            assert_eq!(changes.found, std::slice::from_ref(&album));
            if !changes.left.is_empty() {
                failed.push((found_before, changes.left));
            }
        }
        assert!(failed.is_empty(), "{failed:?}");
    }

    #[test]
    fn a_mark_lasts_as_long_as_its_path_waits() {
        let base = Instant::now();
        let at = |s: u64| ms(base, s * 1000);
        let mut pending = Pending::new(Times::default());
        // Handed over once: a later report of the missing path starts anew.
        pending.note_missing("/m/a.mp3".into(), at(0), true);
        assert_eq!(
            take(&mut pending, at(2)),
            changed_left(&["/m/a.mp3"], &["/m/a.mp3"])
        );
        pending.note_missing("/m/a.mp3".into(), at(10), false);
        assert_eq!(take(&mut pending, at(12)), changed(&["/m/a.mp3"]));

        // Dropped, then reported again.
        pending.note_missing("/m/b.mp3".into(), at(20), true);
        pending.retain(|_| false);
        pending.note_missing("/m/b.mp3".into(), at(20), false);
        assert_eq!(take(&mut pending, at(22)), changed(&["/m/b.mp3"]));
    }

    #[test]
    fn a_folder_that_is_held_and_never_went_frees_nothing_under_it() {
        let bed = Bed::new("watch-held-mark");
        bed.mkdir("m/album");
        let (album, gone) = (bed.path("m/album"), bed.path("m/album/gone.wav"));
        let base = Instant::now();
        let at = |s: u64| ms(base, s * 1000);
        let mut pending = Pending::new(Times::default());
        pending.note(album.clone(), at(0));
        for s in 1..=60 {
            pending.note(album.join("long.wav"), at(s));
        }
        pending.note_missing(gone.clone(), at(60), true);
        // Forced by the latest time, which holds the folder and what is under it.
        take(&mut pending, at(60));
        pending.check_left();
        let Some(WatchEvent::Changed(changes)) = pending.take(at(63)) else {
            panic!();
        };
        assert_eq!(changes.found, std::slice::from_ref(&album));
        assert_eq!(changes.left, [gone]);
    }

    #[test]
    fn what_was_found_is_told_whole_once_and_at_once() {
        let base = Instant::now();
        let at = |s: u64| ms(base, s * 1000);
        let found = |event: Option<WatchEvent>| split(event.unwrap()).1;
        let list = |paths: &[&str]| paths.iter().map(PathBuf::from).collect::<Vec<_>>();
        let mut pending = Pending::new(Times::default());
        // The list of changes is cut to the folder.
        pending.note("/m/a".into(), at(0));
        pending.note("/m/a/1.mp3".into(), at(0));
        pending.note_missing("/m/a/1.mp3".into(), at(1), false);
        assert_eq!(found(pending.take(at(3))), list(&["/m/a", "/m/a/1.mp3"]));

        // Its own change is held by the latest time.
        for s in 10..=70 {
            pending.note("/m/long.mp3".into(), at(s));
        }
        let forced = pending.take(at(70));
        assert_eq!(split(forced.clone().unwrap()).0, None);
        assert_eq!(found(forced), list(&["/m/long.mp3"]));
        let last = pending.take(at(72));
        assert_eq!(found(last.clone()), list(&[]));
        assert_eq!(split(last.unwrap()).0, changed(&["/m/long.mp3"]));
        assert_eq!(pending.due(), None);
    }

    /// The rows of `roots`, all on disk when `db` was filled, after a scan of `changes`.
    fn rows(bed: &Bed, roots: &[PathBuf], changes: &Changes) -> Vec<String> {
        run_changes(&bed.dir, roots, &bed.path("lib.db"), changes).0
    }

    #[test]
    fn a_path_that_came_back_did_not_leave_though_its_drive_went_since() {
        const A: &str = "music/album/a.wav";
        const ALBUM: &str = "music/album";
        let cases = [
            (REMOVE_FILE, CREATE_FILE, A),
            (REMOVE_FILE, TO, A),
            (FROM, TO, A),
            (FROM, TO, ALBUM),
            (FROM, CREATE_DIR, ALBUM),
        ];
        for (i, (gone, back, path)) in cases.into_iter().enumerate() {
            let what = format!("{path}: {gone:?}, {back:?}");
            let mut bed = Bed::new(&format!("watch-back-away-{i}"));
            bed.mkdir("disk/album");
            symlink(bed.path("disk"), bed.path("music")).unwrap();
            bed.file(A);
            bed.mounted(&[(2, "disk")]);
            let roots = bed.paths(&["music"]);
            run_roots(&roots, &bed.path("lib.db"));
            bed.start(&["music"]);

            // The drive and its folder go before the events are read.
            fs::remove_dir_all(bed.path("disk")).unwrap();
            bed.mounted(&[]);
            bed.event(gone, path);
            bed.event(back, path);
            let changes = bed.changes();
            assert_eq!(changes.left, bed.paths(&[]), "{what}");
            assert_eq!(changes.found, bed.paths(&[path]), "{what}");
            assert_eq!(rows(&bed, &roots, &changes), [A], "{what}");
        }
    }

    #[test]
    fn a_link_to_a_folder_that_goes_takes_no_rows_along() {
        const A: &str = "m/usb/album/a.wav";
        for (i, kind) in [REMOVE_FILE, FROM].into_iter().enumerate() {
            // Whether the drive went before the start, during the run, or is still there.
            for when in ["before", "after", "never"] {
                let what = format!("{kind:?}, the drive went {when}");
                let mut bed = Bed::new(&format!("watch-link-away-{i}-{when}"));
                bed.mkdir("m");
                bed.mkdir("disk/album");
                symlink(bed.path("disk"), bed.path("m/usb")).unwrap();
                bed.file(A);
                let roots = bed.paths(&["m"]);
                run_roots(&roots, &bed.path("lib.db"));
                if when == "before" {
                    fs::remove_dir_all(bed.path("disk")).unwrap();
                } else {
                    bed.mounted(&[(2, "disk")]);
                }
                bed.start(&["m"]);
                if when == "after" {
                    fs::remove_dir_all(bed.path("disk")).unwrap();
                    bed.mounted(&[]);
                    bed.state.tick(Instant::now());
                }
                fs::remove_file(bed.path("m/usb")).unwrap();
                bed.event(kind, "m/usb");
                // A deleted link that was not watched is not even noted.
                let changes = match bed.hand_over().pop() {
                    Some(WatchEvent::Changed(changes)) => changes,
                    None => Changes::default(),
                    other => panic!("{other:?}"),
                };
                assert_eq!(changes.left, bed.paths(&[]), "{what}");
                assert_eq!(rows(&bed, &roots, &changes), [A], "{what}");
            }
        }

        // A folder in its place is one that can be seen leaving.
        let mut bed = Bed::new("watch-link-replaced");
        bed.mkdir("m");
        symlink(&bed.dir, bed.path("m/usb")).unwrap();
        symlink("nowhere", bed.path("m/disk")).unwrap();
        bed.start(&["m"]);
        for rel in ["m/usb", "m/disk"] {
            fs::remove_file(bed.path(rel)).unwrap();
            bed.mkdir(rel);
            bed.event(CREATE_DIR, rel);
            fs::remove_dir(bed.path(rel)).unwrap();
            bed.event(FROM, rel);
            assert_eq!(bed.hand_over(), [bed.left(&[rel], &[rel])]);
        }
    }

    /// Files leave a drive and come back, and the drive goes before the scan that waited for
    /// another one: from the events to the rows.
    #[test]
    fn files_that_came_back_stay_when_their_drive_goes_before_the_scan() {
        const DISC: &str = "m/usb/disc";
        const A: &str = "m/usb/disc/a.wav";
        const B: &str = "m/usb/disc/b.wav";
        let put = |bed: &Bed| {
            bed.mkdir(DISC);
            bed.file(A);
            bed.file(B);
        };
        let unmount = |bed: &Bed, bare: bool| {
            fs::remove_dir_all(bed.path("m/usb")).unwrap();
            if bare {
                bed.mkdir("m/usb");
            }
            bed.mounted(&[]);
        };
        let mut failed = Vec::new();
        for case in 0..16 {
            let [as_root, moved, bare, early] = [1, 2, 4, 8].map(|bit| case & bit != 0);
            let what = format!(
                "drive is the root {as_root}, folder moved {moved}, bare folder {bare}, \
                 gone before the second hand-over {early}"
            );
            let mut bed = Bed::new(&format!("watch-return-{case}"));
            put(&bed);
            bed.mounted(&[(2, "m/usb")]);
            let root = if as_root { "m/usb" } else { "m" };
            let roots = bed.paths(&[root]);
            run_roots(&roots, &bed.path("lib.db"));
            bed.start(&[root]);

            fs::remove_dir_all(bed.path(DISC)).unwrap();
            if moved {
                bed.event(FROM, DISC);
            } else {
                bed.event(REMOVE_FILE, A);
                bed.event(REMOVE_FILE, B);
                bed.event(REMOVE_DIR, DISC);
            }
            let mut waiting = bed.changes();
            let left: &[&str] = if moved { &[DISC] } else { &[A, B] };
            assert_eq!(waiting.paths, bed.paths(&[DISC]));
            assert_eq!(waiting.left, bed.paths(left));

            put(&bed);
            let later = if moved {
                // `b.wav` is written for a minute, so its folder is held and `a.wav` is not.
                let base = Instant::now();
                bed.event_at(TO, DISC, base);
                bed.event_at(DATA, A, base);
                for s in 1..=60 {
                    bed.event_at(DATA, B, ms(base, s * 1000));
                }
                if early {
                    unmount(&bed, bare);
                }
                bed.state.hand_over(ms(base, 60_000));
                match bed.state.take_out().pop() {
                    Some(WatchEvent::Changed(changes)) => changes,
                    other => panic!("{other:?}"),
                }
            } else {
                bed.event(CREATE_DIR, DISC);
                bed.event(CREATE_FILE, A);
                bed.event(CREATE_FILE, B);
                if early {
                    unmount(&bed, bare);
                }
                bed.changes()
            };
            if !early {
                let paths: &[&str] = if moved { &[A] } else { &[DISC] };
                assert_eq!(later.paths, bed.paths(paths), "{what}");
                unmount(&bed, bare);
            }
            waiting.extend(later);
            let rows = rows(&bed, &roots, &waiting);
            if rows != [A, B] {
                failed.push(format!("{what}: left {:?}, rows {rows:?}", waiting.left));
            }
        }
        assert!(failed.is_empty(), "\n{}", failed.join("\n"));
    }

    /// Hands over what waits and adds it to `waiting`, as `ScanAsk::merge` does.
    fn report(bed: &mut Bed, waiting: &mut Changes) {
        for event in bed.hand_over_whole() {
            match event {
                WatchEvent::Changed(changes) => waiting.extend(changes),
                other => panic!("{other:?}"),
            }
        }
    }

    /// In every state the rows are those of the files that exist, also those of a drive that is
    /// away, after a scan of what the watcher reports and after a full scan.
    ///
    /// Not covered: a drive mounted inside a library folder and away during a full scan. Its rows
    /// go, as the scan does not know the mounts, and return with the next scan that sees it.
    #[test]
    fn key_check_no_row_goes_while_its_file_exists() {
        const ALL: &[&str] = &[
            "drive/d.wav",
            "music/a.wav",
            "music/shut/s.wav",
            "music/sub/c.wav",
        ];
        const MOVED: &[&str] = &[
            "drive/d.wav",
            "music/shut/s.wav",
            "music/sub/c.wav",
            "music/sub/n.wav",
        ];

        /// Makes `music/shut` readable again, also after a panic.
        struct Readable(PathBuf);
        impl Drop for Readable {
            fn drop(&mut self) {
                let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
            }
        }

        type Act = fn(&mut Bed, &mut Changes);

        // A watched folder whose mode changes is not reported, so it is reported as moved in.
        fn shut(bed: &mut Bed) {
            let mode = fs::Permissions::from_mode(0o000);
            fs::set_permissions(bed.path("music/shut"), mode).unwrap();
            bed.event(TO, "music/shut");
        }
        fn sub_away_and_back(bed: &mut Bed, back_reported: bool) {
            fs::rename(bed.path("music/sub"), bed.path("elsewhere")).unwrap();
            bed.event(FROM, "music/sub");
            fs::rename(bed.path("elsewhere"), bed.path("music/sub")).unwrap();
            if back_reported {
                bed.event(TO, "music/sub");
            }
        }
        fn unmount(bed: &Bed) {
            fs::remove_dir_all(bed.path("drive")).unwrap();
            bed.mounted(&[]);
        }

        let states: [(&str, Act, &[&str]); 9] = [
            ("nothing happened", |bed, waiting| report(bed, waiting), ALL),
            (
                "a folder of mode 000",
                |bed, waiting| {
                    shut(bed);
                    report(bed, waiting);
                },
                ALL,
            ),
            (
                "a folder of mode 000, its file is reported as deleted",
                |bed, waiting| {
                    shut(bed);
                    bed.event(REMOVE_FILE, "music/shut/s.wav");
                    report(bed, waiting);
                },
                ALL,
            ),
            (
                "a folder moved away and back",
                |bed, waiting| {
                    sub_away_and_back(bed, true);
                    report(bed, waiting);
                },
                ALL,
            ),
            (
                "a folder moved away and back, the return not reported",
                |bed, waiting| {
                    sub_away_and_back(bed, false);
                    report(bed, waiting);
                },
                ALL,
            ),
            (
                "a file moved",
                |bed, waiting| {
                    fs::rename(bed.path("music/a.wav"), bed.path("music/sub/n.wav")).unwrap();
                    bed.event(FROM, "music/a.wav");
                    bed.event(TO, "music/sub/n.wav");
                    report(bed, waiting);
                },
                MOVED,
            ),
            (
                "a drive unmounted, its folder gone",
                |bed, waiting| {
                    unmount(bed);
                    bed.event(REMOVE_DIR, "drive");
                    report(bed, waiting);
                },
                ALL,
            ),
            (
                "a drive unmounted, its folder left empty",
                |bed, waiting| {
                    unmount(bed);
                    bed.mkdir("drive");
                    report(bed, waiting);
                },
                ALL,
            ),
            (
                "a file back in a second report, then its drive gone",
                |bed, waiting| {
                    fs::remove_file(bed.path("drive/d.wav")).unwrap();
                    bed.event(REMOVE_FILE, "drive/d.wav");
                    report(bed, waiting);
                    bed.file("drive/d.wav");
                    bed.event(CREATE_FILE, "drive/d.wav");
                    report(bed, waiting);
                    unmount(bed);
                },
                ALL,
            ),
        ];

        // File modes do not bind root.
        let as_root = unsafe { libc::geteuid() } == 0;
        let mut wrong = Vec::new();
        for (i, (state, act, expected)) in states.into_iter().enumerate() {
            if as_root && state.contains("mode 000") {
                continue;
            }
            for full in [false, true] {
                let mut bed = Bed::new(&format!("watch-key-rows-{i}-{full}"));
                for folder in ["music/shut", "music/sub", "drive"] {
                    bed.mkdir(folder);
                }
                for file in ALL {
                    bed.file(file);
                }
                bed.mounted(&[(2, "drive")]);
                let roots = bed.paths(&["music", "drive"]);
                let db = bed.path("lib.db");
                run_roots(&roots, &db);
                bed.start(&["music", "drive"]);

                let _readable = Readable(bed.path("music/shut"));
                let mut waiting = Changes::default();
                act(&mut bed, &mut waiting);
                let mut got = if full {
                    run_roots(&roots, &db);
                    let conn = db::open(&db).unwrap();
                    db::load_tracks(&conn)
                        .unwrap()
                        .iter()
                        .map(|t| t.path.strip_prefix(&bed.dir).unwrap().display().to_string())
                        .collect()
                } else {
                    rows(&bed, &roots, &waiting)
                };
                got.sort();
                if got != expected {
                    let scan = if full { "full scan" } else { "watcher" };
                    wrong.push(format!("{state}, {scan}: {got:?}"));
                }
            }
        }
        assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
    }

    #[test]
    fn new_roots_keep_only_what_left_under_them() {
        let mut bed = Bed::new("watch-left-roots");
        bed.mkdir("m");
        bed.mkdir("other");
        bed.start(&["m", "other"]);
        bed.event(REMOVE_FILE, "m/a.wav");
        bed.event(REMOVE_FILE, "other/b.wav");
        bed.state.set_roots(bed.paths(&["m"]));
        assert_eq!(bed.hand_over(), [bed.left(&["m/a.wav"], &["m/a.wav"])]);
    }

    #[test]
    fn a_drive_that_goes_was_not_seen_leaving() {
        // The mount point, whether it stays as a bare folder, and what is handed over.
        let cases: [(bool, &[&str]); 2] = [(true, &["m/disk"]), (false, &[])];
        for (bare, paths) in cases {
            for deleted in [false, true] {
                let what = format!("bare {bare}, a file deleted before {deleted}");
                let mut bed = Bed::new(&format!("watch-left-drive-{bare}-{deleted}"));
                bed.mkdir("m/disk/album");
                bed.mounted(&[(2, "m/disk")]);
                bed.start(&["m"]);
                if deleted {
                    bed.event(REMOVE_FILE, "m/disk/album/a.wav");
                }
                fs::remove_dir_all(bed.path("m/disk")).unwrap();
                bed.mounted(&[]);
                if bare {
                    bed.mkdir("m/disk");
                } else {
                    // By its parent and by itself.
                    bed.event(REMOVE_DIR, "m/disk");
                    bed.event(REMOVE_DIR, "m/disk");
                }
                let expected: Vec<WatchEvent> =
                    paths.iter().map(|path| bed.left(&[path], &[])).collect();
                assert_eq!(bed.hand_over(), expected, "{what}");
            }
        }

        // Away since before the start, so its mount is not known; then its folder is removed.
        let mut bed = Bed::new("watch-left-drive-unknown");
        bed.mkdir("m/disk");
        bed.start(&["m"]);
        fs::remove_dir(bed.path("m/disk")).unwrap();
        bed.event(REMOVE_DIR, "m/disk");
        bed.event(REMOVE_DIR, "m/disk");
        assert_eq!(bed.hand_over(), [bed.left(&["m/disk"], &[])]);
    }

    #[test]
    fn what_changes_no_music_is_not_noted() {
        let mut bed = Bed::new("watch-noise");
        bed.mkdir("m");
        bed.file("m/a.wav");
        fs::write(bed.path("m/x.part"), "x").unwrap();
        fs::write(bed.path("m/cover.jpg"), "x").unwrap();
        bed.start(&["m"]);
        for access in [
            AccessKind::Open(AccessMode::Any),
            AccessKind::Close(AccessMode::Write),
        ] {
            bed.event(EventKind::Access(access), "m/a.wav");
        }
        for rel in ["m/x.part", "m/cover.jpg"] {
            for kind in [CREATE_FILE, DATA, ATTRIB] {
                bed.event(kind, rel);
            }
        }
        bed.event(REMOVE_FILE, "m/notes.txt");
        bed.event(ATTRIB, "m");
        bed.event(DATA, "m");
        assert_eq!(bed.noted(), Vec::<PathBuf>::new());
        assert_eq!(bed.log(), []);
    }

    #[test]
    fn an_unreadable_folder_is_skipped_until_it_can_be_read() {
        let mut bed = Bed::new("watch-unreadable");
        for rel in ["m/a", "m/b/in", "m/c"] {
            bed.mkdir(rel);
        }
        let mode = |bed: &Bed, mode| {
            fs::set_permissions(bed.path("m/b"), fs::Permissions::from_mode(mode)).unwrap();
        };
        mode(&bed, 0o000);
        bed.start(&["m"]);
        assert_eq!(bed.armed(), bed.paths(&["m", "m/a", "m/c"]));
        mode(&bed, 0o755);
        bed.event(ATTRIB, "m/b");
        assert_eq!(
            bed.armed(),
            bed.paths(&["m", "m/a", "m/b", "m/b/in", "m/c"])
        );
        assert_eq!(bed.noted(), bed.paths(&["m/b"]));
    }

    #[test]
    fn a_folder_made_again_at_once_is_armed_again() {
        let mut bed = Bed::new("watch-again");
        bed.mkdir("m/a");
        bed.start(&["m"]);
        fs::remove_dir(bed.path("m/a")).unwrap();
        bed.mkdir("m/a");
        bed.event(REMOVE_DIR, "m/a");
        assert_eq!(
            bed.log(),
            [(false, bed.path("m/a")), (true, bed.path("m/a"))]
        );
        assert_eq!(bed.noted(), bed.paths(&["m/a"]));
    }

    #[test]
    fn a_removed_link_leaves_its_target_watched() {
        let mut bed = Bed::new("watch-shared");
        bed.mkdir("m/target");
        symlink(bed.path("m/target"), bed.path("m/link")).unwrap();
        bed.start(&["m"]);
        assert_eq!(bed.armed(), bed.paths(&["m", "m/link", "m/target"]));
        fs::remove_file(bed.path("m/link")).unwrap();
        bed.event(REMOVE_FILE, "m/link");
        assert_eq!(
            bed.log(),
            [(false, bed.path("m/link")), (true, bed.path("m/target"))]
        );
        assert_eq!(bed.armed(), bed.paths(&["m", "m/target"]));
        assert_eq!(bed.noted(), bed.paths(&["m/link"]));
    }

    #[test]
    fn a_new_link_is_armed_unless_it_leads_above() {
        let mut bed = Bed::new("watch-link");
        bed.mkdir("m/sub");
        bed.mkdir("elsewhere");
        symlink(bed.path("m"), bed.path("m/sub/old-up")).unwrap();
        bed.start(&["m"]);
        assert_eq!(bed.armed(), bed.paths(&["m", "m/sub"]));
        symlink(bed.path("elsewhere"), bed.path("m/link")).unwrap();
        bed.event(CREATE_FILE, "m/link");
        assert_eq!(bed.noted(), bed.paths(&["m/link"]));
        for (target, rel) in [("m", "m/sub/up"), ("m/sub", "m/sub/self")] {
            symlink(bed.path(target), bed.path(rel)).unwrap();
            bed.event(CREATE_FILE, rel);
            bed.event(ATTRIB, rel);
        }
        assert_eq!(bed.noted(), Vec::<PathBuf>::new());
        assert_eq!(bed.armed(), bed.paths(&["m", "m/link", "m/sub"]));
    }

    #[test]
    fn the_limit_is_told_once_and_the_armed_stay() {
        let mut bed = Bed::new("watch-limit");
        for rel in ["m/a", "m/b", "m/c"] {
            bed.mkdir(rel);
        }
        bed.state.folders.watches.limit = Some(2);
        bed.state.start(bed.paths(&["m"]));
        assert_eq!(
            bed.state.take_out(),
            [WatchEvent::Limited(Limit::Inotify), WatchEvent::Ready]
        );
        assert_eq!(bed.armed().len(), 2);
        bed.mkdir("m/new");
        bed.event(CREATE_DIR, "m/new");
        assert_eq!(bed.state.take_out(), []);
        assert_eq!(bed.noted(), bed.paths(&["m/new"]));
        assert_eq!(bed.armed().len(), 2);
    }

    #[test]
    fn a_network_root_is_told_once_and_watched() {
        let mut bed = Bed::new("watch-network");
        for rel in ["nfs/music", "nfs/local", "disk", "over"] {
            bed.mkdir(rel);
        }
        let at = |bed: &Bed, id, rel: &str, kind| line(id, bed.path(rel).to_str().unwrap(), kind);
        let table = line(1, "/", "ext4")
            + &at(&bed, 2, "nfs", "nfs4")
            + &at(&bed, 3, "nfs/local", "ext4")
            // The later mount of one point hides the earlier one.
            + &at(&bed, 4, "over", "cifs")
            + &at(&bed, 5, "over", "ext4");
        *bed.table.borrow_mut() = Some(table.into_bytes());
        let roots = bed.paths(&["nfs/music", "nfs/local", "disk", "over"]);
        bed.state.start(roots.clone());
        let told = WatchEvent::Limited(Limit::NoEvents(bed.path("nfs/music")));
        assert_eq!(bed.state.take_out(), [told, WatchEvent::Ready]);
        assert_eq!(bed.armed().len(), 4);
        bed.state.set_roots(Vec::new());
        bed.state.set_roots(roots);
        assert_eq!(bed.state.take_out(), []);
    }

    #[test]
    fn new_roots_arm_only_the_difference() {
        let mut bed = Bed::new("watch-roots");
        bed.mkdir("m/sub/in");
        bed.mkdir("other");
        bed.start(&["m", "m/sub"]);
        bed.state.set_roots(bed.paths(&["m"]));
        assert_eq!(bed.log(), []);
        bed.state.set_roots(bed.paths(&["m", "m/sub"]));
        bed.log();

        bed.state.set_roots(bed.paths(&["m/sub", "other"]));
        assert_eq!(
            bed.log(),
            [(false, bed.path("m")), (true, bed.path("other"))]
        );
        assert_eq!(bed.armed(), bed.paths(&["m/sub", "m/sub/in", "other"]));
        assert_eq!(bed.noted(), Vec::<PathBuf>::new());
    }

    #[test]
    fn a_removed_root_leaves_the_folders_it_shares_watched() {
        let mut bed = Bed::new("watch-roots-shared");
        bed.mkdir("kept/x");
        bed.mkdir("dropped");
        symlink(bed.path("kept/x"), bed.path("dropped/link")).unwrap();
        bed.start(&["kept", "dropped"]);
        bed.state.set_roots(bed.paths(&["kept"]));
        assert_eq!(
            bed.log(),
            [
                (false, bed.path("dropped")),
                (false, bed.path("dropped/link")),
                (true, bed.path("kept/x")),
            ]
        );
        assert_eq!(bed.armed(), bed.paths(&["kept", "kept/x"]));
    }

    #[test]
    fn lost_events_arm_again_and_ask_for_a_full_scan() {
        let mut bed = Bed::new("watch-overflow");
        bed.mkdir("m");
        bed.start(&["m"]);
        bed.mkdir("m/unseen");
        let ev = Event::new(EventKind::Other).set_flag(Flag::Rescan);
        bed.state.on_raw(Ok(ev), Instant::now());
        assert_eq!(bed.hand_over(), [WatchEvent::Overflow]);
        assert_eq!(bed.armed(), bed.paths(&["m", "m/unseen"]));
    }

    #[test]
    fn lost_events_leave_no_watch_of_a_folder_that_moved_away() {
        let mut bed = Bed::new("watch-overflow-moved");
        bed.mkdir("m/a");
        bed.start(&["m"]);
        fs::rename(bed.path("m/a"), bed.path("away")).unwrap();
        let ev = Event::new(EventKind::Other).set_flag(Flag::Rescan);
        bed.state.on_raw(Ok(ev), Instant::now());
        assert_eq!(bed.hand_over(), [WatchEvent::Overflow]);
        assert_eq!(
            bed.log(),
            [
                (false, bed.path("m")),
                (false, bed.path("m/a")),
                (true, bed.path("m")),
            ]
        );
    }

    #[test]
    fn a_linked_root_pointed_elsewhere_is_armed_again() {
        let mut bed = Bed::new("watch-relink");
        bed.mkdir("old");
        bed.mkdir("new/sub");
        symlink(bed.path("old"), bed.path("m")).unwrap();
        bed.start(&["m"]);
        bed.state.tick(Instant::now());
        assert_eq!(bed.log(), []);
        assert_eq!(bed.noted(), Vec::<PathBuf>::new());

        fs::remove_file(bed.path("m")).unwrap();
        symlink(bed.path("new"), bed.path("m")).unwrap();
        bed.state.tick(Instant::now());
        assert_eq!(
            bed.log(),
            [
                (false, bed.path("m")),
                (true, bed.path("m")),
                (true, bed.path("m/sub")),
            ]
        );
        assert_eq!(bed.noted(), bed.paths(&["m"]));
        bed.state.tick(Instant::now());
        assert_eq!(bed.log(), []);
    }

    #[test]
    fn a_removed_root_takes_its_waiting_paths_along() {
        let mut bed = Bed::new("watch-roots-pending");
        bed.mkdir("m");
        bed.mkdir("other");
        bed.start(&["m", "other"]);
        bed.file("other/a.wav");
        bed.event(CREATE_FILE, "other/a.wav");
        bed.state.set_roots(bed.paths(&["m"]));
        assert_eq!(bed.state.folders.pending.due(), None);
        assert_eq!(bed.noted(), Vec::<PathBuf>::new());
    }

    #[test]
    fn an_event_under_no_root_is_ignored() {
        let mut bed = Bed::new("watch-roots-late");
        bed.mkdir("m");
        bed.mkdir("other");
        bed.start(&["m", "other"]);
        bed.state.set_roots(bed.paths(&["m"]));
        bed.log();
        // Queued before the folder left the list.
        bed.mkdir("other/new");
        bed.file("other/a.wav");
        bed.event(CREATE_DIR, "other/new");
        bed.event(DATA, "other/a.wav");
        bed.event(ATTRIB, "other/new");
        assert_eq!(bed.log(), []);
        assert_eq!(bed.armed(), bed.paths(&["m"]));
        assert_eq!(bed.noted(), Vec::<PathBuf>::new());
    }

    #[test]
    fn a_folder_that_cannot_be_watched_again_is_tried_at_a_tick() {
        let mut bed = Bed::new("watch-rewatch");
        bed.mkdir("kept");
        symlink(bed.path("kept"), bed.path("twin")).unwrap();
        bed.start(&["kept", "twin"]);
        // The unwatch of `twin` is logged; the watch after it fails.
        bed.state.folders.watches.limit = Some(1);
        bed.state.set_roots(bed.paths(&["kept"]));
        assert_eq!(bed.armed(), Vec::<PathBuf>::new());
        assert_eq!(bed.state.take_out(), [WatchEvent::Limited(Limit::Inotify)]);
        bed.state.folders.watches.limit = None;
        bed.state.tick(Instant::now());
        assert_eq!(bed.armed(), bed.paths(&["kept"]));
        assert_eq!(bed.noted(), bed.paths(&["kept"]));
    }

    #[test]
    fn a_missing_root_is_armed_when_it_appears() {
        let mut bed = Bed::new("watch-missing-root");
        bed.start(&["m"]);
        bed.state.tick(Instant::now());
        assert_eq!(bed.noted(), Vec::<PathBuf>::new());
        for _ in 0..2 {
            bed.mkdir("m");
            bed.state.tick(Instant::now());
            bed.state.tick(Instant::now());
            assert_eq!(bed.noted(), bed.paths(&["m"]));
            assert_eq!(bed.log(), [(true, bed.path("m"))]);

            fs::remove_dir(bed.path("m")).unwrap();
            // The root's own watch reports it as a removed file.
            bed.event(REMOVE_FILE, "m");
            assert_eq!(bed.noted(), bed.paths(&["m"]));
            assert_eq!(bed.armed(), Vec::<PathBuf>::new());
            bed.log();
        }
    }

    #[test]
    fn a_drive_in_a_root_comes_and_goes() {
        let mut bed = Bed::new("watch-drive");
        bed.mkdir("m");
        bed.start(&["m"]);

        bed.mkdir("m/media/disk");
        bed.file("m/media/disk/a.wav");
        bed.mounted(&[(2, "m/media/disk")]);
        bed.state.tick(Instant::now());
        let disk = WatchEvent::Changed(bed.paths(&["m/media/disk"]).into());
        assert_eq!(bed.hand_over(), std::slice::from_ref(&disk));
        assert!(bed.armed().contains(&bed.path("m/media/disk")));

        // Unmounted, its folder left behind.
        fs::remove_file(bed.path("m/media/disk/a.wav")).unwrap();
        bed.mounted(&[]);
        bed.state.tick(Instant::now());
        assert_eq!(bed.hand_over(), std::slice::from_ref(&disk));

        bed.mounted(&[(3, "m/media/disk")]);
        bed.state.tick(Instant::now());
        assert_eq!(bed.hand_over(), std::slice::from_ref(&disk));

        // Unmounted and removed with the folder above, before any tick.
        fs::remove_dir_all(bed.path("m/media")).unwrap();
        bed.mounted(&[]);
        bed.event(REMOVE_DIR, "m/media/disk");
        bed.event(REMOVE_FILE, "m/media/disk/a.wav");
        bed.event(REMOVE_DIR, "m/media");
        assert_eq!(bed.hand_over(), []);

        // Back again.
        bed.mkdir("m/media/disk");
        bed.mounted(&[(4, "m/media/disk")]);
        bed.state.tick(Instant::now());
        assert_eq!(bed.hand_over(), [disk]);
    }

    #[test]
    fn a_mount_under_a_linked_root_is_handed_over_in_its_spelling() {
        let mut bed = Bed::new("watch-drive-link");
        bed.mkdir("real/usb");
        symlink(bed.path("real"), bed.path("link")).unwrap();
        bed.start(&["link"]);
        bed.mounted(&[(2, "real/usb")]);
        bed.state.tick(Instant::now());
        assert_eq!(
            bed.hand_over(),
            [WatchEvent::Changed(bed.paths(&["link/usb"]).into())]
        );
    }

    #[test]
    fn a_drive_behind_a_link_that_went_is_not_handed_over() {
        let mut bed = Bed::new("watch-drive-behind-link");
        for rel in ["m", "media/one", "media/two", "media/plain"] {
            bed.mkdir(rel);
        }
        symlink(bed.path("media"), bed.path("m/usb")).unwrap();
        bed.mounted(&[(2, "media/one"), (3, "media/two")]);
        bed.start(&["m"]);

        // Unmounted and its folder removed, as udisks does; another folder deleted.
        fs::remove_dir(bed.path("media/one")).unwrap();
        fs::remove_dir(bed.path("media/plain")).unwrap();
        bed.mounted(&[(3, "media/two")]);
        bed.event(REMOVE_DIR, "m/usb/one");
        bed.event(REMOVE_DIR, "m/usb/plain");
        assert_eq!(
            bed.hand_over(),
            [WatchEvent::Changed(bed.paths(&["m/usb/plain"]).into())]
        );

        // Mounted again: what is deleted on it is handed over.
        bed.mkdir("media/one");
        bed.mounted(&[(3, "media/two"), (4, "media/one")]);
        bed.state.tick(Instant::now());
        bed.event(REMOVE_DIR, "m/usb/one/album");
        assert_eq!(
            bed.hand_over(),
            [WatchEvent::Changed(bed.paths(&["m/usb/one/album"]).into())]
        );
    }

    #[test]
    fn a_mount_point_that_is_not_utf8_is_known() {
        let mut bed = Bed::new("watch-drive-bytes");
        bed.mkdir("m");
        bed.start(&["m"]);
        let disk = bed.path("m").join(OsString::from_vec(b"d\xff".to_vec()));
        fs::create_dir(&disk).unwrap();
        let mut table = line(1, "/", "ext4").into_bytes();
        table.extend_from_slice(b"2 1 8:2 / ");
        table.extend_from_slice(disk.as_os_str().as_bytes());
        table.extend_from_slice(b" rw - vfat src rw\n");
        *bed.table.borrow_mut() = Some(table);
        bed.state.tick(Instant::now());
        assert_eq!(bed.hand_over(), [WatchEvent::Changed(vec![disk].into())]);
    }

    #[test]
    fn a_mount_over_a_root_hands_the_root_over() {
        let mut bed = Bed::new("watch-drive-over");
        bed.mkdir("my disk/music");
        symlink(bed.path("my disk/music"), bed.path("link")).unwrap();
        bed.start(&["link"]);
        bed.mounted(&[(2, "my disk")]);
        bed.state.tick(Instant::now());
        let root = WatchEvent::Changed(bed.paths(&["link"]).into());
        assert_eq!(bed.hand_over(), [root]);
        assert_eq!(bed.log()[0], (false, bed.path("link")));

        // The folder goes with the mount.
        fs::remove_dir_all(bed.path("my disk")).unwrap();
        bed.mounted(&[]);
        bed.state.tick(Instant::now());
        assert_eq!(bed.hand_over(), []);
    }

    #[test]
    fn an_unreadable_mount_table_changes_nothing() {
        let mut bed = Bed::new("watch-no-table");
        bed.mkdir("m");
        *bed.table.borrow_mut() = None;
        bed.start(&["m"]);
        // The first table that can be read is the one to compare with.
        bed.mounted(&[(2, "m")]);
        bed.state.tick(Instant::now());
        *bed.table.borrow_mut() = None;
        bed.state.tick(Instant::now());
        bed.mounted(&[(2, "m")]);
        bed.state.tick(Instant::now());
        assert_eq!(bed.noted(), Vec::<PathBuf>::new());
        assert_eq!(bed.log(), []);
    }

    #[test]
    fn mount_points_are_unescaped() {
        let mounts = parse_mounts(b"36 35 98:0 / /a\\040b\\134c rw master:1 - ext3 dev rw\nbad\n");
        assert_eq!(mounts.len(), 1);
        assert_eq!(mounts[0].point, PathBuf::from("/a b\\c"));
        assert_eq!(mounts[0].kind, "ext3");
    }

    /// Waits until every path of `expected` was handed over, itself or with a folder above it.
    fn expect_changed(watcher: &LibraryWatcher, expected: &[&Path]) {
        let deadline = Instant::now() + LIMIT;
        let mut missing: Vec<&Path> = expected.to_vec();
        while !missing.is_empty() {
            match watcher.events.recv_deadline(deadline) {
                Ok(WatchEvent::Changed(changes)) => {
                    missing.retain(|e| !changes.paths.iter().any(|p| e.starts_with(p)));
                }
                other => panic!("waiting for {missing:?}: {other:?}"),
            }
        }
    }

    fn settle(watcher: &LibraryWatcher) {
        while watcher
            .events
            .recv_timeout(Duration::from_millis(500))
            .is_ok()
        {}
    }

    fn ready(watcher: &LibraryWatcher) {
        assert_eq!(watcher.events.recv_timeout(LIMIT), Ok(WatchEvent::Ready));
    }

    #[test]
    fn real_files_are_handed_over() {
        let dir = test_dir("watch-real");
        let (m, outside) = (dir.join("m"), dir.join("outside"));
        fs::create_dir_all(m.join("target")).unwrap();
        fs::create_dir_all(outside.join("album/cd1")).unwrap();
        write_wav(&outside.join("a.wav"), 10);
        write_wav(&outside.join("album/cd1/b.wav"), 10);
        let watcher = start_fast(vec![m.clone()]);
        ready(&watcher);

        fs::copy(outside.join("a.wav"), m.join("a.wav")).unwrap();
        expect_changed(&watcher, &[&m.join("a.wav")]);

        fs::rename(m.join("a.wav"), m.join("c.wav")).unwrap();
        expect_changed(&watcher, &[&m.join("a.wav"), &m.join("c.wav")]);

        fs::rename(outside.join("album"), m.join("album")).unwrap();
        expect_changed(&watcher, &[&m.join("album")]);
        settle(&watcher);
        write_wav(&m.join("album/cd1/later.wav"), 10);
        expect_changed(&watcher, &[&m.join("album/cd1/later.wav")]);

        fs::create_dir_all(m.join("new/inner")).unwrap();
        write_wav(&m.join("new/inner/d.wav"), 10);
        expect_changed(&watcher, &[&m.join("new/inner/d.wav")]);
        settle(&watcher);
        write_wav(&m.join("new/inner/e.wav"), 10);
        expect_changed(&watcher, &[&m.join("new/inner/e.wav")]);

        fs::remove_dir_all(m.join("new")).unwrap();
        fs::create_dir_all(m.join("new")).unwrap();
        expect_changed(&watcher, &[&m.join("new")]);
        settle(&watcher);
        write_wav(&m.join("new/f.wav"), 10);
        expect_changed(&watcher, &[&m.join("new/f.wav")]);

        symlink(m.join("target"), m.join("link")).unwrap();
        expect_changed(&watcher, &[&m.join("link")]);
        fs::remove_file(m.join("link")).unwrap();
        expect_changed(&watcher, &[&m.join("link")]);
        settle(&watcher);
        write_wav(&m.join("target/g.wav"), 10);
        expect_changed(&watcher, &[&m.join("target/g.wav")]);
        settle(&watcher);

        fs::read(m.join("c.wav")).unwrap();
        fs::read_dir(m.join("album")).unwrap().count();
        assert_eq!(
            watcher.events.recv_timeout(Duration::from_millis(500)),
            Err(crossbeam_channel::RecvTimeoutError::Timeout)
        );
    }

    /// What the kernel reports of a deleted file, a removed folder and a folder moved out, each
    /// watched itself.
    #[test]
    fn real_files_are_seen_leaving() {
        let dir = test_dir("watch-real-left");
        let m = dir.join("m");
        for folder in ["bare", "full", "moved"] {
            fs::create_dir_all(m.join(folder)).unwrap();
        }
        write_wav(&m.join("a.wav"), 10);
        write_wav(&m.join("full/b.wav"), 10);
        let watcher = start_fast(vec![m.clone()]);
        ready(&watcher);
        // One removal may come in several batches: all since the start count together.
        let (mut paths, mut left) = (BTreeSet::new(), BTreeSet::new());
        let mut wait = |gone: &Path, all_left: &[&Path]| {
            let deadline = Instant::now() + LIMIT;
            while !(paths.contains(gone) && all_left.iter().all(|p| left.contains(*p))) {
                match watcher.events.recv_deadline(deadline) {
                    Ok(WatchEvent::Changed(changes)) => {
                        paths.extend(changes.paths);
                        left.extend(changes.left);
                    }
                    other => panic!("waiting for {gone:?} and {all_left:?}: {other:?}"),
                }
            }
            let want: BTreeSet<PathBuf> = all_left.iter().map(|p| p.to_path_buf()).collect();
            assert_eq!(left, want);
        };
        let [a, bare, full, b, moved] =
            ["a.wav", "bare", "full", "full/b.wav", "moved"].map(|p| m.join(p));

        fs::remove_file(&a).unwrap();
        wait(&a, &[&a]);
        // As the folder of a drive that is away.
        fs::remove_dir(&bare).unwrap();
        wait(&bare, &[&a]);
        fs::remove_dir_all(&full).unwrap();
        wait(&full, &[&a, &b]);
        fs::rename(&moved, dir.join("moved")).unwrap();
        wait(&moved, &[&a, &b, &moved]);
        let told = BTreeSet::from([a, bare, full, b, moved]);
        assert!(paths.is_subset(&told), "{paths:?}");
    }

    #[test]
    fn key_check_a_file_that_leaves_is_told_while_others_change() {
        let dir = test_dir("watch-keycheck-busy");
        let [gone, stays, busy] = ["gone.wav", "stays.wav", "busy.wav"].map(|p| dir.join(p));
        for file in [&gone, &stays, &busy] {
            write_wav(file, 10);
        }
        let watcher = start_fast(vec![dir.clone()]);
        ready(&watcher);
        // Changes are under way when the file leaves.
        for _ in 0..5 {
            write_wav(&busy, 10);
            std::thread::sleep(Duration::from_millis(20));
        }
        fs::remove_file(&gone).unwrap();
        let mut left = Vec::new();
        let deadline = Instant::now() + LIMIT;
        while left.is_empty() {
            assert!(Instant::now() < deadline, "nothing was told as leaving");
            write_wav(&busy, 10);
            match watcher.events.recv_timeout(Duration::from_millis(20)) {
                Ok(WatchEvent::Changed(changes)) => left.extend(changes.left),
                Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(left, [gone]);
    }

    #[test]
    fn the_owner_never_waits_for_the_thread() {
        let dir = test_dir("watch-hang");
        let (entered_tx, entered) = unbounded();
        let (release, released) = unbounded::<()>();
        let mounts = move || {
            let _ = entered_tx.send(());
            let _ = released.recv();
            Ok(Vec::new())
        };
        // The owner, on its own thread: while `release` is held, the watcher's thread is stuck.
        let (done_tx, done) = unbounded();
        let stuck = entered.clone();
        std::thread::spawn(move || {
            let watcher = start_with(
                vec![dir.clone()],
                egui::Context::default(),
                Times::default(),
                mounts,
            )
            .unwrap();
            stuck.recv_timeout(LIMIT).unwrap();
            watcher.set_roots(vec![dir]);
            drop(watcher);
            done_tx.send(())
        });
        done.recv_timeout(LIMIT * 2)
            .expect("the owner waited for the watcher's thread");
        drop(release);
        // The thread ends and drops the reader with its sender.
        assert_eq!(
            entered.recv_timeout(LIMIT),
            Err(crossbeam_channel::RecvTimeoutError::Disconnected)
        );
    }

    #[test]
    fn start_reports_ready_and_the_fake_takes_roots() {
        let dir = test_dir("watch-start");
        let watcher = start(vec![dir.clone()], egui::Context::default()).unwrap();
        ready(&watcher);

        let (watcher, events, roots) = fake();
        watcher.set_roots(vec![dir.clone()]);
        events.send(WatchEvent::Ready).unwrap();
        assert_eq!(roots.try_recv(), Ok(vec![dir]));
        ready(&watcher);
    }
}
