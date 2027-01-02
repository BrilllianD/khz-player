//! Background library scan: walk roots, read changed files, prune missing ones.

use std::collections::{BTreeSet, HashMap};
use std::io::ErrorKind;
use std::ops::Bound;
use std::path::{Path, PathBuf};

use walkdir::WalkDir;

use super::{Meta, Track, db, tags};
use crate::job::{self, Job, Terminal};
use crate::paths::{config_folder, expand_roots, expand_tilde, is_below};

const BATCH: usize = 200;

#[derive(Debug)]
pub enum ScanEvent {
    Progress {
        done: usize,
        total: usize,
    },
    Done {
        tracks: Vec<Track>,
        updated: usize,
        removed: usize,
        /// Walk problems; the affected roots kept their tracks.
        errors: Vec<String>,
    },
    Error(String),
}

impl Terminal for ScanEvent {
    fn is_terminal(&self) -> bool {
        matches!(self, ScanEvent::Done { .. } | ScanEvent::Error(_))
    }
}

/// What a scan reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanRequest {
    /// Every file under every root; `force` ignores the stamps.
    Full { force: bool },
    /// Only what changed at these files and folders.
    Paths(Changes),
}

/// What changed in the music folders.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Changes {
    /// Files and folders that are new, changed or gone.
    pub paths: Vec<PathBuf>,
    /// Those seen leaving: the file was deleted, or the file or folder renamed away. What is
    /// missing for another reason may be on a drive that is away.
    pub left: Vec<PathBuf>,
    /// Every path found on disk since the last report, also when it is missing again by now or
    /// `paths` names only a folder above it. For a request that still waits, see `extend`.
    pub found: Vec<PathBuf>,
}

impl Changes {
    /// Adds what was reported after these. What was found since then is no longer known to have
    /// left, see `Left::found`.
    pub fn extend(&mut self, later: Self) {
        let mut left: Left = std::mem::take(&mut self.left).into_iter().collect();
        for path in &later.found {
            left.found(path);
        }
        for path in later.left {
            left.add(path);
        }
        self.left = left.into_iter().collect();
        self.paths.extend(later.paths);
    }
}

/// Paths seen leaving of which nothing was found since.
#[derive(Debug, Default)]
pub(crate) struct Left(BTreeSet<PathBuf>);

impl Left {
    pub(crate) fn add(&mut self, path: PathBuf) {
        self.0.insert(path);
    }

    /// Something is at `path`: nothing at it, under it or above it is known to have left any
    /// more.
    pub(crate) fn found(&mut self, path: &Path) {
        let from = (Bound::Included(path), Bound::Unbounded);
        // Sorted, so what lies under `path` follows it at once.
        let under: Vec<PathBuf> = self
            .0
            .range::<Path, _>(from)
            .take_while(|below| below.starts_with(path))
            .cloned()
            .collect();
        for below in under {
            self.0.remove(&below);
        }
        for above in path.ancestors().skip(1) {
            self.0.remove(above);
        }
    }

    pub(crate) fn contains(&self, path: &Path) -> bool {
        self.0.contains(path)
    }

    pub(crate) fn retain(&mut self, mut keep: impl FnMut(&Path) -> bool) {
        self.0.retain(|path| keep(path));
    }
}

impl FromIterator<PathBuf> for Left {
    fn from_iter<I: IntoIterator<Item = PathBuf>>(paths: I) -> Self {
        Self(paths.into_iter().collect())
    }
}

