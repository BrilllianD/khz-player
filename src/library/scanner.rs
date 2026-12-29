//! Background library scan: walk roots, read changed files, prune missing ones.

use std::path::{Path, PathBuf};

use walkdir::WalkDir;

use super::{Meta, Track, db, tags};
use crate::job::{self, Job, Terminal};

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

pub fn start(
    roots: Vec<PathBuf>,
    db_path: PathBuf,
    force: bool,
    repaint: egui::Context,
) -> Job<ScanEvent> {
    job::spawn("library-scan", repaint, move |sink, _cancel| {
        match scan(&roots, &db_path, force, &|ev| sink.send(ev)) {
            Ok(ev) => sink.send(ev),
            Err(e) => sink.send(ScanEvent::Error(format!("{e:#}"))),
        }
    })
}

/// Result of walking one library root.
struct RootWalk {
    files: Vec<PathBuf>,
    errors: Vec<String>,
    /// Paths of the walk errors that carry one; rows at or under them are kept.
    error_paths: Vec<PathBuf>,
}

impl RootWalk {
    /// A root that looks empty, or has a walk error without a path, keeps its tracks.
    fn prunable(&self) -> bool {
        !self.files.is_empty() && self.error_paths.len() == self.errors.len()
    }
}

fn walk_root(root: &Path) -> RootWalk {
    let mut walk = RootWalk {
        files: Vec::new(),
        errors: Vec::new(),
        error_paths: Vec::new(),
    };
    for entry in WalkDir::new(root).follow_links(true) {
        match entry {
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

fn scan(
    roots: &[PathBuf],
    db_path: &std::path::Path,
    force: bool,
    send: &dyn Fn(ScanEvent),
) -> anyhow::Result<ScanEvent> {
    let started = std::time::Instant::now();
    let mut conn = db::open(db_path)?;
    let mut files: Vec<PathBuf> = Vec::new();
    let mut prune_roots: Vec<PathBuf> = Vec::new();
    let mut keep_roots: Vec<PathBuf> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    for root in roots {
        let walk = walk_root(root);
        if walk.prunable() {
            prune_roots.push(root.clone());
            // Walk-error paths inside a pruned root are re-marked seen (G3.9).
            keep_roots.extend(walk.error_paths);
        } else {
            keep_roots.push(root.clone());
            if walk.errors.is_empty() {
                errors.push(format!(
                    "{}: no audio files found, kept its tracks",
                    root.display()
                ));
            }
        }
        errors.extend(walk.errors);
        files.extend(walk.files);
    }
    files.sort();
    files.dedup();
    let total = files.len();
    send(ScanEvent::Progress { done: 0, total });

    let known = db::stamps(&conn)?;
    db::clear_seen(&conn, &prune_roots)?;
    db::mark_seen_under(&conn, &keep_roots)?;
    let mut updated = 0;
    // Tags are read before the transaction so the write lock is held only for the inserts.
    for (i, batch) in files.chunks(BATCH).enumerate() {
        let work: Vec<Option<Track>> = batch
            .iter()
            .map(|path| {
                if !force && tags::file_stamp(path).is_some_and(|s| known.get(path) == Some(&s)) {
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
    let mut removed = db::delete_unseen(&conn)?;
    if !prune_roots.is_empty() {
        removed += db::delete_outside_roots(&conn, roots)?;
    }
    let tracks = db::load_tracks(&conn)?;
    tracing::info!(
        "library scan: {total} files, {updated} updated, {removed} removed, {} walk problems in {:.1}s",
        errors.len(),
        started.elapsed().as_secs_f32()
    );
    Ok(ScanEvent::Done {
        tracks,
        updated,
        removed,
        errors,
    })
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
    fn walk_missing_root_errors() {
        let dir = crate::config::test_dir("walk-missing");
        let walk = walk_root(&dir.join("nope"));
        assert_eq!(walk.errors.len(), 1);
        assert!(!walk.prunable());
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn run_roots(roots: &[PathBuf], db: &Path) -> (usize, usize, usize, usize) {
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

        use crate::library::PlayStat;

        const STORED: [&str; 3] = [
            "SELECT * FROM playlists ORDER BY id",
            "SELECT playlist_id, position, CAST(path AS BLOB) FROM playlist_items ORDER BY 1, 2",
            "SELECT CAST(path AS BLOB), preset FROM eq_auto ORDER BY 1",
        ];

        for version in [1, 7] {
            let dir = crate::config::test_dir(&format!("scan-keeps-v{version}"));
            let music = dir.join("music");
            let drive = music.join("drive");
            let other = dir.join("other");
            std::fs::create_dir_all(&drive).unwrap();
            std::fs::create_dir_all(&other).unwrap();
            let a = music.join("a.wav");
            // v1 stored paths as text, so only v7 can hold a name that is not UTF-8.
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

            let check = |stage: &str| {
                let at = format!("v{version}, {stage}");
                let conn = db::open(&db).unwrap();
                for (sql, rows) in STORED.iter().zip(&before) {
                    assert_eq!(&db::rows(&conn, sql), rows, "{at}: {sql}");
                }
                assert_eq!(db::load_play_stats(&conn).unwrap(), played, "{at}");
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
            if version == 7 {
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
}