impl IntoIterator for Left {
    type Item = PathBuf;
    type IntoIter = std::collections::btree_set::IntoIter<PathBuf>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

#[cfg(test)]
impl From<Vec<PathBuf>> for Changes {
    fn from(paths: Vec<PathBuf>) -> Self {
        Self {
            paths,
            ..Self::default()
        }
    }
}

pub fn start(
    roots: Vec<PathBuf>,
    db_path: PathBuf,
    request: ScanRequest,
    repaint: egui::Context,
) -> Job<ScanEvent> {
    job::spawn("library-scan", repaint, move |sink, _cancel| {
        let send = |ev| sink.send(ev);
        let done = match request {
            ScanRequest::Full { force } => scan(&roots, &db_path, force, &send),
            ScanRequest::Paths(changes) => scan_paths(&roots, &db_path, &changes, &send),
        };
        match done {
            Ok(ev) => sink.send(ev),
            Err(e) => sink.send(ScanEvent::Error(format!("{e:#}"))),
        }
    })
}

/// Result of walking one library root.
pub(super) struct RootWalk {
    pub(super) files: Vec<PathBuf>,
    pub(super) errors: Vec<String>,
    /// Paths of the walk errors that carry one; rows at or under them are kept.
    error_paths: Vec<PathBuf>,
}

impl RootWalk {
    /// A root that looks empty, or has a walk error without a path, keeps its tracks.
    fn prunable(&self) -> bool {
        !self.files.is_empty() && self.error_paths.len() == self.errors.len()
    }
}

/// Folders a walk or probe started in, on this thread; the call empties the list.
#[cfg(test)]
fn walks() -> Vec<PathBuf> {
    WALKS.take()
}

#[cfg(test)]
thread_local! {
    static WALKS: std::cell::RefCell<Vec<PathBuf>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn walk_root(root: &Path) -> RootWalk {
    walk_dir(root, &[], &|| false)
}

/// Walks `dir`; `above` holds the canonical paths of the folders over it, and a link to one of
/// them is not followed. `cancel` is asked before each entry; when true, the walk ends there.
pub(super) fn walk_dir(dir: &Path, above: &[PathBuf], cancel: &dyn Fn() -> bool) -> RootWalk {
    #[cfg(test)]
    WALKS.with_borrow_mut(|w| w.push(dir.to_path_buf()));
    let mut walk = RootWalk {
        files: Vec::new(),
        errors: Vec::new(),
        error_paths: Vec::new(),
    };
    let mut entries = WalkDir::new(dir).follow_links(true).into_iter();
    while let Some(entry) = entries.next() {
        if cancel() {
            break;
        }
        match entry {
            // A full scan reports such a link as a loop too.
            Ok(e)
                if e.path_is_symlink()
                    && e.file_type().is_dir()
                    && leads_above(e.path(), above) =>
            {
                let error = format!(
                    "File system loop found: {} points to a folder above it",
                    e.path().display()
                );
                tracing::warn!("scan walk: {error}");
                walk.error_paths.push(e.path().to_path_buf());
                walk.errors.push(error);
                entries.skip_current_dir();
            }
            Ok(e) if e.file_type().is_file() && tags::is_audio(e.path()) => {
                walk.files.push(e.into_path());
            }
            Ok(_) => {}
            Err(e) => {
                tracing::warn!("scan walk: {e}");
                if let Some(p) = e.path() {
                    walk.error_paths.push(p.to_path_buf());
                }
                walk.errors.push(e.to_string());
            }
        }
    }
    walk
}

/// Whether `path`, followed, is one of the folders of `above`; the caller checks that it is a
/// link to a folder.
pub(crate) fn leads_above(path: &Path, above: &[PathBuf]) -> bool {
    std::fs::canonicalize(path).is_ok_and(|c| above.contains(&c))
}

/// The canonical paths of the folders over `path`, up to and with `root`.
pub(crate) fn folders_above(path: &Path, root: &Path) -> Vec<PathBuf> {
    path.ancestors()
        .skip(1)
        .take_while(|dir| dir.starts_with(root))
        .filter_map(|dir| std::fs::canonicalize(dir).ok())
        .collect()
}

/// Writes one scan result; returns 1 when a row was updated.
fn apply_read(
    tx: &rusqlite::Transaction<'_>,
    path: &Path,
    track: &Option<Track>,
) -> rusqlite::Result<usize> {
    match track {
        None => db::mark_seen(tx, path).map(|()| 0),
        // Vanished since the walk: keep any old row, stamp it stale so the next scan re-reads
        // it (a forced re-read is not lost) or prunes it.
        Some(t) if t.meta == Meta::Missing => db::mark_seen_stale(tx, path).map(|()| 0),
        Some(t) => db::upsert_track(tx, t).map(|()| 1),
    }
}

/// What a scan found on disk, before anything is stored.
#[derive(Default)]
struct Found {
    files: Vec<PathBuf>,
    /// Rows at and under these go unless this scan sees them.
    prune: Vec<PathBuf>,
    /// Rows at and under these stay.
    keep: Vec<PathBuf>,
    /// Folders of the listed audio files that are on disk.
    beside: BTreeSet<PathBuf>,
    /// Paths that were seen leaving and are still missing.
    left: Vec<PathBuf>,
    /// Rows that go even where `keep` covers them.
    dropped: Vec<PathBuf>,
    errors: Vec<String>,
}

fn find_roots(roots: &[PathBuf]) -> Found {
    let mut found = Found::default();
    for root in roots {
        let walk = walk_root(root);
        if walk.prunable() {
            found.prune.push(root.clone());
            // Walk-error paths inside a pruned root are re-marked seen (G3.9).
            found.keep.extend(walk.error_paths);
        } else {
            found.keep.push(root.clone());
            if walk.errors.is_empty() {
                found.errors.push(format!(
                    "{}: no audio files found, kept its tracks",
                    root.display()
                ));
            }
        }
        found.errors.extend(walk.errors);
        found.files.extend(walk.files);
    }
    found
}

/// Reads the changed files of `found` and removes the rows that are gone; returns
/// `(updated, removed)`.
fn store(
    conn: &mut rusqlite::Connection,
    found: &mut Found,
    force: bool,
    send: &dyn Fn(ScanEvent),
) -> anyhow::Result<(usize, usize)> {
    found.files.sort();
    found.files.dedup();
    let total = found.files.len();
    send(ScanEvent::Progress { done: 0, total });

    let known = db::stamps(conn)?;
    let tx = conn.transaction()?;
    db::clear_seen(&tx, &found.prune)?;
    db::mark_seen_under(&tx, &found.keep)?;
    db::mark_unseen(&tx, &found.dropped)?;
    tx.commit()?;
    let mut updated = 0;
    // Tags are read before the transaction so the write lock is held only for the inserts.
    for (i, batch) in found.files.chunks(BATCH).enumerate() {
        let work: Vec<Option<Track>> = batch
            .iter()
            .map(|path| {
                if !force
                    && tags::file_stamp(path)
                        .is_some_and(|s| known.get(path.as_os_str()) == Some(&s))
                {
                    None
                } else {
                    Some(tags::read(path))
                }
            })
            .collect();
        let tx = conn.transaction()?;
        for (path, track) in batch.iter().zip(&work) {
            updated += apply_read(&tx, path, track)?;
        }
        tx.commit()?;
        send(ScanEvent::Progress {
            done: (i * BATCH + batch.len()).min(total),
            total,
        });
    }
    let removed = db::delete_unseen(conn)?;
    Ok((updated, removed))
}

/// The written roots whose spelling differs from the folder the config resolves them to. Only one
/// `/` is cut at the end for the comparison, because rows stored by 0.9.1 below such a folder
/// carry its slashes.
fn old_spellings(written: &[PathBuf]) -> Vec<PathBuf> {
    use std::ffi::OsString;
    use std::os::unix::ffi::{OsStrExt, OsStringExt};

    let mut out = Vec::new();
    for root in written {
        let bytes = expand_tilde(root).into_os_string().into_vec();
        let mut cut = bytes.clone();
        if cut.len() > 1 && cut.ends_with(b"/") {
            cut.pop();
        }
        let old = PathBuf::from(OsString::from_vec(bytes));
        let cut = PathBuf::from(OsString::from_vec(cut));
        if cut.as_os_str().as_bytes() != config_folder(root).as_os_str().as_bytes() {
            out.push(old);
        }
    }
    out
}

fn scan(
    roots: &[PathBuf],
    db_path: &std::path::Path,
    force: bool,
    send: &dyn Fn(ScanEvent),
) -> anyhow::Result<ScanEvent> {
    let started = std::time::Instant::now();
    let old = old_spellings(roots);
    let roots = &expand_roots(roots);
    let mut conn = db::open(db_path)?;
    // Stays set when the scan does not reach its end.
    db::set_open_scan(&conn, Some(force))?;
    let mut found = find_roots(roots);
    found.keep.extend(old.iter().cloned());
    let (updated, mut removed) = store(&mut conn, &mut found, force, send)?;
    if !found.prune.is_empty() {
        let all: Vec<PathBuf> = roots.iter().chain(&old).cloned().collect();
        removed += db::delete_outside_roots(&conn, &all)?;
    }
    let tracks = db::load_tracks(&conn)?;
    tracing::info!(
        "library scan: {} files, {updated} updated, {removed} removed, {} walk problems in {:.1}s",
        found.files.len(),
        found.errors.len(),
        started.elapsed().as_secs_f32()
    );
    db::set_open_scan(&conn, None)?;
    Ok(ScanEvent::Done {
        tracks,
        updated,
        removed,
        errors: found.errors,
    })
}

/// Reads only what changed at the paths of `changes`; no root is walked unless it is listed.
fn scan_paths(
    roots: &[PathBuf],
    db_path: &Path,
    changes: &Changes,
    send: &dyn Fn(ScanEvent),
) -> anyhow::Result<ScanEvent> {
    let started = std::time::Instant::now();
    let old = old_spellings(roots);
    let roots = &expand_roots(roots);
    let mut conn = db::open(db_path)?;
    let mut found = find_paths(roots, changes);
    found.keep.extend(old.iter().cloned());
    let all: Vec<PathBuf> = roots.iter().chain(&old).cloned().collect();
    for folder in &found.beside {
        found.prune.extend(missing_in(&conn, roots, folder)?);
    }
    for path in &found.left {
        found.dropped.extend(rows_left(&conn, &all, path)?);
    }
    let (updated, removed) = store(&mut conn, &mut found, false, send)?;
    let tracks = db::load_tracks(&conn)?;
    tracing::info!(
        "library scan of {} paths: {} files, {updated} updated, {removed} removed, {} walk problems in {:.1}s",
        changes.paths.len(),
        found.files.len(),
        found.errors.len(),
        started.elapsed().as_secs_f32()
    );
    Ok(ScanEvent::Done {
        tracks,
        updated,
        removed,
        errors: found.errors,
    })
}

/// The rows of files directly in `folder` that are gone from disk. A folder that cannot be read,
/// or lies below one, gives none, as a full scan keeps its rows.
fn missing_in(
    conn: &rusqlite::Connection,
    roots: &[PathBuf],
    folder: &Path,
) -> rusqlite::Result<Vec<PathBuf>> {
    let Some((_, root)) = under_root(roots, folder) else {
        return Ok(Vec::new());
    };
    let unreadable = folder
        .ancestors()
        .take_while(|dir| dir.starts_with(root))
        .any(|dir| std::fs::read_dir(dir).is_err());
    if unreadable {
        return Ok(Vec::new());
    }
    let mut rows = db::paths_under(conn, folder)?;
    rows.retain(|row| row.parent() == Some(folder) && missing(row));
    Ok(rows)
}

/// The missing rows at and under `path`, which was seen leaving. Those under a root inside it
/// stay: that root may be a drive of its own.
fn rows_left(
    conn: &rusqlite::Connection,
    roots: &[PathBuf],
    path: &Path,
) -> rusqlite::Result<Vec<PathBuf>> {
    let inside: Vec<&PathBuf> = roots.iter().filter(|root| root.starts_with(path)).collect();
    let mut rows = db::paths_under(conn, path)?;
    rows.push(path.to_path_buf());
    rows.retain(|row| !inside.iter().any(|root| row.starts_with(root)) && missing(row));
    Ok(rows)
}

/// Whether nothing is at `path`, not even a link that leads nowhere.
pub(crate) fn missing(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_err_and(|e| e.kind() == ErrorKind::NotFound)
}

/// `path` spelled as a full scan of its deepest root spells it, with that root; `None` outside
/// every root.
pub(crate) fn under_root<'a>(roots: &'a [PathBuf], path: &Path) -> Option<(PathBuf, &'a Path)> {
    let root = roots
        .iter()
        .filter(|root| is_below(path, root))
        .max_by_key(|root| root.components().count())?;
    let rest = path.strip_prefix(root).ok()?;
    let mut spelled = root.clone();
    spelled.extend(rest.components());
    Some((spelled, root))
}

/// `path` as `under_root` spells it, when it can have left: missing, in a root, no root itself.
pub(crate) fn can_leave(roots: &[PathBuf], path: &Path) -> Option<PathBuf> {
    let (path, root) = under_root(roots, path)?;
    (path != root && missing(&path)).then_some(path)
}

fn find_paths(roots: &[PathBuf], changes: &Changes) -> Found {
    let left: BTreeSet<PathBuf> = changes
        .left
        .iter()
        .filter_map(|path| can_leave(roots, path))
        .collect();
    let mut paths: Vec<(PathBuf, &Path)> = changes
        .paths
        .iter()
        .filter_map(|path| under_root(roots, path))
        .collect();
    paths.sort();
    // Sorted, so what lies under a kept path follows it.
    paths.dedup_by(|next, kept| next.0.starts_with(&kept.0));

    let mut found = Found::default();
    let mut probed = HashMap::new();
    for (path, root) in &paths {
        if left.contains(path) {
            continue;
        }
        match std::fs::symlink_metadata(path) {
            Err(e) if e.kind() == ErrorKind::NotFound => {
                if gone(path, root, &mut probed) {
                    found.prune.push(path.clone());
                } else {
                    tracing::info!("scan: {} is missing, kept its tracks", path.display());
                    found.keep.push(path.clone());
                }
                continue;
            }
            Err(e) => {
                tracing::warn!("scan: {}: {e}", path.display());
                found.keep.push(path.clone());
                continue;
            }
            Ok(_) => {}
        }
        match std::fs::metadata(path) {
            Err(e) => {
                tracing::warn!("scan: {}: {e}", path.display());
                found.keep.push(path.clone());
            }
            Ok(m) if m.is_dir() => {
                let walk = walk_dir(path, &folders_above(path, root), &|| false);
                if walk.prunable() {
                    found.prune.push(path.clone());
                    found.keep.extend(walk.error_paths);
                } else if walk.errors.is_empty() {
                    tracing::debug!("scan: {}: no audio files, kept its tracks", path.display());
                }
                found.errors.extend(walk.errors);
                found.files.extend(walk.files);
            }
            Ok(m) if m.is_file() && tags::is_audio(path) => {
                found.files.push(path.clone());
                // A root that is itself a file has its folder outside the root.
                if let Some(folder) = path.parent().filter(|folder| folder.starts_with(root)) {
                    found.beside.insert(folder.to_path_buf());
                }
            }
            Ok(_) => {}
        }
    }
    // A root inside a listed folder that shows no file may be a drive that is away.
    for root in roots {
        let inside = paths
            .iter()
            .any(|(path, _)| root != path && root.starts_with(path));
        if inside && !found.files.iter().any(|file| file.starts_with(root)) {
            found.keep.push(root.clone());
        }
    }
    found.left = left.into_iter().collect();
    found
}

/// Whether the rows of the missing `path` may go: the nearest folder above it that still exists,
/// not above `root`, has an audio file. A missing root, or an unreadable folder, keeps them.
fn gone(path: &Path, root: &Path, probed: &mut HashMap<PathBuf, bool>) -> bool {
    if path == root {
        return false;
    }
    for dir in path.ancestors().skip(1) {
        match std::fs::symlink_metadata(dir) {
            Ok(_) => {
                return *probed
                    .entry(dir.to_path_buf())
                    .or_insert_with(|| probe(dir));
            }
            Err(e) if e.kind() == ErrorKind::NotFound && dir != root => {}
            Err(_) => return false,
        }
    }
    false
}

/// Whether `dir` reads without error up to its first audio file.
fn probe(dir: &Path) -> bool {
    #[cfg(test)]
    WALKS.with_borrow_mut(|w| w.push(dir.to_path_buf()));
    for entry in WalkDir::new(dir).follow_links(true) {
        match entry {
            Ok(e) if e.file_type().is_file() && tags::is_audio(e.path()) => return true,
            Ok(_) => {}
            Err(e) => {
                tracing::warn!("scan probe: {e}");
                return false;
            }
        }
    }
    false
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Silent 8 kHz mono 16-bit WAV.
    pub(crate) fn write_wav(path: &std::path::Path, frames: u32) {
        write_wav_rate(path, frames, 8000);
    }

    /// Silent mono 16-bit WAV at `rate` Hz.
    pub(crate) fn write_wav_rate(path: &std::path::Path, frames: u32, rate: u32) {
        let data_len = frames * 2;
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + data_len).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes()); // PCM
        b.extend_from_slice(&1u16.to_le_bytes()); // mono
        b.extend_from_slice(&rate.to_le_bytes());
        b.extend_from_slice(&(rate * 2).to_le_bytes()); // byte rate
        b.extend_from_slice(&2u16.to_le_bytes());
        b.extend_from_slice(&16u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&data_len.to_le_bytes());
        b.resize(b.len() + data_len as usize, 0);
        std::fs::write(path, b).unwrap();
    }

    /// Silent 8 kHz mono 16-bit AIFF (big-endian, 54-byte header).
    pub(crate) fn write_aiff(path: &std::path::Path, frames: u32) {
        let rate: u32 = 8000;
        let data_len = frames * 2;
        let mut b = Vec::new();
        b.extend_from_slice(b"FORM");
        b.extend_from_slice(&(46 + data_len).to_be_bytes());
        b.extend_from_slice(b"AIFFCOMM");
        b.extend_from_slice(&18u32.to_be_bytes());
        b.extend_from_slice(&1u16.to_be_bytes()); // mono
        b.extend_from_slice(&frames.to_be_bytes());
        b.extend_from_slice(&16u16.to_be_bytes());
        // Sample rate as an 80-bit IEEE extended float.
        let e = 31 - rate.leading_zeros();
        b.extend_from_slice(&(16383 + e as u16).to_be_bytes());
        b.extend_from_slice(&((rate as u64) << (63 - e)).to_be_bytes());
        b.extend_from_slice(b"SSND");
        b.extend_from_slice(&(8 + data_len).to_be_bytes());
        b.extend_from_slice(&[0; 8]); // offset, block size
        b.resize(b.len() + data_len as usize, 0);
        std::fs::write(path, b).unwrap();
    }

    fn run(root: &std::path::Path, db: &std::path::Path) -> (usize, usize, usize) {
        match scan(&[root.to_path_buf()], db, false, &|_| {}).unwrap() {
            ScanEvent::Done {
                tracks,
                updated,
                removed,
                ..
            } => (tracks.len(), updated, removed),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn non_utf8_file_name_is_scanned_once() {
        use std::os::unix::ffi::OsStrExt;
        let dir = crate::config::test_dir("scan-non-utf8");
        let music = dir.join("music");
        std::fs::create_dir_all(&music).unwrap();
        let db = dir.join("lib.db");
        write_wav(
            &music.join(std::ffi::OsStr::from_bytes(b"bad\xff.wav")),
            8000,
        );
        assert_eq!(run(&music, &db), (1, 1, 0));
        assert_eq!(run(&music, &db), (1, 0, 0));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn incremental_rescan() {
        let dir = crate::config::test_dir("scan-incremental");
        let music = dir.join("music");
        std::fs::create_dir_all(music.join("sub")).unwrap();
        let db = dir.join("lib.db");
        write_wav(&music.join("a.wav"), 8000);
        write_wav(&music.join("sub/b.wav"), 16000);
        std::fs::write(music.join("notes.txt"), "x").unwrap();

        assert_eq!(run(&music, &db), (2, 2, 0));
        assert_eq!(run(&music, &db), (2, 0, 0));

        // Changed size => re-read only that file.
        write_wav(&music.join("a.wav"), 4000);
        assert_eq!(run(&music, &db), (2, 1, 0));

        std::fs::remove_file(music.join("sub/b.wav")).unwrap();
        assert_eq!(run(&music, &db), (1, 0, 1));

        let conn = db::open(&db).unwrap();
        let t = &db::load_tracks(&conn).unwrap()[0];
        assert_eq!(t.duration_ms, Some(500));
        assert_eq!(t.display_title(), "a");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn v6_migration_forces_rescan() {
        let dir = crate::config::test_dir("scan-v6");
        let music = dir.join("music");
        std::fs::create_dir_all(&music).unwrap();
        let db = dir.join("lib.db");
        let wav = music.join("a.wav");
        write_wav(&wav, 8000);
        // An old file stamp so the rescan's `added_at` differs from the insert time.
        let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_600_000_000);
        std::fs::File::options()
            .write(true)
            .open(&wav)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(old))
            .unwrap();
        db::write_v5_db(&db, &wav, tags::file_stamp(&wav).unwrap());
        assert_eq!(run(&music, &db), (1, 1, 0));
        let conn = db::open(&db).unwrap();
        let t = &db::load_tracks(&conn).unwrap()[0];
        assert_eq!(t.display_title(), "a");
        assert_eq!(t.added_at, Some(tags::file_stamp(&wav).unwrap().0));
        drop(conn);
        assert_eq!(run(&music, &db), (1, 0, 0));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn prunable_rules() {
        let f = || vec![PathBuf::from("a.wav")];
        let e = || vec!["boom".to_string()];
        let walk = |files, errors, error_paths| RootWalk {
            files,
            errors,
            error_paths,
        };
        assert!(walk(f(), vec![], vec![]).prunable());
        assert!(!walk(vec![], vec![], vec![]).prunable());
        assert!(walk(f(), e(), vec!["x".into()]).prunable());
        assert!(!walk(f(), e(), vec![]).prunable());
    }

    #[test]
    fn what_left_is_freed_at_under_and_above_what_is_found() {
        const ALL: &[&str] = &["/m", "/m/a", "/m/a/1.wav", "/m/ab", "/m/b/2.wav"];
        let cases: [(&str, &[&str]); 5] = [
            // At it, with what lies under and above; `/m/ab` is beside `/m/a`.
            ("/m/a", &["/m/ab", "/m/b/2.wav"]),
            ("/m/a/1.wav", &["/m/ab", "/m/b/2.wav"]),
            // Above it.
            ("/m/a/2.wav", &["/m/a/1.wav", "/m/ab", "/m/b/2.wav"]),
            // Under it.
            ("/m/b", &["/m/a", "/m/a/1.wav", "/m/ab"]),
            ("/other", ALL),
        ];
        for (found, want) in cases {
            let mut left: Left = ALL.iter().map(PathBuf::from).collect();
            left.found(Path::new(found));
            for path in ALL {
                let kept = want.contains(path);
                assert_eq!(left.contains(Path::new(path)), kept, "{found}: {path}");
            }
            let want: Vec<PathBuf> = want.iter().map(PathBuf::from).collect();
            assert_eq!(left.into_iter().collect::<Vec<_>>(), want, "{found}");
        }

        // Left, found, left again.
        let mut left = Left::default();
        left.add("/m/a".into());
        left.found(Path::new("/m/a"));
        assert!(!left.contains(Path::new("/m/a")));
        left.add("/m/a".into());
        left.retain(|path| path.starts_with("/m"));
        assert!(left.contains(Path::new("/m/a")));
        left.retain(|_| false);
        assert!(!left.contains(Path::new("/m/a")));
    }

    #[test]
    fn only_a_missing_path_in_a_root_that_is_no_root_can_leave() {
        let dir = crate::config::test_dir("scan-can-leave");
        let music = dir.join("music");
        std::fs::create_dir_all(&music).unwrap();
        write_wav(&music.join("here.wav"), 10);
        let roots = [music.clone(), music.join("gone/drive")];
        let gone = music.join("gone");
        assert_eq!(can_leave(&roots, &gone), Some(gone.clone()));
        // It is there, it is a root, it is in no root.
        assert_eq!(can_leave(&roots, &music.join("here.wav")), None);
        assert_eq!(can_leave(&roots, &music.join("gone/drive")), None);
        assert_eq!(can_leave(&roots, &dir.join("other.wav")), None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn under_root_rule() {
        let roots = [
            PathBuf::from("/m"),
            PathBuf::from("/m/a"),
            PathBuf::from("/m/a/../b"),
            PathBuf::new(),
            PathBuf::from("M"),
        ];
        let check = |path: &str, want: Option<&str>| {
            let got = under_root(&roots, Path::new(path));
            assert_eq!(
                got.as_ref().map(|(_, root)| *root),
                want.map(Path::new),
                "{path}"
            );
        };
        check("/m/x", Some("/m"));
        check("/m/a", Some("/m/a"));
        check("/m/a/x", Some("/m/a"));
        check("/m/ab/x", Some("/m"));
        check("/m/a/../b/x", Some("/m/a/../b"));
        check("M/x", Some("M"));
        check("/m/a/../x", None);
        check("/n/x", None);
        check("x", None);
    }

    #[test]
    fn a_folder_written_in_any_way_loses_no_row() {
        use std::ffi::OsString;

        let dir = crate::config::test_dir("scan-written-roots");
        let music = dir.join("music");
        let other = dir.join("other");
        std::fs::create_dir_all(&music).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        std::fs::create_dir_all(dir.join("far/away")).unwrap();
        std::os::unix::fs::symlink(dir.join("far/away"), dir.join("link")).unwrap();
        write_wav(&music.join("a.wav"), 800);
        write_wav(&other.join("o.wav"), 800);
        let d = dir.display();
        let written = [
            crate::paths::tests::relative(&music).display().to_string(),
            format!("{d}/other/../music"),
            format!("{d}/./music"),
            format!("{d}//music"),
            format!("{d}/gone"),
            "khz-test-no-such-folder".to_string(),
            format!("{d}/link/../away"),
            format!("{d}/music//"),
            format!("{d}/music///"),
        ];
        let base = tags::read(&music.join("a.wav"));
        let other_o = other.join("o.wav");
        let spelling = |p: &Path| p.as_os_str().to_os_string();
        let scan_done = |roots: &[PathBuf], db: &Path| {
            assert!(matches!(
                scan(roots, db, false, &|_| {}).unwrap(),
                ScanEvent::Done { .. }
            ));
        };
        let rows = |db: &Path| -> BTreeSet<OsString> {
            let conn = db::open(db).unwrap();
            db::load_tracks(&conn)
                .unwrap()
                .into_iter()
                .map(|t| spelling(&t.path))
                .collect()
        };
        for (i, w) in written.iter().enumerate() {
            let db = dir.join(format!("lib-{i}.db"));
            let conn = db::open(&db).unwrap();
            // As 0.9.1 stored them: no further `/` after one at the end.
            let below = if w.ends_with('/') {
                w.clone()
            } else {
                format!("{w}/")
            };
            for p in [
                PathBuf::from(format!("{below}sub/old.wav")),
                PathBuf::from(format!("{below}a.wav")),
                dir.join("removed/r.wav"),
            ] {
                let mut t = base.clone();
                t.path = p;
                db::upsert_one(&conn, &t).unwrap();
            }
            drop(conn);

            scan_done(&[PathBuf::from(w), other.clone()], &db);
            let mut want: BTreeSet<OsString> = BTreeSet::new();
            want.insert(OsString::from(format!("{below}sub/old.wav")));
            want.insert(OsString::from(format!("{below}a.wav")));
            want.insert(spelling(&other_o));
            // The first four ways and the last two are the folder `music`.
            let music_folder = config_folder(Path::new(w.as_str())) == music;
            if music_folder {
                want.insert(spelling(&music.join("a.wav")));
            }
            assert_eq!(rows(&db), want, "{w}");

            if music_folder {
                scan_done(&[music.clone(), other.clone()], &db);
                let want: BTreeSet<OsString> = [spelling(&music.join("a.wav")), spelling(&other_o)]
                    .into_iter()
                    .collect();
                assert_eq!(rows(&db), want, "plain {w}");
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_change_below_a_folder_keeps_rows_of_its_old_spelling() {
        use std::ffi::OsString;

        let dir = crate::config::test_dir("scan-old-spelling-paths");
        let music = dir.join("music");
        std::fs::create_dir_all(music.join("a")).unwrap();
        let db = dir.join("lib.db");
        write_wav(&music.join("a.wav"), 800);
        write_wav(&music.join("a/b.wav"), 800);
        let root = PathBuf::from(format!("{}/a/../", music.display()));
        let old_row = PathBuf::from(format!("{}/a/../a.wav", music.display()));
        let mut track = tags::read(&music.join("a.wav"));
        track.path = old_row.clone();
        let conn = db::open(&db).unwrap();
        db::upsert_one(&conn, &track).unwrap();
        drop(conn);

        let spelling = |p: &Path| p.as_os_str().to_os_string();
        let rows = |db: &Path| -> BTreeSet<OsString> {
            let conn = db::open(db).unwrap();
            db::load_tracks(&conn)
                .unwrap()
                .into_iter()
                .map(|t| spelling(&t.path))
                .collect()
        };
        let roots = [root];
        let (_, updated, removed) = run_changes(
            &dir,
            &roots,
            &db,
            &Changes {
                paths: vec![music.join("a")],
                ..Changes::default()
            },
        );
        assert_eq!((updated, removed), (1, 0));
        let want: BTreeSet<OsString> = [spelling(&old_row), spelling(&music.join("a/b.wav"))]
            .into_iter()
            .collect();
        assert_eq!(rows(&db), want);

        std::fs::remove_dir_all(music.join("a")).unwrap();
        let (_, updated, removed) = run_changes(
            &dir,
            &roots,
            &db,
            &Changes {
                left: vec![music.join("a")],
                ..Changes::default()
            },
        );
        assert_eq!((updated, removed), (0, 1));
        assert_eq!(
            rows(&db),
            [spelling(&old_row)].into_iter().collect::<BTreeSet<_>>()
        );

        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_folder_that_is_a_file_keeps_its_row() {
        let dir = crate::config::test_dir("scan-file-root");
        let file = dir.join("a.wav");
        write_wav(&file, 800);
        let db = dir.join("lib.db");
        assert_eq!(run(&file, &db), (1, 1, 0));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_missing_plain_row_below_a_slashed_folder_is_pruned() {
        let dir = crate::config::test_dir("scan-slash-prune");
        let music = dir.join("music");
        std::fs::create_dir_all(&music).unwrap();
        let db = dir.join("lib.db");
        write_wav(&music.join("a.wav"), 800);
        let mut track = tags::read(&music.join("a.wav"));
        track.path = music.join("gone.wav");
        let conn = db::open(&db).unwrap();
        db::upsert_one(&conn, &track).unwrap();
        drop(conn);
        let root = PathBuf::from(format!("{}/music//", dir.display()));
        match scan(&[root], &db, false, &|_| {}).unwrap() {
            ScanEvent::Done {
                tracks,
                updated,
                removed,
                ..
            } => {
                assert_eq!((tracks.len(), updated, removed), (1, 1, 1));
                assert_eq!(tracks[0].path, music.join("a.wav"));
            }
            other => panic!("{other:?}"),
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_slash_at_the_end_of_a_folder_still_prunes() {
        let dir = crate::config::test_dir("scan-slash");
        let db = dir.join("lib.db");
        write_wav(&dir.join("a.wav"), 800);
        write_wav(&dir.join("b.wav"), 800);
        let root = dir.join("");
        assert_eq!(run(&root, &db), (2, 2, 0));
        std::fs::remove_file(dir.join("b.wav")).unwrap();
        assert_eq!(run(&root, &db), (1, 0, 1));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn walk_missing_root_errors() {
        let dir = crate::config::test_dir("walk-missing");
        let walk = walk_root(&dir.join("nope"));
        assert_eq!(walk.errors.len(), 1);
        assert!(!walk.prunable());
        std::fs::remove_dir_all(dir).unwrap();
    }

    pub(crate) fn run_roots(roots: &[PathBuf], db: &Path) -> (usize, usize, usize, usize) {
        match scan(roots, db, false, &|_| {}).unwrap() {
            ScanEvent::Done {
                tracks,
                updated,
                removed,
                errors,
            } => (tracks.len(), updated, removed, errors.len()),
            other => panic!("{other:?}"),
        }
    }

    /// A scan of `list`: the row paths below `dir`, `updated` and `removed`.
    fn run_paths(
        dir: &Path,
        roots: &[PathBuf],
        db: &Path,
        list: &[PathBuf],
    ) -> (Vec<String>, usize, usize) {
        run_changes(dir, roots, db, &list.to_vec().into())
    }

    /// The same for `changes`.
    pub(crate) fn run_changes(
        dir: &Path,
        roots: &[PathBuf],
        db: &Path,
        changes: &Changes,
    ) -> (Vec<String>, usize, usize) {
        match scan_paths(roots, db, changes, &|_| {}).unwrap() {
            ScanEvent::Done {
                tracks,
                updated,
                removed,
                ..
            } => {
                let rows = tracks
                    .iter()
                    .map(|t| t.path.strip_prefix(dir).unwrap().display().to_string())
                    .collect();
                (rows, updated, removed)
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_link_upward_is_not_followed() {
        let dir = crate::config::test_dir("scan-link-upward");
        let music = dir.join("music");
        let boxed = music.join("box");
        std::fs::create_dir_all(&boxed).unwrap();
        let db = dir.join("lib.db");
        write_wav(&music.join("a.wav"), 800);
        write_wav(&boxed.join("b.wav"), 800);
        std::os::unix::fs::symlink(&music, boxed.join("up")).unwrap();
        let roots = [music.clone()];
        assert_eq!(run_roots(&roots, &db), (2, 2, 0, 1));
        let list = std::slice::from_ref(&boxed);
        let rows = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        assert_eq!(
            run_paths(&dir, &roots, &db, list),
            (rows(&["music/a.wav", "music/box/b.wav"]), 0, 0)
        );

        // A row under the link stays.
        let conn = db::open(&db).unwrap();
        let mut old = tags::read(&music.join("a.wav"));
        old.path = boxed.join("up/old.wav");
        db::upsert_one(&conn, &old).unwrap();
        drop(conn);
        assert_eq!(
            run_paths(&dir, &roots, &db, list),
            (
                rows(&["music/a.wav", "music/box/b.wav", "music/box/up/old.wav"]),
                0,
                0
            )
        );
    }

    #[test]
    fn a_scan_of_paths_follows_changes() {
        let dir = crate::config::test_dir("scan-paths-changes");
        let music = dir.join("music");
        let boxed = music.join("box");
        let crated = music.join("crate");
        std::fs::create_dir_all(&boxed).unwrap();
        let db = dir.join("lib.db");
        write_wav(&music.join("a.wav"), 800);
        write_wav(&boxed.join("b.wav"), 800);
        write_wav(&boxed.join("c.wav"), 800);
        std::fs::write(music.join("cover.txt"), "x").unwrap();
        write_wav(&dir.join("out.wav"), 800);
        let roots = [music.clone()];
        assert_eq!(run_roots(&roots, &db), (3, 3, 0, 0));
        walks();

        let size = |path: &Path| {
            let conn = db::open(&db).unwrap();
            db::get_track(&conn, path).unwrap().unwrap().size
        };
        let step = |stage: &str,
                    list: &[PathBuf],
                    rows: &[&str],
                    updated: usize,
                    removed: usize,
                    walked: &[&PathBuf]| {
            let got = run_paths(&dir, &roots, &db, list);
            let rows: Vec<String> = rows.iter().map(|n| n.to_string()).collect();
            assert_eq!(got, (rows, updated, removed), "{stage}");
            let walked: Vec<PathBuf> = walked.iter().map(|&p| p.clone()).collect();
            assert_eq!(walks(), walked, "{stage}");
        };

        write_wav(&music.join("n.wav"), 800);
        write_wav(&music.join("x.wav"), 800);
        let all = [
            "music/a.wav",
            "music/box/b.wav",
            "music/box/c.wav",
            "music/n.wav",
        ];
        let n = [music.join("n.wav")];
        step("new file", &n, &all, 1, 0, &[]);

        let a_size = size(&music.join("a.wav"));
        write_wav(&music.join("n.wav"), 1600);
        write_wav(&music.join("a.wav"), 1600);
        step("changed file", &n, &all, 1, 0, &[]);
        assert_eq!(size(&music.join("a.wav")), a_size);
        step("the same list again", &n, &all, 0, 0, &[]);

        std::fs::remove_file(boxed.join("b.wav")).unwrap();
        step(
            "deleted file",
            &[boxed.join("b.wav")],
            &["music/a.wav", "music/box/c.wav", "music/n.wav"],
            0,
            1,
            &[&boxed],
        );

        std::fs::rename(&boxed, &crated).unwrap();
        let moved = ["music/a.wav", "music/crate/c.wav", "music/n.wav"];
        step(
            "renamed folder",
            &[boxed.clone(), crated.clone()],
            &moved,
            1,
            1,
            &[&music, &crated],
        );

        let slashed = PathBuf::from(format!("{}/", crated.display()));
        step(
            "slash and a path under another",
            &[slashed, crated.join("c.wav")],
            &moved,
            0,
            0,
            &[&crated],
        );

        let nothing = [
            dir.join("out.wav"),
            music.join("../out.wav"),
            PathBuf::from("music/a.wav"),
            music.join("cover.txt"),
        ];
        step("empty list", &[], &moved, 0, 0, &[]);
        step("nothing to read", &nothing, &moved, 0, 0, &[]);

        let doubled = PathBuf::from(format!("{}//a.wav", music.display()));
        step("another spelling", &[doubled], &moved, 1, 0, &[]);

        std::fs::remove_file(crated.join("c.wav")).unwrap();
        step(
            "emptied folder",
            std::slice::from_ref(&crated),
            &moved,
            0,
            0,
            &[&crated],
        );
    }

    #[test]
    fn a_full_scan_holds_its_marker() {
        let dir = crate::config::test_dir("scan-marker");
        let music = dir.join("music");
        std::fs::create_dir_all(&music).unwrap();
        let db = dir.join("lib.db");
        write_wav(&music.join("a.wav"), 800);
        let roots = [music.clone()];
        let marker = || db::open_scan(&db::open(&db).unwrap()).unwrap();

        for force in [false, true] {
            let seen = std::cell::RefCell::new(Vec::new());
            scan(&roots, &db, force, &|ev| {
                if matches!(ev, ScanEvent::Progress { .. }) {
                    seen.borrow_mut().push(marker());
                }
            })
            .unwrap();
            assert_eq!(seen.borrow()[0], Some(force));
            assert_eq!(marker(), None);
        }

        let failed = scan(&roots, &db, true, &|_| {
            let conn = rusqlite::Connection::open(&db).unwrap();
            conn.execute_batch("DROP TABLE tracks").unwrap();
        });
        assert!(failed.is_err(), "{failed:?}");
        let conn = rusqlite::Connection::open(&db).unwrap();
        assert_eq!(db::open_scan(&conn).unwrap(), Some(true));

        // A scan of paths leaves whatever marker it finds.
        let db = dir.join("paths.db");
        let conn = db::open(&db).unwrap();
        db::set_open_scan(&conn, Some(true)).unwrap();
        scan_paths(&roots, &db, &vec![music.join("a.wav")].into(), &|_| {}).unwrap();
        assert_eq!(db::open_scan(&conn).unwrap(), Some(true));
    }

    #[test]
    fn dangling_symlink_does_not_block_pruning() {
        let dir = crate::config::test_dir("scan-dangling");
        let music = dir.join("music");
        std::fs::create_dir_all(&music).unwrap();
        let db = dir.join("lib.db");
        write_wav(&music.join("a.wav"), 8000);
        write_wav(&music.join("b.wav"), 8000);
        write_wav(&dir.join("t.wav"), 8000);
        std::os::unix::fs::symlink(dir.join("t.wav"), music.join("l.wav")).unwrap();
        assert_eq!(run_roots(std::slice::from_ref(&music), &db), (3, 3, 0, 0));
        std::fs::remove_file(dir.join("t.wav")).unwrap();
        std::fs::remove_file(music.join("b.wav")).unwrap();
        assert_eq!(run_roots(&[music], &db), (2, 0, 1, 1));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn vanished_file_keeps_old_row_stale_and_uncounted() {
        let mut conn = db::open_memory().unwrap();
        let path = PathBuf::from("/m/a.wav");
        let old = Track {
            path: path.clone(),
            meta: Meta::Read { mtime: 5 },
            size: 9,
            ..Default::default()
        };
        let tx = conn.transaction().unwrap();
        db::upsert_track(&tx, &old).unwrap();
        // As at the start of a scan: the row counts as unseen until the read marks it.
        db::clear_seen(&tx, &[PathBuf::from("/m")]).unwrap();
        // The file vanished between the walk and the read: tags::read gives Missing.
        let gone = Some(Track {
            path: path.clone(),
            meta: Meta::Missing,
            ..Default::default()
        });
        assert_eq!(apply_read(&tx, &path, &gone).unwrap(), 0);
        tx.commit().unwrap();
        let rows = db::load_tracks(&conn).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].size, 9);
        // Stale stamp: a returning file with the old mtime and size is re-read, not skipped.
        assert_eq!(rows[0].meta, Meta::Stale);
        assert_eq!(db::delete_unseen(&conn).unwrap(), 0);
    }

    #[test]
    fn forced_scan_rereads_unchanged_files() {
        let dir = crate::config::test_dir("scan-forced");
        let music = dir.join("music");
        std::fs::create_dir_all(&music).unwrap();
        let db = dir.join("lib.db");
        write_wav(&music.join("a.wav"), 8000);
        assert_eq!(run(&music, &db), (1, 1, 0));
        assert_eq!(run(&music, &db), (1, 0, 0));
        match scan(&[music], &db, true, &|_| {}).unwrap() {
            ScanEvent::Done {
                updated, removed, ..
            } => assert_eq!((updated, removed), (1, 0)),
            other => panic!("{other:?}"),
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rescan_and_tag_update_keep_added_at() {
        let dir = crate::config::test_dir("scan-added-at");
        let music = dir.join("music");
        std::fs::create_dir_all(&music).unwrap();
        let db = dir.join("lib.db");
        let wav = music.join("a.wav");
        write_wav(&wav, 8000);
        assert_eq!(run(&music, &db), (1, 1, 0));
        let conn = db::open(&db).unwrap();
        assert_eq!(
            conn.execute("UPDATE tracks SET added_at = 42", []).unwrap(),
            1
        );
        drop(conn);

        // Unchanged rescan: the file is skipped.
        assert_eq!(run(&music, &db), (1, 0, 0));
        let conn = db::open(&db).unwrap();
        let t = db::get_track(&conn, &wav).unwrap().unwrap();
        assert_eq!(t.added_at, Some(42));
        drop(conn);

        // Forced rescan re-reads the unchanged file.
        match scan(std::slice::from_ref(&music), &db, true, &|_| {}).unwrap() {
            ScanEvent::Done { updated, .. } => assert_eq!(updated, 1),
            other => panic!("{other:?}"),
        }
        let conn = db::open(&db).unwrap();
        let t = db::get_track(&conn, &wav).unwrap().unwrap();
        assert_eq!(t.added_at, Some(42));
        drop(conn);

        // Tag update: new size and duration rewrite the row.
        write_wav(&wav, 4000);
        assert_eq!(run(&music, &db), (1, 1, 0));
        let conn = db::open(&db).unwrap();
        let t = db::get_track(&conn, &wav).unwrap().unwrap();
        assert_eq!(t.duration_ms, Some(500));
        assert_eq!(t.added_at, Some(42));

        // Download path: a direct upsert keeps the value too.
        db::upsert_one(&conn, &tags::read(&wav)).unwrap();
        let t = db::get_track(&conn, &wav).unwrap().unwrap();
        assert_eq!(t.added_at, Some(42));
        drop(conn);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn emptied_root_keeps_tracks() {
        let dir = crate::config::test_dir("scan-emptied");
        let music = dir.join("music");
        std::fs::create_dir_all(&music).unwrap();
        let db = dir.join("lib.db");
        write_wav(&music.join("a.wav"), 8000);
        write_wav(&music.join("b.wav"), 8000);
        assert_eq!(run_roots(std::slice::from_ref(&music), &db), (2, 2, 0, 0));
        std::fs::remove_file(music.join("a.wav")).unwrap();
        std::fs::remove_file(music.join("b.wav")).unwrap();
        assert_eq!(run_roots(&[music], &db), (2, 0, 0, 1));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn missing_root_does_not_block_pruning_others() {
        let dir = crate::config::test_dir("scan-missing");
        let music = dir.join("music");
        std::fs::create_dir_all(&music).unwrap();
        let db = dir.join("lib.db");
        let roots = [music.clone(), dir.join("gone")];
        write_wav(&music.join("a.wav"), 8000);
        write_wav(&music.join("b.wav"), 8000);
        assert_eq!(run_roots(&roots, &db), (2, 2, 0, 1));
        std::fs::remove_file(music.join("b.wav")).unwrap();
        assert_eq!(run_roots(&roots, &db), (1, 0, 1, 1));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn interrupted_scan_does_not_lose_unmounted_root() {
        let dir = crate::config::test_dir("scan-interrupted");
        let music = dir.join("music");
        std::fs::create_dir_all(&music).unwrap();
        let db = dir.join("lib.db");
        write_wav(&music.join("a.wav"), 8000);
        assert_eq!(run_roots(std::slice::from_ref(&music), &db), (1, 1, 0, 0));
        // An earlier scan stopped right after clear_seen.
        let conn = db::open(&db).unwrap();
        db::clear_seen(&conn, std::slice::from_ref(&music)).unwrap();
        drop(conn);
        std::fs::remove_dir_all(&music).unwrap();
        assert_eq!(run_roots(&[music], &db), (1, 0, 0, 1));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn nested_unwalked_root_keeps_tracks_and_eq_auto() {
        let dir = crate::config::test_dir("scan-nested");
        let music = dir.join("music");
        std::fs::create_dir_all(music.join("sub")).unwrap();
        let db = dir.join("lib.db");
        write_wav(&music.join("a.wav"), 8000);
        write_wav(&music.join("sub/b.wav"), 8000);
        write_wav(&music.join("sub/c.wav"), 8000);
        let roots = [music.clone(), music.join("sub")];
        assert_eq!(run_roots(&roots, &db), (3, 3, 0, 0));
        let conn = db::open(&db).unwrap();
        db::eq_auto_set(&conn, &music.join("sub/b.wav"), Some("Rock")).unwrap();
        db::eq_auto_set(&conn, &music.join("a.wav"), Some("Rock")).unwrap();
        drop(conn);
        std::fs::remove_file(music.join("sub/b.wav")).unwrap();
        std::fs::remove_file(music.join("sub/c.wav")).unwrap();
        assert_eq!(run_roots(&roots, &db), (3, 0, 0, 1));
        let conn = db::open(&db).unwrap();
        assert_eq!(
            db::eq_auto_get(&conn, &music.join("sub/b.wav"))
                .unwrap()
                .as_deref(),
            Some("Rock")
        );
        drop(conn);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn unwalked_roots_skip_outside_prune() {
        let dir = crate::config::test_dir("scan-unwalked");
        let real = dir.join("real");
        std::fs::create_dir_all(&real).unwrap();
        let db = dir.join("lib.db");
        write_wav(&real.join("a.wav"), 8000);
        assert_eq!(run_roots(std::slice::from_ref(&real), &db), (1, 1, 0, 0));
        let conn = db::open(&db).unwrap();
        db::eq_auto_set(&conn, &real.join("a.wav"), Some("Rock")).unwrap();
        drop(conn);
        assert_eq!(run_roots(&[dir.join("missing")], &db), (1, 0, 0, 1));
        let conn = db::open(&db).unwrap();
        assert_eq!(
            db::eq_auto_get(&conn, &real.join("a.wav"))
                .unwrap()
                .as_deref(),
            Some("Rock")
        );
        drop(conn);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn updates_and_scans_keep_everything_stored() {
        use std::collections::HashMap;
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        use crate::library::{PlayStat, ReplayGain};

        const STORED: [&str; 3] = [
            "SELECT * FROM playlists ORDER BY id",
            "SELECT playlist_id, position, CAST(path AS BLOB) FROM playlist_items ORDER BY 1, 2",
            "SELECT CAST(path AS BLOB), preset FROM eq_auto ORDER BY 1",
        ];

        for version in [1, 7, 8] {
            let dir = crate::config::test_dir(&format!("scan-keeps-v{version}"));
            let music = dir.join("music");
            let drive = music.join("drive");
            let other = dir.join("other");
            std::fs::create_dir_all(&drive).unwrap();
            std::fs::create_dir_all(&other).unwrap();
            let a = music.join("a.wav");
            // v1 stored paths as text, so only v7 and later can hold a name that is not UTF-8.
            let b_name: &[u8] = if version < 5 { b"b.wav" } else { b"b\xff.wav" };
            let b = drive.join(OsStr::from_bytes(b_name));
            let c = drive.join("c.wav");
            let d = other.join("d.wav");
            let outside = dir.join("outside.wav");
            for file in [&a, &b, &c, &d, &outside] {
                write_wav(file, 8000);
            }
            let presets: [(&Path, Option<&str>); 4] = [
                (&c, Some("Rock")),
                (&a, None),
                (&b, Some("Pop")),
                (&outside, Some("Jazz")),
            ];
            let db = dir.join("lib.db");
            db::write_old_db(&db, version, &[&a, &b, &c], &presets);

            let conn = rusqlite::Connection::open(&db).unwrap();
            let before = STORED.map(|sql| db::rows(&conn, sql));
            assert_eq!(before.each_ref().map(Vec::len), [2, 4, 3], "v{version}");
            drop(conn);

            let conn = db::open(&db).unwrap();
            for (path, now) in [(&a, 100), (&b, 200), (&b, 300), (&outside, 400)] {
                db::count_play(&conn, path, now).unwrap();
            }
            drop(conn);
            let stat = |plays, last_played| PlayStat { plays, last_played };
            let played = HashMap::from([
                (a.clone(), stat(1, 100)),
                (b.clone(), stat(2, 300)),
                (outside.clone(), stat(1, 400)),
            ]);

            // Fresh rows for a, b and the file outside the roots, a stale one for c.
            let conn = db::open(&db).unwrap();
            let loudness: Vec<db::Loudness> = [(&a, 0), (&b, 0), (&outside, 0), (&c, 1)]
                .into_iter()
                .zip([1.0, 2.0, 3.0, 4.0])
                .map(|((path, off), n)| {
                    let (mtime, size) = tags::file_stamp(path).unwrap();
                    db::Loudness {
                        path: path.clone(),
                        stamp: (mtime + off, size),
                        gain: ReplayGain {
                            track_gain_db: Some(-n),
                            track_peak: Some(n / 16.0),
                            album_gain_db: Some(-n - 0.5),
                            album_peak: Some(n / 8.0),
                        },
                    }
                })
                .collect();
            db::store_loudness(&conn, &loudness).unwrap();
            drop(conn);
            let loudness: HashMap<PathBuf, db::Loudness> = loudness
                .into_iter()
                .map(|row| (row.path.clone(), row))
                .collect();

            let check = |stage: &str| {
                let at = format!("v{version}, {stage}");
                let conn = db::open(&db).unwrap();
                for (sql, rows) in STORED.iter().zip(&before) {
                    assert_eq!(&db::rows(&conn, sql), rows, "{at}: {sql}");
                }
                assert_eq!(db::load_play_stats(&conn).unwrap(), played, "{at}");
                assert_eq!(db::load_loudness(&conn).unwrap(), loudness, "{at}");
                for t in db::load_tracks(&conn).unwrap() {
                    let measured = if t.path == a || t.path == b {
                        loudness[&t.path].gain
                    } else if t.path == c || t.path == d {
                        ReplayGain::default()
                    } else {
                        continue;
                    };
                    assert_eq!(t.measured, measured, "{at}: {}", t.path.display());
                }
                for (path, preset) in presets {
                    assert_eq!(
                        db::eq_auto_get(&conn, path).unwrap().as_deref(),
                        preset,
                        "{at}: {}",
                        path.display()
                    );
                }
            };
            check("update");
            if version >= 7 {
                let conn = db::open(&db).unwrap();
                assert_eq!(db::load_tracks(&conn).unwrap().len(), 3);
            }

            // Tracks and removed rows of one scan; without a removal a stage proves nothing.
            let step = |stage: &str, roots: &[PathBuf], tracks: usize, removed: usize| {
                let got = run_roots(roots, &db);
                assert_eq!((got.0, got.2), (tracks, removed), "v{version}, {stage}");
                check(stage);
            };

            // A folder inside a listed one is emptied, as an unmounted drive leaves it.
            let music_only = std::slice::from_ref(&music);
            step("first scan", music_only, 3, 0);
            let away = dir.join("away");
            std::fs::rename(&drive, &away).unwrap();
            std::fs::create_dir(&drive).unwrap();
            step("folder emptied", music_only, 1, 2);
            step("folder still empty", music_only, 1, 0);
            std::fs::remove_dir(&drive).unwrap();
            std::fs::rename(&away, &drive).unwrap();
            step("folder back", music_only, 3, 0);

            // The folder list is lost, replaced and restored.
            let both = [music.clone(), other.clone()];
            step("no roots", &[], 3, 0);
            step("other root only", std::slice::from_ref(&other), 1, 3);
            step("first root back", &both, 4, 0);

            match scan(&both, &db, true, &|_| {}).unwrap() {
                ScanEvent::Done { updated, .. } => assert_eq!(updated, 4, "v{version}"),
                other => panic!("{other:?}"),
            }
            check("forced scan");
            std::fs::remove_file(&c).unwrap();
            step("file deleted", &both, 3, 1);
        }
    }

    #[test]
    fn a_refilled_folder_drops_its_old_tracks() {
        use std::os::unix::ffi::OsStrExt;
        let dir = crate::config::test_dir("scan-paths-refill");
        let music = dir.join("music");
        // A folder and a file whose names are not UTF-8.
        let album = music.join(std::ffi::OsStr::from_bytes(b"album\xff"));
        std::fs::create_dir_all(&album).unwrap();
        let old = [
            album.join("old.wav"),
            album.join(std::ffi::OsStr::from_bytes(b"old\xfe.wav")),
        ];
        for file in old.iter().chain([&music.join("a.wav")]) {
            write_wav(file, 800);
        }
        let db = dir.join("lib.db");
        let roots = [music.clone()];
        run_roots(&roots, &db);
        for file in &old {
            std::fs::remove_file(file).unwrap();
        }
        let (rows, _, removed) = run_paths(&dir, &roots, &db, &old);
        assert_eq!((rows.len(), removed), (3, 0), "emptied: {rows:?}");

        let new = album.join("new.wav");
        write_wav(&new, 800);
        walks();
        let (mut rows, updated, removed) = run_paths(&dir, &roots, &db, std::slice::from_ref(&new));
        rows.sort();
        let mut expected = [&music.join("a.wav"), &new]
            .map(|p| p.strip_prefix(&dir).unwrap().display().to_string());
        expected.sort();
        assert_eq!((rows, updated, removed), (expected.to_vec(), 1, 2));
        assert_eq!(walks(), Vec::<PathBuf>::new());
    }

    #[test]
    fn a_new_file_takes_no_rows_of_other_folders() {
        // Modes do not bind for root.
        let as_root = unsafe { libc::geteuid() } == 0;
        let dir = crate::config::test_dir("scan-paths-refill-keeps");
        let music = dir.join("music");
        for folder in ["emptied/new", "other", "drive", "linked", "shut/inner"] {
            std::fs::create_dir_all(music.join(folder)).unwrap();
        }
        let file = |name: &str| music.join(name);
        let gone = [
            "emptied/gone.wav",
            "other/gone.wav",
            "drive/gone.wav",
            "shut/gone.wav",
            "shut/inner/gone.wav",
        ];
        for name in gone
            .iter()
            .chain(&["a.wav", "other/b.wav", "linked/away.wav"])
        {
            write_wav(&file(name), 800);
        }
        let db = dir.join("lib.db");
        // A folder of its own inside a listed one, as a drive is.
        let roots = [music.clone(), file("drive")];
        run_roots(&roots, &db);
        for name in gone {
            std::fs::remove_file(file(name)).unwrap();
        }
        std::fs::remove_file(file("linked/away.wav")).unwrap();
        std::os::unix::fs::symlink("nowhere", file("linked/away.wav")).unwrap();
        for name in ["emptied/new/n.wav", "x.wav", "linked/n.wav", "shut/new.wav"] {
            write_wav(&file(name), 800);
        }
        write_wav(&file("shut/inner/new.wav"), 800);
        let check = |list: &[&str]| {
            let list: Vec<PathBuf> = list.iter().map(|name| file(name)).collect();
            let (_, _, removed) = run_paths(&dir, &roots, &db, &list);
            assert_eq!(removed, 0, "{list:?}");
        };
        check(&["emptied/new/n.wav"]);
        check(&["x.wav"]);
        check(&["linked/n.wav"]);
        if as_root {
            return;
        }
        // Without the right to read, a full scan keeps everything below; so does this one,
        // also when the unreadable folder is above that of the new file.
        let _restore = Mode755(file("shut"));
        set_mode(&file("shut"), 0o111);
        check(&["shut/new.wav"]);
        check(&["shut/inner/new.wav"]);
        set_mode(&file("shut"), 0o666);
        let (_, _, removed) = run_paths(&dir, &roots, &db, &[file("shut/new.wav")]);
        assert_eq!(removed, 0, "no search right");
    }

    #[test]
    fn what_was_seen_leaving_goes_at_once() {
        const A: &str = "music/a.wav";
        const B: &str = "music/box/b.wav";
        const C: &str = "music/box/c.wav";
        const D: &str = "music/shelf/disc/d.wav";
        const E: &str = "music/shelf/disc/e.wav";
        const ALL: &[&str] = &[A, B, C, D, E];
        /// Only there when `DISC` is a root of its own.
        const F: &str = "music/shelf/f.wav";
        const BOX: &str = "music/box";
        const DISC: &str = "music/shelf/disc";
        const SHELF: &str = "music/shelf";
        const PLAIN: &[&str] = &["music"];

        struct Left {
            name: &'static str,
            roots: &'static [&'static str],
            change: fn(&Path),
            paths: &'static [&'static str],
            left: &'static [&'static str],
            rows: &'static [&'static str],
        }
        fn remove(dir: &Path, name: &str) {
            std::fs::remove_dir_all(dir.join(name)).unwrap();
        }
        fn rename(dir: &Path, from: &str, to: &str) {
            std::fs::rename(dir.join(from), dir.join(to)).unwrap();
        }
        fn delete_both(dir: &Path) {
            delete(dir, B);
            delete(dir, C);
        }
        let lines = [
            Left {
                name: "all files moved to another folder",
                roots: PLAIN,
                change: |dir| {
                    rename(dir, B, "music/shelf/b.wav");
                    rename(dir, C, "music/shelf/c.wav");
                },
                paths: &[B, C, "music/shelf/b.wav", "music/shelf/c.wav"],
                left: &[B, C],
                rows: &[A, D, E, "music/shelf/b.wav", "music/shelf/c.wav"],
            },
            Left {
                name: "all files deleted, a cover stays",
                roots: PLAIN,
                change: |dir| {
                    delete_both(dir);
                    std::fs::write(dir.join("music/box/cover.jpg"), "x").unwrap();
                },
                paths: &[B, C],
                left: &[B, C],
                rows: &[A, D, E],
            },
            Left {
                name: "all files deleted, the folder listed for them",
                roots: PLAIN,
                change: delete_both,
                paths: &[BOX],
                left: &[B, C],
                rows: &[A, D, E],
            },
            Left {
                name: "only one of the missing was seen leaving",
                roots: PLAIN,
                change: delete_both,
                paths: &[B, C],
                left: &[C],
                rows: &[A, B, D, E],
            },
            Left {
                name: "folder moved out, its parent stays empty",
                roots: PLAIN,
                change: |dir| rename(dir, DISC, "disc"),
                paths: &[DISC],
                left: &[DISC],
                rows: &[A, B, C],
            },
            Left {
                name: "folder deleted with its files, its parent stays empty",
                roots: PLAIN,
                change: |dir| remove(dir, DISC),
                paths: &[DISC],
                left: &[D, E],
                rows: &[A, B, C],
            },
            Left {
                name: "folder removed after one file left, as that of a drive",
                roots: PLAIN,
                change: |dir| remove(dir, DISC),
                paths: &[DISC],
                left: &[D],
                rows: &[A, B, C, E],
            },
            Left {
                name: "written again before the scan",
                roots: PLAIN,
                change: |dir| {
                    delete_both(dir);
                    write_wav(&dir.join(B), 800);
                },
                paths: &[B],
                left: &[B],
                rows: &[A, B, D, E],
            },
            Left {
                name: "folder made again before the scan",
                roots: PLAIN,
                change: |dir| {
                    remove(dir, DISC);
                    std::fs::create_dir(dir.join(DISC)).unwrap();
                },
                paths: &[DISC],
                left: &[DISC],
                rows: ALL,
            },
            Left {
                name: "a dangling link in its place",
                roots: PLAIN,
                change: |dir| {
                    delete_both(dir);
                    std::os::unix::fs::symlink("nowhere", dir.join(B)).unwrap();
                },
                paths: &[B, C],
                left: &[B, C],
                rows: &[A, B, D, E],
            },
            Left {
                name: "a root under a folder moved out",
                roots: &["music", DISC],
                change: |dir| rename(dir, SHELF, "shelf"),
                paths: &[SHELF],
                left: &[SHELF],
                rows: ALL,
            },
            Left {
                name: "a file of a root deleted, then the folder above moved out",
                roots: &["music", DISC],
                change: |dir| {
                    delete(dir, D);
                    rename(dir, SHELF, "shelf");
                },
                paths: &[SHELF],
                left: &[SHELF, D],
                rows: &[A, B, C, E],
            },
            Left {
                name: "a file of a root under a folder deleted",
                roots: &["music", DISC],
                change: |dir| remove(dir, SHELF),
                paths: &[SHELF],
                left: &[D],
                rows: &[A, B, C, E],
            },
            Left {
                name: "a root itself",
                roots: &["music", DISC],
                change: |dir| rename(dir, DISC, "disc"),
                paths: &[DISC],
                left: &[DISC],
                rows: &[A, B, C, D, E, F],
            },
            Left {
                name: "the last files of the music folder",
                roots: &["music/box"],
                change: delete_both,
                paths: &[B, C],
                left: &[B, C],
                rows: &[],
            },
            Left {
                name: "outside every root",
                roots: &["music/box"],
                change: |dir| delete(dir, A),
                paths: &[A],
                left: &[A],
                rows: &[A, B, C],
            },
        ];

        let mut failed = Vec::new();
        for (i, line) in lines.iter().enumerate() {
            let dir = crate::config::test_dir(&format!("scan-left-{i}"));
            for folder in [BOX, DISC] {
                std::fs::create_dir_all(dir.join(folder)).unwrap();
            }
            for file in ALL {
                write_wav(&dir.join(file), 800);
            }
            if line.roots.contains(&DISC) {
                write_wav(&dir.join(F), 800);
            }
            let below = |names: &[&str]| names.iter().map(|n| dir.join(n)).collect::<Vec<_>>();
            let roots = below(line.roots);
            let db = dir.join("lib.db");
            run_roots(&roots, &db);
            let conn = db::open(&db).unwrap();
            if line.rows.contains(&A) {
                db::upsert_one(&conn, &tags::read(&dir.join(A))).unwrap();
            }
            for file in ALL {
                db::eq_auto_set(&conn, &dir.join(file), Some("Rock")).unwrap();
                db::count_play(&conn, &dir.join(file), 100).unwrap();
            }

            (line.change)(&dir);
            let changes = Changes {
                paths: below(line.paths),
                left: below(line.left),
                found: Vec::new(),
            };
            let before = db::load_tracks(&conn).unwrap().len();
            let (mut rows, updated, removed) = run_changes(&dir, &roots, &db, &changes);
            rows.sort();
            let mut expected: Vec<String> = line.rows.iter().map(|n| n.to_string()).collect();
            expected.sort();
            let old = |row: &str| ALL.contains(&row) || row == F;
            let new = line.rows.iter().filter(|row| !old(row)).count();
            if rows != expected {
                failed.push(format!("{}: {rows:?}", line.name));
            } else if before + new - removed != rows.len() || updated < new {
                failed.push(format!(
                    "{}: {updated} updated, {removed} removed",
                    line.name
                ));
            }
            assert_eq!(db::load_play_stats(&conn).unwrap().len(), ALL.len());
            for file in ALL {
                let preset = db::eq_auto_get(&conn, &dir.join(file)).unwrap();
                assert_eq!(preset.as_deref(), Some("Rock"), "{}: {file}", line.name);
            }
        }
        assert!(failed.is_empty(), "\n{}", failed.join("\n"));
    }

    /// One line of `a_scan_of_paths_keeps_what_is_only_away`; all names are below its test directory.
    struct Away {
        name: &'static str,
        roots: &'static [&'static str],
        change: fn(&Path),
        list: &'static [&'static str],
        after_paths: &'static [&'static str],
        after_full: &'static [&'static str],
        walked: &'static [&'static str],
    }

    /// Puts the mode of a folder back, also when a scan panics.
    struct Mode755(PathBuf);

    impl Drop for Mode755 {
        fn drop(&mut self) {
            if std::fs::symlink_metadata(&self.0).is_ok_and(|m| m.is_dir()) {
                set_mode(&self.0, 0o755);
            }
        }
    }

    fn set_mode(path: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    /// Removes `box` and puts a link to `target` there.
    fn link_box(dir: &Path, target: &str) {
        std::fs::remove_dir_all(dir.join("music/box")).unwrap();
        std::os::unix::fs::symlink(target, dir.join("music/box")).unwrap();
    }

    fn delete(dir: &Path, name: &str) {
        std::fs::remove_file(dir.join(name)).unwrap();
    }

    #[test]
    fn a_scan_of_paths_keeps_what_is_only_away() {
        const A: &str = "music/a.wav";
        const B: &str = "music/box/b.wav";
        const C: &str = "music/box/c.wav";
        const D: &str = "music/drive/d.wav";
        const G: &str = "music/drive/disc/g.wav";
        const E: &str = "other/e.wav";
        const F: &str = "out/f.wav";
        const ALL: &[&str] = &[A, B, C, D, E];
        const NO_B: &[&str] = &[A, C, D, E];
        const NO_D: &[&str] = &[A, B, C, E];
        const ROOTS: &[&str] = &["music", "other"];
        const DRIVE_ROOT: &[&str] = &["music", "music/drive", "other"];
        const DISC_ROOT: &[&str] = &["music", "music/drive/disc", "other"];
        const IN_MUSIC: &[&str] = &["music/a.wav", "music/box", "music/drive"];

        // These need file modes that bind, so not root; a link loop covers "unreadable" there.
        const MODES: [&str; 3] = [
            "mode 000, folder listed",
            "mode 000, file listed",
            "mode 111, file deleted",
        ];

        let lines = [
            Away {
                name: "last file deleted, folder listed",
                roots: ROOTS,
                change: |dir| delete(dir, D),
                list: &["music/drive"],
                after_paths: ALL,
                after_full: NO_D,
                walked: &["music/drive"],
            },
            Away {
                name: "last file deleted, file listed",
                roots: ROOTS,
                change: |dir| delete(dir, D),
                list: &[D],
                after_paths: ALL,
                after_full: NO_D,
                walked: &["music/drive"],
            },
            Away {
                name: "folder removed",
                roots: ROOTS,
                change: |dir| std::fs::remove_dir_all(dir.join("music/drive")).unwrap(),
                list: &["music/drive"],
                after_paths: NO_D,
                after_full: NO_D,
                walked: &["music"],
            },
            Away {
                name: "file deleted beside another",
                roots: ROOTS,
                change: |dir| delete(dir, B),
                list: &[B],
                after_paths: NO_B,
                after_full: NO_B,
                walked: &["music/box"],
            },
            Away {
                name: "root emptied",
                roots: ROOTS,
                change: |dir| {
                    std::fs::remove_dir_all(dir.join("music")).unwrap();
                    std::fs::create_dir(dir.join("music")).unwrap();
                },
                list: IN_MUSIC,
                after_paths: ALL,
                after_full: ALL,
                walked: &["music"],
            },
            Away {
                name: "root removed, paths in it listed",
                roots: ROOTS,
                change: |dir| std::fs::remove_dir_all(dir.join("music")).unwrap(),
                list: IN_MUSIC,
                after_paths: ALL,
                after_full: ALL,
                walked: &[],
            },
            Away {
                name: "root removed, root listed",
                roots: ROOTS,
                change: |dir| std::fs::remove_dir_all(dir.join("music")).unwrap(),
                list: &["music"],
                after_paths: ALL,
                after_full: ALL,
                walked: &[],
            },
            Away {
                name: MODES[0],
                roots: ROOTS,
                change: |dir| set_mode(&dir.join("music/box"), 0o000),
                list: &["music/box"],
                after_paths: ALL,
                after_full: ALL,
                walked: &["music/box"],
            },
            Away {
                name: MODES[1],
                roots: ROOTS,
                change: |dir| set_mode(&dir.join("music/box"), 0o000),
                list: &[B],
                after_paths: ALL,
                after_full: ALL,
                walked: &[],
            },
            Away {
                name: MODES[2],
                roots: ROOTS,
                change: |dir| {
                    delete(dir, B);
                    set_mode(&dir.join("music/box"), 0o111);
                },
                list: &[B],
                after_paths: ALL,
                after_full: ALL,
                walked: &["music/box"],
            },
            Away {
                name: "dangling link, folder listed",
                roots: ROOTS,
                change: |dir| link_box(dir, "nowhere"),
                list: &["music/box"],
                after_paths: ALL,
                after_full: ALL,
                walked: &[],
            },
            Away {
                name: "dangling link, file listed",
                roots: ROOTS,
                change: |dir| link_box(dir, "nowhere"),
                list: &[B],
                after_paths: ALL,
                after_full: ALL,
                walked: &["music/box"],
            },
            Away {
                name: "link loop",
                roots: ROOTS,
                change: |dir| link_box(dir, "box"),
                list: &["music/box"],
                after_paths: ALL,
                after_full: ALL,
                walked: &[],
            },
            Away {
                name: "nested root emptied",
                roots: DRIVE_ROOT,
                change: |dir| delete(dir, D),
                list: &["music"],
                after_paths: ALL,
                after_full: ALL,
                walked: &["music"],
            },
            Away {
                name: "folder above a nested root removed",
                roots: DISC_ROOT,
                change: |dir| std::fs::remove_dir_all(dir.join("music/drive")).unwrap(),
                list: &["music/drive"],
                after_paths: &[A, B, C, G, E],
                after_full: &[A, B, C, G, E],
                walked: &["music"],
            },
            Away {
                name: "mount folder gone, new file beside it",
                roots: ROOTS,
                change: |dir| {
                    std::fs::remove_dir_all(dir.join("music/drive")).unwrap();
                    write_wav(&dir.join("music/x.wav"), 800);
                },
                list: &["music/x.wav"],
                after_paths: &[A, B, C, D, E, "music/x.wav"],
                after_full: &[A, B, C, E, "music/x.wav"],
                walked: &[],
            },
            Away {
                name: "row outside the roots",
                roots: ROOTS,
                change: |dir| delete(dir, F),
                list: &["out", F],
                after_paths: &[A, B, C, D, E, F],
                after_full: ALL,
                walked: &[],
            },
        ];

        let as_root = unsafe { libc::geteuid() } == 0;
        let mut failed = Vec::new();
        for (i, line) in lines.iter().enumerate() {
            if as_root && MODES.contains(&line.name) {
                continue;
            }
            let dir = crate::config::test_dir(&format!("scan-paths-away-{i}"));
            for folder in ["music/box", "music/drive/disc", "other", "out"] {
                std::fs::create_dir_all(dir.join(folder)).unwrap();
            }
            for file in [A, B, C, D, E, F] {
                write_wav(&dir.join(file), 800);
            }
            if line.roots == DISC_ROOT {
                write_wav(&dir.join(G), 800);
            }
            let below = |names: &[&str]| names.iter().map(|n| dir.join(n)).collect::<Vec<_>>();
            let roots = below(line.roots);
            let (p, f) = (dir.join("p.db"), dir.join("f.db"));
            for db in [&p, &f] {
                run_roots(&roots, db);
                // A full scan drops such a row, so it is put in after the fill.
                if line.after_paths.contains(&F) {
                    let conn = db::open(db).unwrap();
                    db::upsert_one(&conn, &tags::read(&dir.join(F))).unwrap();
                }
            }
            let rows = |db: &Path| {
                let conn = db::open(db).unwrap();
                let mut rows: Vec<String> = db::load_tracks(&conn)
                    .unwrap()
                    .iter()
                    .map(|t| t.path.strip_prefix(&dir).unwrap().display().to_string())
                    .collect();
                rows.sort();
                rows
            };
            let sorted = |names: &[&str]| {
                let mut names: Vec<String> = names.iter().map(|n| n.to_string()).collect();
                names.sort();
                names
            };

            let restore = Mode755(dir.join("music/box"));
            (line.change)(&dir);
            walks();
            let after_paths = {
                run_paths(&dir, &roots, &p, &below(line.list));
                rows(&p)
            };
            let walked = walks();
            run_roots(&roots, &p);
            run_roots(&roots, &f);
            drop(restore);
            let (after_full, full_only) = (rows(&p), rows(&f));

            let mut wrong = Vec::new();
            if after_paths != sorted(line.after_paths) {
                wrong.push(format!("rows after paths {after_paths:?}"));
            }
            if after_full != sorted(line.after_full) {
                wrong.push(format!("rows after full {after_full:?}"));
            }
            let lost: Vec<&String> = full_only
                .iter()
                .filter(|row| !after_paths.contains(row))
                .collect();
            if !lost.is_empty() {
                wrong.push(format!("removed what a full scan keeps {lost:?}"));
            }
            if after_full != full_only {
                wrong.push(format!("a full scan alone leaves {full_only:?}"));
            }
            if walked != below(line.walked) {
                wrong.push(format!("walked {walked:?}"));
            }
            if !wrong.is_empty() {
                failed.push(format!("{}: {}", line.name, wrong.join("; ")));
            }
        }
        assert!(failed.is_empty(), "\n{}", failed.join("\n"));
    }
}
