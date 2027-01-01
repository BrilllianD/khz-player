//! SQLite storage for the library, playlists and per-track EQ presets.

use std::collections::HashMap;
use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use rusqlite::types::ValueRef;
use rusqlite::{Connection, OptionalExtension, Row, Transaction, TransactionBehavior, params};

use super::{Meta, PlayStat, ReplayGain, Track, tags};
use crate::playlist::Playlist;

const SCHEMA_V1: &str = "
CREATE TABLE tracks (
    path TEXT PRIMARY KEY,
    mtime INTEGER NOT NULL,
    size INTEGER NOT NULL,
    title TEXT, artist TEXT, album TEXT, album_artist TEXT,
    track_no INTEGER, disc_no INTEGER, year INTEGER, genre TEXT,
    duration_ms INTEGER, bitrate INTEGER, sample_rate INTEGER, channels INTEGER,
    seen INTEGER NOT NULL DEFAULT 1
);
CREATE INDEX idx_tracks_artist_album ON tracks(artist, album, disc_no, track_no);
CREATE TABLE playlists (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    position INTEGER NOT NULL
);
CREATE TABLE playlist_items (
    playlist_id INTEGER NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    path TEXT NOT NULL,
    PRIMARY KEY (playlist_id, position)
);
CREATE TABLE eq_auto (
    path TEXT PRIMARY KEY,
    preset TEXT NOT NULL
);
";

const TRACK_COLS: &str = "path, mtime, size, title, artist, album, album_artist, track_no, \
     disc_no, year, genre, duration_ms, bitrate, sample_rate, channels, \
     rg_track_gain, rg_track_peak, rg_album_gain, rg_album_peak, added_at";

/// `path_expr` followed by every column of `TRACK_COLS` after the first, each prefixed
/// `{alias}.`. The first column of `TRACK_COLS` must be `path`.
fn track_cols_as(path_expr: &str, alias: &str) -> String {
    let mut out = String::from(path_expr);
    for col in TRACK_COLS.split(',').skip(1) {
        out.push_str(&format!(", {alias}.{}", col.trim()));
    }
    out
}

/// The measured values, read after the track columns.
const LOUDNESS_COLS: &str = "l.track_gain_db, l.track_peak, l.album_gain_db, l.album_peak";

/// Joins to `tracks t` the measured values of the same version of the file.
const LOUDNESS_JOIN: &str = "LEFT JOIN track_loudness l \
     ON l.path = t.path AND l.mtime = t.mtime AND l.size = t.size";

/// The select list that `row_to_track` reads, from `tracks t` and `LOUDNESS_JOIN`.
fn track_select(path_expr: &str) -> String {
    format!("{}, {LOUDNESS_COLS}", track_cols_as(path_expr, "t"))
}

pub fn default_path() -> PathBuf {
    crate::config::data_dir().join("library.db")
}

pub fn open(path: &Path) -> rusqlite::Result<Connection> {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let conn = Connection::open(path)?;
    setup(&conn)?;
    Ok(conn)
}

#[cfg(test)]
pub fn open_memory() -> rusqlite::Result<Connection> {
    let conn = Connection::open_in_memory()?;
    setup(&conn)?;
    Ok(conn)
}

fn setup(conn: &Connection) -> rusqlite::Result<()> {
    // First, so a second opener waits instead of failing while the first switches a
    // fresh file to WAL.
    conn.busy_timeout(BUSY_TIMEOUT)?;
    enable_wal(conn)?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    migrate(conn)
}

const BUSY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Switching a fresh file to WAL needs an exclusive lock, and SQLite does not run the busy
/// handler for it when another opener is switching at the same time, so retry here. The
/// whole retry is bounded by one `BUSY_TIMEOUT`: each attempt waits at most the budget left.
fn enable_wal(conn: &Connection) -> rusqlite::Result<()> {
    let deadline = std::time::Instant::now() + BUSY_TIMEOUT;
    let result = loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if let Err(e) = conn.busy_timeout(left) {
            break Err(e);
        }
        match conn.pragma_update(None, "journal_mode", "WAL") {
            Err(rusqlite::Error::SqliteFailure(e, _))
                if e.code == rusqlite::ErrorCode::DatabaseBusy && !left.is_zero() =>
            {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            r => break r,
        }
    };
    conn.busy_timeout(BUSY_TIMEOUT)?;
    result
}

const SCHEMA_VERSION: i64 = 9;

type StepBody = fn(&Connection) -> rusqlite::Result<()>;

// Every step runs through `locked_step`.
const STEPS: [(i64, StepBody); 7] = [
    (1, migrate_v1),
    (4, migrate_v4),
    (5, migrate_v5),
    (6, migrate_v6),
    (7, migrate_v7),
    (8, migrate_v8),
    (9, migrate_v9),
];

fn migrate(conn: &Connection) -> rusqlite::Result<()> {
    let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    if version > SCHEMA_VERSION {
        return Err(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_ERROR),
            Some(format!(
                "library.db schema version {version} is newer than this build supports \
                 ({SCHEMA_VERSION})"
            )),
        ));
    }
    for (target, body) in STEPS {
        if version < target {
            locked_step(conn, target, body)?;
        }
    }
    Ok(())
}

/// Runs one migration step. Another instance may be migrating at the same time: take the
/// write lock first, then re-read the version under it and skip when the step is done.
fn locked_step(conn: &Connection, target: i64, body: StepBody) -> rusqlite::Result<()> {
    conn.execute_batch("BEGIN IMMEDIATE;")?;
    let run = || -> rusqlite::Result<bool> {
        let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version >= target {
            return Ok(false);
        }
        body(conn)?;
        conn.execute_batch(&format!("PRAGMA user_version = {target};"))?;
        Ok(true)
    };
    if let Err(e) = run() {
        // Keep the migration error; a failed rollback ends with the connection anyway.
        let _ = conn.execute_batch("ROLLBACK;");
        return Err(e);
    }
    conn.execute_batch("COMMIT;")
}

fn migrate_v1(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(SCHEMA_V1)
}

fn migrate_v4(conn: &Connection) -> rusqlite::Result<()> {
    // Tag reading changed (relaxed parsing, CP1251 repair, '?'-only tags);
    // drop cached metadata so the next scan re-reads every file. Playlists
    // keep their paths.
    conn.execute_batch("DELETE FROM tracks;")
}

fn migrate_v5(conn: &Connection) -> rusqlite::Result<()> {
    // Paths become raw bytes. A TEXT-affinity column stores BLOBs unchanged, so no
    // table rebuild is needed. Old lossy rows stop matching and are pruned by the
    // next scan.
    conn.execute_batch(
        "UPDATE tracks SET path = CAST(path AS BLOB) WHERE typeof(path) = 'text'; \
         UPDATE playlist_items SET path = CAST(path AS BLOB) WHERE typeof(path) = 'text'; \
         UPDATE eq_auto SET path = CAST(path AS BLOB) WHERE typeof(path) = 'text'; \
         DROP INDEX IF EXISTS idx_tracks_artist_album;",
    )
}

/// Body of the v6 step; runs inside `locked_step`. Adds the ReplayGain columns. Unlike v4 the
/// rows stay: mtime = -1 never matches a file stamp, so the next scan re-reads every file,
/// and App::new starts that scan (`needs_rescan`).
fn migrate_v6(conn: &Connection) -> rusqlite::Result<()> {
    for col in [
        "rg_track_gain",
        "rg_track_peak",
        "rg_album_gain",
        "rg_album_peak",
    ] {
        if !has_column(conn, "tracks", col)? {
            conn.execute_batch(&format!("ALTER TABLE tracks ADD COLUMN {col} REAL;"))?;
        }
    }
    conn.execute_batch("UPDATE tracks SET mtime = -1;")
}

/// Body of the v7 step; runs inside `locked_step`. Adds `tracks.added_at` and backfills it from
/// the file stamp for rows the last scan read. Rows already stale (`mtime = -1`) stay NULL; the
/// next scan re-reads them and the upsert fills the value from the fresh file stamp.
fn migrate_v7(conn: &Connection) -> rusqlite::Result<()> {
    if !has_column(conn, "tracks", "added_at")? {
        conn.execute_batch("ALTER TABLE tracks ADD COLUMN added_at INTEGER;")?;
    }
    conn.execute_batch("UPDATE tracks SET added_at = mtime WHERE added_at IS NULL AND mtime <> -1;")
}

/// Body of the v8 step; runs inside `locked_step`. Adds `play_stats` and `library_state`, which
/// have no tie to `tracks`.
fn migrate_v8(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS play_stats \
         (path BLOB PRIMARY KEY, plays INTEGER NOT NULL, last_played INTEGER NOT NULL); \
         CREATE TABLE IF NOT EXISTS library_state (key TEXT PRIMARY KEY, value INTEGER NOT NULL);",
    )
}

/// Body of the v9 step; runs inside `locked_step`. Adds `track_loudness`, which has no tie to
/// `tracks`.
fn migrate_v9(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS track_loudness (\
         path BLOB PRIMARY KEY, mtime INTEGER NOT NULL, size INTEGER NOT NULL, \
         track_gain_db REAL, track_peak REAL, album_gain_db REAL, album_peak REAL);",
    )
}

fn has_column(conn: &Connection, table: &str, col: &str) -> rusqlite::Result<bool> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let names = stmt.query_map([], |r| r.get::<_, String>(1))?;
    for name in names {
        if name? == col {
            return Ok(true);
        }
    }
    Ok(false)
}

fn path_bytes(p: &Path) -> &[u8] {
    p.as_os_str().as_bytes()
}

fn get_path(r: &Row<'_>, i: usize) -> rusqlite::Result<PathBuf> {
    match r.get_ref(i)? {
        ValueRef::Blob(b) | ValueRef::Text(b) => Ok(PathBuf::from(OsString::from_vec(b.to_vec()))),
        other => Err(rusqlite::Error::InvalidColumnType(
            i,
            "path".into(),
            other.data_type(),
        )),
    }
}

fn row_to_track(r: &Row<'_>) -> rusqlite::Result<Track> {
    Ok(Track {
        path: get_path(r, 0)?,
        meta: Meta::from_db(r.get(1)?),
        size: r.get(2)?,
        title: r.get(3)?,
        artist: r.get(4)?,
        album: r.get(5)?,
        album_artist: r.get(6)?,
        track_no: r.get(7)?,
        disc_no: r.get(8)?,
        year: r.get(9)?,
        genre: r.get(10)?,
        duration_ms: r.get::<_, Option<i64>>(11)?.map(|v| v as u64),
        bitrate: r.get(12)?,
        sample_rate: r.get(13)?,
        channels: r.get(14)?,
        replay_gain: gain_at(r, 15)?,
        added_at: r.get(19)?,
        measured: gain_at(r, 20)?,
    })
}

/// The four ReplayGain columns that start at column `i`.
fn gain_at(r: &Row<'_>, i: usize) -> rusqlite::Result<ReplayGain> {
    Ok(ReplayGain {
        track_gain_db: tags::limit_gain(r.get(i)?),
        track_peak: r.get(i + 1)?,
        album_gain_db: tags::limit_gain(r.get(i + 2)?),
        album_peak: r.get(i + 3)?,
    })
}

pub fn load_tracks(conn: &Connection) -> rusqlite::Result<Vec<Track>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {} FROM tracks t {LOUDNESS_JOIN} ORDER BY \
         COALESCE(t.album_artist, t.artist) COLLATE NOCASE, t.album COLLATE NOCASE, \
         t.disc_no, t.track_no, t.path",
        track_select("t.path")
    ))?;
    stmt.query_map([], row_to_track)?.collect()
}

pub fn get_track(conn: &Connection, path: &Path) -> rusqlite::Result<Option<Track>> {
    conn.query_row(
        &format!(
            "SELECT {} FROM tracks t {LOUDNESS_JOIN} WHERE t.path = ?1",
            track_select("t.path")
        ),
        [path_bytes(path)],
        row_to_track,
    )
    .optional()
}

pub fn stamps(conn: &Connection) -> rusqlite::Result<HashMap<OsString, (i64, i64)>> {
    let mut stmt = conn.prepare("SELECT path, mtime, size FROM tracks")?;
    stmt.query_map([], |r| {
        Ok((get_path(r, 0)?.into_os_string(), (r.get(1)?, r.get(2)?)))
    })?
    .collect()
}

pub fn upsert_track(tx: &Transaction<'_>, t: &Track) -> rusqlite::Result<()> {
    let Some(mtime) = t.meta.db_mtime() else {
        return Ok(());
    };
    tx.prepare_cached(&format!(
        "INSERT INTO tracks ({TRACK_COLS}, seen) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, unixepoch(), 1) \
         ON CONFLICT(path) DO UPDATE SET mtime=excluded.mtime, size=excluded.size, \
         title=excluded.title, artist=excluded.artist, album=excluded.album, \
         album_artist=excluded.album_artist, track_no=excluded.track_no, \
         disc_no=excluded.disc_no, year=excluded.year, genre=excluded.genre, \
         duration_ms=excluded.duration_ms, bitrate=excluded.bitrate, \
         sample_rate=excluded.sample_rate, channels=excluded.channels, \
         rg_track_gain=excluded.rg_track_gain, rg_track_peak=excluded.rg_track_peak, \
         rg_album_gain=excluded.rg_album_gain, rg_album_peak=excluded.rg_album_peak, \
         added_at=COALESCE(tracks.added_at, CASE WHEN excluded.mtime >= 0 THEN excluded.mtime END), \
         seen=1"
    ))?
    .execute(params![
        path_bytes(&t.path),
        mtime,
        t.size,
        t.title,
        t.artist,
        t.album,
        t.album_artist,
        t.track_no,
        t.disc_no,
        t.year,
        t.genre,
        t.duration_ms.map(|v| v as i64),
        t.bitrate,
        t.sample_rate,
        t.channels,
        t.replay_gain.track_gain_db,
        t.replay_gain.track_peak,
        t.replay_gain.album_gain_db,
        t.replay_gain.album_peak,
    ])?;
    Ok(())
}

/// Inserts or updates one track in its own transaction (downloaded files).
/// Must not be called while the caller holds a transaction on `conn`.
pub fn upsert_one(conn: &Connection, t: &Track) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    upsert_track(&tx, t)?;
    tx.commit()
}

pub fn mark_seen(tx: &Transaction<'_>, path: &Path) -> rusqlite::Result<()> {
    tx.prepare_cached("UPDATE tracks SET seen = 1 WHERE path = ?1")?
        .execute([path_bytes(path)])?;
    Ok(())
}

/// Marks a known row seen but stale (`mtime = -1`), so the next scan re-reads it.
pub fn mark_seen_stale(tx: &Transaction<'_>, path: &Path) -> rusqlite::Result<()> {
    tx.prepare_cached("UPDATE tracks SET seen = 1, mtime = -1 WHERE path = ?1")?
        .execute([path_bytes(path)])?;
    Ok(())
}

/// Key range `[root + "/", root + "0")`: '0' is '/' + 1, so it covers exactly the subtree
/// and uses the primary key index. Only one `/` is cut at the end, because rows stored by 0.9.1
/// below a folder written with slashes carry its slashes.
fn subtree_range(root: &Path) -> (Vec<u8>, Vec<u8>) {
    let mut lo = path_bytes(root).to_vec();
    if lo.len() > 1 && lo.ends_with(b"/") {
        lo.pop();
    }
    if lo != b"/" {
        lo.push(b'/');
    }
    let mut hi = lo.clone();
    *hi.last_mut().unwrap() = b'0';
    (lo, hi)
}

/// The stored paths under `dir`.
pub fn paths_under(conn: &Connection, dir: &Path) -> rusqlite::Result<Vec<PathBuf>> {
    let (lo, hi) = subtree_range(dir);
    conn.prepare_cached("SELECT path FROM tracks WHERE path >= ?1 AND path < ?2")?
        .query_map(params![lo, hi], |r| get_path(r, 0))?
        .collect()
}

/// Deletes tracks that lie under none of `roots`. With no roots nothing is deleted.
pub fn delete_outside_roots(conn: &Connection, roots: &[PathBuf]) -> rusqlite::Result<usize> {
    if roots.is_empty() {
        return Ok(0);
    }
    let mut cond = String::new();
    let mut args: Vec<Vec<u8>> = Vec::new();
    for root in roots {
        let (lo, hi) = subtree_range(root);
        if !cond.is_empty() {
            cond.push_str(" OR ");
        }
        cond.push_str(&format!(
            "(path >= ?{} AND path < ?{} OR path = ?{})",
            args.len() + 1,
            args.len() + 2,
            args.len() + 3
        ));
        args.push(lo);
        args.push(hi);
        args.push(path_bytes(root).to_vec());
    }
    conn.execute(
        &format!("DELETE FROM tracks WHERE NOT ({cond})"),
        rusqlite::params_from_iter(args.iter()),
    )
}

/// Clears `seen` for tracks at or under `paths` before a scan, so its prune takes those it does
/// not see.
pub fn clear_seen(conn: &Connection, paths: &[PathBuf]) -> rusqlite::Result<()> {
    // Rows left at seen = 0 by an interrupted scan must not be deleted by this scan's prune.
    conn.execute("UPDATE tracks SET seen = 1 WHERE seen = 0", [])?;
    for path in paths {
        let (lo, hi) = subtree_range(path);
        conn.execute(
            "UPDATE tracks SET seen = 0 WHERE path = ?3 OR (path >= ?1 AND path < ?2)",
            params![lo, hi, path_bytes(path)],
        )?;
    }
    Ok(())
}

/// Marks every track at or under `paths` as seen, so this scan's prune keeps them (roots that did
/// not walk cleanly, walk-error paths).
pub fn mark_seen_under(conn: &Connection, paths: &[PathBuf]) -> rusqlite::Result<()> {
    for path in paths {
        let (lo, hi) = subtree_range(path);
        conn.execute(
            "UPDATE tracks SET seen = 1 WHERE path = ?3 OR (path >= ?1 AND path < ?2)",
            params![lo, hi, path_bytes(path)],
        )?;
    }
    Ok(())
}

/// Lets this scan's prune delete the rows of exactly `paths`, unless the scan sees them.
pub fn mark_unseen(tx: &Transaction<'_>, paths: &[PathBuf]) -> rusqlite::Result<()> {
    let mut stmt = tx.prepare_cached("UPDATE tracks SET seen = 0 WHERE path = ?1")?;
    for path in paths {
        stmt.execute(params![path_bytes(path)])?;
    }
    Ok(())
}

/// Deletes only library rows. `eq_auto` has no tie to `tracks`, as the file may only be away
/// (unmounted drive, folder list lost).
pub fn delete_unseen(conn: &Connection) -> rusqlite::Result<usize> {
    conn.execute("DELETE FROM tracks WHERE seen = 0", [])
}

// --- playlists ---

pub fn load_playlists(conn: &Connection) -> rusqlite::Result<Vec<Playlist>> {
    let mut lists = Vec::new();
    let mut stmt = conn.prepare("SELECT id, name FROM playlists ORDER BY position, id")?;
    let heads: Vec<(i64, String)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut items = conn.prepare(&format!(
        "SELECT {}, t.path IS NOT NULL AS in_library \
         FROM playlist_items i LEFT JOIN tracks t ON t.path = i.path {LOUDNESS_JOIN} \
         WHERE i.playlist_id = ?1 ORDER BY i.position",
        track_select("i.path")
    ))?;
    for (id, name) in heads {
        let tracks = items
            .query_map([id], |r| {
                if r.get::<_, bool>("in_library")? {
                    row_to_track(r)
                } else {
                    Ok(Track::from_path(get_path(r, 0)?))
                }
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut p = Playlist::new(name);
        p.id = Some(id);
        p.tracks = tracks;
        lists.push(p);
    }
    Ok(lists)
}

/// Inserts or updates the playlist and replaces its items.
pub fn save_playlist(
    conn: &mut Connection,
    p: &mut Playlist,
    position: usize,
) -> rusqlite::Result<()> {
    let tx = conn.transaction()?;
    let id = match p.id {
        Some(id) => {
            tx.execute(
                "UPDATE playlists SET name = ?1, position = ?2 WHERE id = ?3",
                params![p.name, position as i64, id],
            )?;
            id
        }
        None => {
            tx.execute(
                "INSERT INTO playlists (name, position) VALUES (?1, ?2)",
                params![p.name, position as i64],
            )?;
            tx.last_insert_rowid()
        }
    };
    tx.execute("DELETE FROM playlist_items WHERE playlist_id = ?1", [id])?;
    {
        let mut ins = tx.prepare_cached(
            "INSERT INTO playlist_items (playlist_id, position, path) VALUES (?1, ?2, ?3)",
        )?;
        for (i, t) in p.tracks.iter().enumerate() {
            ins.execute(params![id, i as i64, path_bytes(&t.path)])?;
        }
    }
    tx.commit()?;
    p.id = Some(id);
    p.dirty = false;
    Ok(())
}

pub fn delete_playlist(conn: &Connection, id: i64) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM playlists WHERE id = ?1", [id])?;
    Ok(())
}

// --- EQ auto presets ---

pub fn eq_auto_get(conn: &Connection, path: &Path) -> rusqlite::Result<Option<String>> {
    conn.query_row(
        "SELECT preset FROM eq_auto WHERE path = ?1",
        [path_bytes(path)],
        |r| r.get(0),
    )
    .optional()
}

/// Drops every track mapping that points to `preset`.
pub fn eq_auto_forget_preset(conn: &Connection, preset: &str) -> rusqlite::Result<usize> {
    conn.execute("DELETE FROM eq_auto WHERE preset = ?1", [preset])
}

pub fn eq_auto_set(conn: &Connection, path: &Path, preset: Option<&str>) -> rusqlite::Result<()> {
    match preset {
        Some(p) => conn.execute(
            "INSERT INTO eq_auto (path, preset) VALUES (?1, ?2) \
             ON CONFLICT(path) DO UPDATE SET preset = excluded.preset",
            params![path_bytes(path), p],
        )?,
        None => conn.execute("DELETE FROM eq_auto WHERE path = ?1", [path_bytes(path)])?,
    };
    Ok(())
}

// --- measured loudness ---

/// What the player measured for one version of a file.
#[derive(Debug, Clone, PartialEq)]
pub struct Loudness {
    pub path: PathBuf,
    /// `tags::file_stamp` of the measured file.
    pub stamp: (i64, i64),
    pub gain: ReplayGain,
}

/// Replaces the rows of these files whole, all or none.
/// Must not be called while the caller holds a transaction on `conn`.
pub fn store_loudness(conn: &Connection, rows: &[Loudness]) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    {
        let mut ins = tx.prepare_cached(
            "INSERT OR REPLACE INTO track_loudness \
             (path, mtime, size, track_gain_db, track_peak, album_gain_db, album_peak) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )?;
        for row in rows {
            ins.execute(params![
                path_bytes(&row.path),
                row.stamp.0,
                row.stamp.1,
                row.gain.track_gain_db,
                row.gain.track_peak,
                row.gain.album_gain_db,
                row.gain.album_peak,
            ])?;
        }
    }
    tx.commit()
}

/// Every stored row, stale ones included.
pub fn load_loudness(conn: &Connection) -> rusqlite::Result<HashMap<PathBuf, Loudness>> {
    let mut stmt = conn.prepare(
        "SELECT path, mtime, size, track_gain_db, track_peak, album_gain_db, album_peak \
         FROM track_loudness",
    )?;
    stmt.query_map([], |r| {
        let path = get_path(r, 0)?;
        let row = Loudness {
            path: path.clone(),
            stamp: (r.get(1)?, r.get(2)?),
            gain: gain_at(r, 3)?,
        };
        Ok((path, row))
    })?
    .collect()
}

/// Follows a tag write of the player: `old` is the file's stamp before the write, `t` the track
/// read after it. Updates the library row, never inserts one. A loudness row of `old` moves to
/// the new stamp, as the audio is the same, and loses its album values when the album may be
/// another one. Does nothing when the written file could not be stat'ed.
/// Must not be called while the caller holds a transaction on `conn`.
pub fn tags_written(conn: &Connection, old: (i64, i64), t: &Track) -> rusqlite::Result<()> {
    let Meta::Read { mtime } = t.meta else {
        return Ok(());
    };
    // Immediate: a transaction that reads first fails at once when another connection commits
    // before its first write.
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    let before = get_track(&tx, &t.path)?;
    if before.is_some() {
        upsert_track(&tx, t)?;
    }
    let same_album = before.is_some_and(|b| b.album_key() == t.album_key());
    tx.execute(
        "UPDATE track_loudness SET mtime = ?4, size = ?5, \
         album_gain_db = CASE WHEN ?6 THEN album_gain_db END, \
         album_peak = CASE WHEN ?6 THEN album_peak END \
         WHERE path = ?1 AND mtime = ?2 AND size = ?3",
        params![path_bytes(&t.path), old.0, old.1, mtime, t.size, same_album],
    )?;
    tx.commit()
}

// --- play statistics ---

/// Counts one play of `path` at `now` (unix seconds). The later time is kept.
pub fn count_play(conn: &Connection, path: &Path, now: i64) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO play_stats (path, plays, last_played) VALUES (?1, 1, ?2) \
         ON CONFLICT(path) DO UPDATE SET plays = plays + 1, \
         last_played = MAX(last_played, excluded.last_played)",
        params![path_bytes(path), now],
    )?;
    Ok(())
}

pub fn load_play_stats(conn: &Connection) -> rusqlite::Result<HashMap<PathBuf, PlayStat>> {
    let mut stmt = conn.prepare("SELECT path, plays, last_played FROM play_stats")?;
    stmt.query_map([], |r| {
        let stat = PlayStat {
            plays: r.get(1)?,
            last_played: r.get(2)?,
        };
        Ok((get_path(r, 0)?, stat))
    })?
    .collect()
}

// --- scan marker ---

/// The marker of an unfinished full scan: its force flag, or `None` when no scan is open.
pub fn open_scan(conn: &Connection) -> rusqlite::Result<Option<bool>> {
    conn.query_row(
        "SELECT value FROM library_state WHERE key = 'scan_open'",
        [],
        |r| r.get(0),
    )
    .optional()
}

pub fn set_open_scan(conn: &Connection, open: Option<bool>) -> rusqlite::Result<()> {
    match open {
        Some(force) => conn.execute(
            "INSERT INTO library_state (key, value) VALUES ('scan_open', ?1) \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [force],
        )?,
        None => conn.execute("DELETE FROM library_state WHERE key = 'scan_open'", [])?,
    };
    Ok(())
}

/// Test helper: a v5 database holding one track row with the given stamp.
#[cfg(test)]
pub(crate) fn write_v5_db(path: &Path, track: &Path, stamp: (i64, i64)) {
    let conn = Connection::open(path).unwrap();
    conn.execute_batch(SCHEMA_V1).unwrap();
    conn.execute(
        "INSERT INTO tracks (path, mtime, size, title) VALUES (?1, ?2, ?3, 'Old')",
        params![path_bytes(track), stamp.0, stamp.1],
    )
    .unwrap();
    conn.execute_batch("PRAGMA user_version = 5;").unwrap();
}

/// A database file as a build of schema `version` left it: `tracks` with the stamps of their files,
/// playlists "Mix" (all of `stored`, in order) and "Empty", an `eq_auto` row for each preset.
#[cfg(test)]
pub(crate) fn write_old_db(
    file: &Path,
    version: i64,
    tracks: &[&Path],
    stored: &[(&Path, Option<&str>)],
) {
    let conn = Connection::open(file).unwrap();
    migrate_to(&conn, version);
    // Paths are TEXT before v5 and raw bytes from v5 on.
    let bound = |p: &Path| -> rusqlite::types::Value {
        if version < 5 {
            p.to_str().unwrap().to_owned().into()
        } else {
            path_bytes(p).to_vec().into()
        }
    };
    for &track in tracks {
        let (mtime, size) = tags::file_stamp(track).unwrap();
        conn.execute(
            "INSERT INTO tracks (path, mtime, size) VALUES (?1, ?2, ?3)",
            params![bound(track), mtime, size],
        )
        .unwrap();
    }
    conn.execute_batch(
        "INSERT INTO playlists (id, name, position) VALUES (1, 'Mix', 0), (2, 'Empty', 1);",
    )
    .unwrap();
    for (position, &(path, preset)) in stored.iter().enumerate() {
        conn.execute(
            "INSERT INTO playlist_items (playlist_id, position, path) VALUES (1, ?1, ?2)",
            params![position as i64, bound(path)],
        )
        .unwrap();
        if let Some(preset) = preset {
            conn.execute(
                "INSERT INTO eq_auto (path, preset) VALUES (?1, ?2)",
                params![bound(path), preset],
            )
            .unwrap();
        }
    }
}

/// Brings an empty database to `version` with the real steps, as an older build left it.
#[cfg(test)]
pub(crate) fn migrate_to(conn: &Connection, version: i64) {
    for (target, body) in STEPS {
        if target <= version {
            locked_step(conn, target, body).unwrap();
        }
    }
}

/// Every row of `sql`, every column with its storage type.
#[cfg(test)]
pub(crate) fn rows(conn: &Connection, sql: &str) -> Vec<Vec<rusqlite::types::Value>> {
    let mut stmt = conn.prepare(sql).unwrap();
    let columns = stmt.column_count();
    stmt.query_map([], |r| (0..columns).map(|i| r.get(i)).collect())
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(p: &str, title: &str) -> Track {
        Track {
            path: PathBuf::from(p),
            meta: Meta::Read { mtime: 1 },
            size: 2,
            title: Some(title.into()),
            artist: Some("A".into()),
            duration_ms: Some(1000),
            ..Default::default()
        }
    }

    #[test]
    fn v6_migration_tolerates_a_column_added_by_another_instance() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA_V1).unwrap();
        conn.execute_batch("PRAGMA user_version = 5;").unwrap();
        conn.execute_batch("ALTER TABLE tracks ADD COLUMN rg_track_gain REAL;")
            .unwrap();
        conn.execute(
            "INSERT INTO tracks (path, mtime, size) VALUES (CAST('/m/a.mp3' AS BLOB), 7, 2)",
            [],
        )
        .unwrap();
        migrate(&conn).unwrap();
        let v: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, SCHEMA_VERSION);
        let (n, mtime): (i64, i64) = conn
            .query_row("SELECT COUNT(*), MIN(mtime) FROM tracks", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!((n, mtime), (1, -1));
        assert!(has_column(&conn, "tracks", "rg_album_peak").unwrap());
    }

    #[test]
    fn v6_migrates_to_v7_backfilling_added_at() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA_V1).unwrap();
        conn.execute_batch(
            "ALTER TABLE tracks ADD COLUMN rg_track_gain REAL; \
             ALTER TABLE tracks ADD COLUMN rg_track_peak REAL; \
             ALTER TABLE tracks ADD COLUMN rg_album_gain REAL; \
             ALTER TABLE tracks ADD COLUMN rg_album_peak REAL; \
             INSERT INTO tracks (path, mtime, size) VALUES (CAST('/m/a.mp3' AS BLOB), 1234, 2); \
             INSERT INTO tracks (path, mtime, size) VALUES (CAST('/m/b.mp3' AS BLOB), -1, 2); \
             PRAGMA user_version = 6;",
        )
        .unwrap();
        migrate(&conn).unwrap();
        let v: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, SCHEMA_VERSION);
        let a = get_track(&conn, Path::new("/m/a.mp3")).unwrap().unwrap();
        assert_eq!(a.added_at, Some(1234));
        let b = get_track(&conn, Path::new("/m/b.mp3")).unwrap().unwrap();
        assert_eq!(b.added_at, None);
        assert_eq!(b.meta, Meta::Stale);
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM tracks", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 2);
    }

    #[test]
    fn v7_migration_tolerates_a_column_added_by_another_instance() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA_V1).unwrap();
        conn.execute_batch(
            "ALTER TABLE tracks ADD COLUMN rg_track_gain REAL; \
             ALTER TABLE tracks ADD COLUMN rg_track_peak REAL; \
             ALTER TABLE tracks ADD COLUMN rg_album_gain REAL; \
             ALTER TABLE tracks ADD COLUMN rg_album_peak REAL; \
             ALTER TABLE tracks ADD COLUMN added_at INTEGER; \
             INSERT INTO tracks (path, mtime, size, added_at) \
             VALUES (CAST('/m/a.mp3' AS BLOB), 7, 2, 99); \
             INSERT INTO tracks (path, mtime, size) VALUES (CAST('/m/b.mp3' AS BLOB), 7, 2); \
             PRAGMA user_version = 6;",
        )
        .unwrap();
        migrate(&conn).unwrap();
        let v: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, SCHEMA_VERSION);
        let a = get_track(&conn, Path::new("/m/a.mp3")).unwrap().unwrap();
        assert_eq!(a.added_at, Some(99));
        let b = get_track(&conn, Path::new("/m/b.mp3")).unwrap().unwrap();
        assert_eq!(b.added_at, Some(7));
    }

    #[test]
    fn v7_migrates_to_v8_keeping_every_row() {
        let conn = Connection::open_in_memory().unwrap();
        migrate_to(&conn, 7);
        conn.execute_batch(
            "INSERT INTO tracks (path, mtime, size, title, rg_track_gain, added_at) \
             VALUES (CAST('/m/a.mp3' AS BLOB), 7, 2, 'A', -6.5, 99); \
             INSERT INTO tracks (path, mtime, size) VALUES (CAST('/m/b.mp3' AS BLOB), -1, 3); \
             INSERT INTO playlists (id, name, position) VALUES (1, 'P', 0), (2, 'Q', 1); \
             INSERT INTO playlist_items (playlist_id, position, path) \
             VALUES (1, 0, CAST('/m/a.mp3' AS BLOB)), (1, 1, CAST('/away/c.mp3' AS BLOB)), \
             (2, 0, CAST('/m/b.mp3' AS BLOB)); \
             INSERT INTO eq_auto (path, preset) \
             VALUES (CAST('/m/a.mp3' AS BLOB), 'Rock'), (CAST('/away/c.mp3' AS BLOB), 'Pop');",
        )
        .unwrap();
        let queries = [
            "SELECT * FROM tracks ORDER BY 1, 2",
            "SELECT * FROM playlists ORDER BY 1, 2",
            "SELECT * FROM playlist_items ORDER BY 1, 2",
            "SELECT * FROM eq_auto ORDER BY 1, 2",
            "SELECT name, sql FROM sqlite_master \
             WHERE tbl_name IN ('tracks','playlists','playlist_items','eq_auto') ORDER BY name",
        ];
        let before = queries.map(|q| rows(&conn, q));
        migrate_to(&conn, 8);
        for (query, old) in queries.iter().zip(&before) {
            assert_eq!(&rows(&conn, query), old, "{query}");
        }
        let v: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, 8);
        assert!(rows(&conn, "SELECT * FROM play_stats").is_empty());
        assert!(rows(&conn, "SELECT * FROM library_state").is_empty());
    }

    #[test]
    fn v8_step_keeps_tables_that_exist() {
        let conn = Connection::open_in_memory().unwrap();
        migrate_to(&conn, 7);
        conn.execute_batch(
            "CREATE TABLE play_stats \
             (path BLOB PRIMARY KEY, plays INTEGER NOT NULL, last_played INTEGER NOT NULL); \
             INSERT INTO play_stats VALUES (CAST('/m/a.mp3' AS BLOB), 3, 100);",
        )
        .unwrap();
        let before = rows(&conn, "SELECT * FROM play_stats");
        migrate_to(&conn, 8);
        let v: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, 8);
        assert_eq!(rows(&conn, "SELECT * FROM play_stats"), before);
        assert!(rows(&conn, "SELECT * FROM library_state").is_empty());
    }

    #[test]
    fn v8_migrates_to_v9_keeping_every_row() {
        let conn = Connection::open_in_memory().unwrap();
        migrate_to(&conn, 8);
        conn.execute_batch(
            "INSERT INTO tracks (path, mtime, size, title, rg_track_gain, rg_track_peak, \
             rg_album_gain, rg_album_peak, added_at) \
             VALUES (CAST('/m/a.mp3' AS BLOB), 7, 2, 'A', -6.5, 0.5, -5.5, 0.75, 99); \
             INSERT INTO tracks (path, mtime, size) VALUES (CAST('/m/b.mp3' AS BLOB), -1, 3); \
             INSERT INTO playlists (id, name, position) VALUES (1, 'P', 0), (2, 'Q', 1); \
             INSERT INTO playlist_items (playlist_id, position, path) \
             VALUES (1, 0, CAST('/m/a.mp3' AS BLOB)), (1, 1, CAST('/away/c.mp3' AS BLOB)), \
             (2, 0, CAST('/m/b.mp3' AS BLOB)); \
             INSERT INTO eq_auto (path, preset) \
             VALUES (CAST('/m/a.mp3' AS BLOB), 'Rock'), (CAST('/away/c.mp3' AS BLOB), 'Pop'); \
             INSERT INTO play_stats (path, plays, last_played) \
             VALUES (CAST('/m/a.mp3' AS BLOB), 3, 100), (CAST('/away/c.mp3' AS BLOB), 1, 50); \
             INSERT INTO library_state (key, value) VALUES ('scan_open', 1);",
        )
        .unwrap();
        let queries = [
            "SELECT * FROM tracks ORDER BY 1, 2",
            "SELECT * FROM playlists ORDER BY 1, 2",
            "SELECT * FROM playlist_items ORDER BY 1, 2",
            "SELECT * FROM eq_auto ORDER BY 1, 2",
            "SELECT * FROM play_stats ORDER BY 1, 2",
            "SELECT * FROM library_state ORDER BY 1, 2",
            "SELECT name, sql FROM sqlite_master WHERE tbl_name IN ('tracks','playlists',\
             'playlist_items','eq_auto','play_stats','library_state') ORDER BY name",
        ];
        let before = queries.map(|q| rows(&conn, q));
        migrate(&conn).unwrap();
        for (query, old) in queries.iter().zip(&before) {
            assert_eq!(&rows(&conn, query), old, "{query}");
        }
        let v: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, 9);
        assert!(rows(&conn, "SELECT * FROM track_loudness").is_empty());
    }

    #[test]
    fn v9_step_keeps_a_table_that_exists() {
        let conn = Connection::open_in_memory().unwrap();
        migrate_to(&conn, 8);
        conn.execute_batch(
            "CREATE TABLE track_loudness (path BLOB PRIMARY KEY, mtime INTEGER NOT NULL, \
             size INTEGER NOT NULL, track_gain_db REAL, track_peak REAL, album_gain_db REAL, \
             album_peak REAL); \
             INSERT INTO track_loudness VALUES \
             (CAST('/m/a.mp3' AS BLOB), 7, 2, -6.5, 0.5, NULL, NULL);",
        )
        .unwrap();
        let before = rows(&conn, "SELECT * FROM track_loudness");
        migrate(&conn).unwrap();
        let v: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, 9);
        assert_eq!(rows(&conn, "SELECT * FROM track_loudness"), before);
    }

    #[test]
    fn count_play_adds_one_and_keeps_the_later_time() {
        let conn = open_memory().unwrap();
        assert!(load_play_stats(&conn).unwrap().is_empty());
        let a = Path::new("/m/a.mp3");
        let bad = PathBuf::from(OsString::from_vec(b"/elsewhere/bad\xff.wav".to_vec()));
        count_play(&conn, &bad, 50).unwrap();
        let once = PlayStat {
            plays: 1,
            last_played: 50,
        };
        for (now, plays, last_played) in [(100, 1, 100), (200, 2, 200), (150, 3, 200)] {
            count_play(&conn, a, now).unwrap();
            let stats = load_play_stats(&conn).unwrap();
            assert_eq!(stats.len(), 2);
            assert_eq!(stats[a], PlayStat { plays, last_played }, "at {now}");
            assert_eq!(stats[&bad], once);
        }
    }

    #[test]
    fn open_scan_marker_round_trips() {
        let dir = crate::config::test_dir("db-open-scan");
        let path = dir.join("library.db");
        let conn = open(&path).unwrap();
        assert_eq!(open_scan(&conn).unwrap(), None);
        set_open_scan(&conn, Some(false)).unwrap();
        assert_eq!(open_scan(&conn).unwrap(), Some(false));
        set_open_scan(&conn, Some(true)).unwrap();
        assert_eq!(open_scan(&conn).unwrap(), Some(true));
        drop(conn);
        let conn = open(&path).unwrap();
        assert_eq!(open_scan(&conn).unwrap(), Some(true));
        conn.execute(
            "INSERT INTO library_state (key, value) VALUES ('other', 5)",
            [],
        )
        .unwrap();
        for _ in 0..2 {
            set_open_scan(&conn, None).unwrap();
            assert_eq!(open_scan(&conn).unwrap(), None);
        }
        let other = rows(&conn, "SELECT value FROM library_state WHERE key = 'other'");
        assert_eq!(other, [[rusqlite::types::Value::Integer(5)]]);
    }

    #[test]
    fn first_insert_sets_added_at_to_now() {
        let now = || {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs() as i64
        };
        let conn = open_memory().unwrap();
        let before = now();
        let t = Track {
            added_at: Some(5),
            ..track("/m/n.mp3", "N")
        };
        upsert_one(&conn, &t).unwrap();
        let after = now();
        let added = get_track(&conn, Path::new("/m/n.mp3"))
            .unwrap()
            .unwrap()
            .added_at
            .unwrap();
        assert!(
            (before..=after).contains(&added),
            "{added} not in [{before}, {after}]"
        );
        assert_ne!(added, 5, "the Track field must not be bound");
    }

    #[test]
    fn v6_step_skips_when_another_instance_finished_first() {
        // The caller read v5 before the lock; under the lock the DB is already v6.
        let conn = open_memory().unwrap();
        conn.execute(
            "INSERT INTO tracks (path, mtime, size) VALUES (CAST('/m/a.mp3' AS BLOB), 7, 2)",
            [],
        )
        .unwrap();
        locked_step(&conn, 6, migrate_v6).unwrap();
        let mtime: i64 = conn
            .query_row("SELECT mtime FROM tracks", [], |r| r.get(0))
            .unwrap();
        assert_eq!(mtime, 7, "a finished migration must not be redone");
    }

    #[test]
    fn every_step_is_a_noop_on_a_migrated_db() {
        let conn = open_memory().unwrap();
        conn.execute(
            "INSERT INTO tracks (path, mtime, size) VALUES (CAST('/m/a.mp3' AS BLOB), 7, 2)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO playlists (id, name, position) VALUES (1, 'P', 0)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO playlist_items (playlist_id, position, path) \
             VALUES (1, 0, CAST('/m/a.mp3' AS BLOB))",
            [],
        )
        .unwrap();
        for (target, body) in STEPS {
            locked_step(&conn, target, body).unwrap();
        }
        let v: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, SCHEMA_VERSION);
        let mtime: i64 = conn
            .query_row("SELECT mtime FROM tracks", [], |r| r.get(0))
            .unwrap();
        assert_eq!(mtime, 7);
        let items: i64 = conn
            .query_row("SELECT COUNT(*) FROM playlist_items", [], |r| r.get(0))
            .unwrap();
        assert_eq!(items, 1);
        assert!(conn.is_autocommit());
    }

    #[test]
    fn concurrent_first_open_succeeds() {
        use std::sync::{Arc, Barrier};
        for case in ["fresh", "v3", "v6", "v7", "v8"] {
            for i in 0..10 {
                let dir = crate::config::test_dir(&format!("db-race-{case}-{i}"));
                let path = dir.join("library.db");
                if case == "v3" {
                    let conn = Connection::open(&path).unwrap();
                    conn.execute_batch(SCHEMA_V1).unwrap();
                    conn.execute_batch(
                        "INSERT INTO tracks (path, mtime, size) VALUES ('/m/a.mp3', 1, 2); \
                         INSERT INTO playlists (id, name, position) VALUES (1, 'P', 0); \
                         INSERT INTO playlist_items (playlist_id, position, path) \
                         VALUES (1, 0, '/m/a.mp3'); \
                         PRAGMA user_version = 3;",
                    )
                    .unwrap();
                }
                if case == "v6" {
                    let conn = Connection::open(&path).unwrap();
                    conn.execute_batch(SCHEMA_V1).unwrap();
                    conn.execute_batch(
                        "ALTER TABLE tracks ADD COLUMN rg_track_gain REAL; \
                         ALTER TABLE tracks ADD COLUMN rg_track_peak REAL; \
                         ALTER TABLE tracks ADD COLUMN rg_album_gain REAL; \
                         ALTER TABLE tracks ADD COLUMN rg_album_peak REAL; \
                         INSERT INTO tracks (path, mtime, size) \
                         VALUES (CAST('/m/a.mp3' AS BLOB), 1, 2); \
                         INSERT INTO playlists (id, name, position) VALUES (1, 'P', 0); \
                         INSERT INTO playlist_items (playlist_id, position, path) \
                         VALUES (1, 0, CAST('/m/a.mp3' AS BLOB)); \
                         PRAGMA user_version = 6;",
                    )
                    .unwrap();
                }
                if case == "v7" {
                    let conn = Connection::open(&path).unwrap();
                    migrate_to(&conn, 7);
                    conn.execute_batch(
                        "INSERT INTO playlists (id, name, position) VALUES (1, 'P', 0); \
                         INSERT INTO playlist_items (playlist_id, position, path) \
                         VALUES (1, 0, CAST('/m/a.mp3' AS BLOB));",
                    )
                    .unwrap();
                }
                if case == "v8" {
                    let conn = Connection::open(&path).unwrap();
                    migrate_to(&conn, 8);
                    conn.execute_batch(
                        "INSERT INTO playlists (id, name, position) VALUES (1, 'P', 0); \
                         INSERT INTO playlist_items (playlist_id, position, path) \
                         VALUES (1, 0, CAST('/m/a.mp3' AS BLOB));",
                    )
                    .unwrap();
                }
                let barrier = Arc::new(Barrier::new(2));
                let handles: Vec<_> = (0..2)
                    .map(|_| {
                        let (b, p) = (barrier.clone(), path.clone());
                        std::thread::spawn(move || {
                            b.wait();
                            let conn = open(&p)?;
                            conn.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
                        })
                    })
                    .collect();
                for h in handles {
                    assert_eq!(
                        h.join().unwrap().unwrap(),
                        SCHEMA_VERSION,
                        "{case} round {i}"
                    );
                }
                let conn = open(&path).unwrap();
                let v: i64 = conn
                    .pragma_query_value(None, "user_version", |r| r.get(0))
                    .unwrap();
                assert_eq!(v, SCHEMA_VERSION, "{case} round {i}");
                assert!(
                    load_play_stats(&conn).unwrap().is_empty(),
                    "{case} round {i}"
                );
                assert!(load_loudness(&conn).unwrap().is_empty(), "{case} round {i}");
                if case == "v7" || case == "v8" {
                    let items = rows(&conn, "SELECT * FROM playlist_items");
                    assert_eq!(items.len(), 1, "{case} round {i}");
                }
                if case == "v3" {
                    let items: i64 = conn
                        .query_row("SELECT COUNT(*) FROM playlist_items", [], |r| r.get(0))
                        .unwrap();
                    let tracks: i64 = conn
                        .query_row("SELECT COUNT(*) FROM tracks", [], |r| r.get(0))
                        .unwrap();
                    assert_eq!((items, tracks), (1, 0), "{case} round {i}");
                }
                if case == "v6" {
                    let t = get_track(&conn, Path::new("/m/a.mp3")).unwrap().unwrap();
                    assert_eq!(t.added_at, Some(1), "{case} round {i}");
                    let items: i64 = conn
                        .query_row("SELECT COUNT(*) FROM playlist_items", [], |r| r.get(0))
                        .unwrap();
                    assert_eq!(items, 1, "{case} round {i}");
                }
                drop(conn);
                let _ = std::fs::remove_dir_all(&dir);
            }
        }
    }

    #[test]
    fn migrate_twice_is_noop() {
        let conn = open_memory().unwrap();
        migrate(&conn).unwrap();
        let v: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, SCHEMA_VERSION);
    }

    #[test]
    fn mark_seen_under_protects_nested_subtree() {
        let mut conn = open_memory().unwrap();
        let tx = conn.transaction().unwrap();
        upsert_track(&tx, &track("/m/a.mp3", "a")).unwrap();
        upsert_track(&tx, &track("/m/sub/b.mp3", "b")).unwrap();
        upsert_track(&tx, &track("/other/c.mp3", "c")).unwrap();
        tx.commit().unwrap();
        clear_seen(&conn, &[PathBuf::from("/m")]).unwrap();
        mark_seen_under(&conn, &[PathBuf::from("/m/sub")]).unwrap();
        assert_eq!(delete_unseen(&conn).unwrap(), 1);
        let left: Vec<_> = load_tracks(&conn)
            .unwrap()
            .into_iter()
            .map(|t| t.path)
            .collect();
        assert!(left.contains(&PathBuf::from("/m/sub/b.mp3")));
        assert!(left.contains(&PathBuf::from("/other/c.mp3")));
        assert_eq!(left.len(), 2);
    }

    #[test]
    fn mark_seen_under_covers_the_exact_path() {
        let mut conn = open_memory().unwrap();
        let tx = conn.transaction().unwrap();
        upsert_track(&tx, &track("/m/l.mp3", "l")).unwrap();
        upsert_track(&tx, &track("/m/b.mp3", "b")).unwrap();
        tx.commit().unwrap();
        clear_seen(&conn, &[PathBuf::from("/m")]).unwrap();
        mark_seen_under(&conn, &[PathBuf::from("/m/l.mp3")]).unwrap();
        assert_eq!(delete_unseen(&conn).unwrap(), 1);
        let left: Vec<_> = load_tracks(&conn)
            .unwrap()
            .into_iter()
            .map(|t| t.path)
            .collect();
        assert_eq!(left, vec![PathBuf::from("/m/l.mp3")]);
    }

    #[test]
    fn upsert_one_inserts_then_updates() {
        let conn = open_memory().unwrap();
        upsert_one(&conn, &track("/m/dl/a.opus", "A")).unwrap();
        let a = get_track(&conn, Path::new("/m/dl/a.opus"))
            .unwrap()
            .unwrap();
        assert_eq!(a.title.as_deref(), Some("A"));
        upsert_one(&conn, &track("/m/dl/a.opus", "B")).unwrap();
        let a = get_track(&conn, Path::new("/m/dl/a.opus"))
            .unwrap()
            .unwrap();
        assert_eq!(a.title.as_deref(), Some("B"));
        assert_eq!(load_tracks(&conn).unwrap().len(), 1);
    }

    #[test]
    fn tracks_upsert_and_seen() {
        let mut conn = open_memory().unwrap();
        let tx = conn.transaction().unwrap();
        upsert_track(&tx, &track("/m/a.mp3", "a")).unwrap();
        upsert_track(&tx, &track("/m/b.mp3", "b")).unwrap();
        upsert_track(&tx, &track("/other/c.mp3", "c")).unwrap();
        tx.commit().unwrap();
        let tx = conn.transaction().unwrap();
        upsert_track(&tx, &track("/m/a.mp3", "a2")).unwrap();
        tx.commit().unwrap();
        assert_eq!(load_tracks(&conn).unwrap().len(), 3);
        let a = get_track(&conn, Path::new("/m/a.mp3")).unwrap().unwrap();
        assert_eq!(a.title.as_deref(), Some("a2"));

        clear_seen(&conn, &[PathBuf::from("/m")]).unwrap();
        let tx = conn.transaction().unwrap();
        mark_seen(&tx, Path::new("/m/a.mp3")).unwrap();
        tx.commit().unwrap();
        assert_eq!(delete_unseen(&conn).unwrap(), 1);
        let left: Vec<_> = load_tracks(&conn)
            .unwrap()
            .into_iter()
            .map(|t| t.path)
            .collect();
        assert!(left.contains(&PathBuf::from("/m/a.mp3")));
        assert!(left.contains(&PathBuf::from("/other/c.mp3")));
        assert_eq!(
            stamps(&conn).unwrap()[Path::new("/m/a.mp3").as_os_str()],
            (1, 2)
        );
    }

    #[test]
    fn clear_seen_is_a_subtree_range() {
        let mut conn = open_memory().unwrap();
        let tx = conn.transaction().unwrap();
        for p in ["/m/x.mp3", "/m/sub/y.mp3", "/m2/z.mp3", "/other/c.mp3"] {
            upsert_track(&tx, &track(p, "t")).unwrap();
        }
        tx.commit().unwrap();
        clear_seen(&conn, &[PathBuf::from("/m/")]).unwrap();
        assert_eq!(delete_unseen(&conn).unwrap(), 2);
        let left: Vec<_> = load_tracks(&conn)
            .unwrap()
            .into_iter()
            .map(|t| t.path)
            .collect();
        assert_eq!(
            left,
            [PathBuf::from("/m2/z.mp3"), PathBuf::from("/other/c.mp3")]
        );
        clear_seen(&conn, &[PathBuf::from("/")]).unwrap();
        assert_eq!(delete_unseen(&conn).unwrap(), 2);
    }

    #[test]
    fn clear_seen_covers_the_path_itself() {
        let mut conn = open_memory().unwrap();
        let tx = conn.transaction().unwrap();
        for p in ["/m/a.wav", "/m/a.wav/x.wav", "/m/a.wav2", "/m/b.wav"] {
            upsert_track(&tx, &track(p, "t")).unwrap();
        }
        tx.commit().unwrap();
        // Left unseen by a scan that was cut off.
        let n = conn
            .execute(
                "UPDATE tracks SET seen = 0 WHERE path = ?1",
                params![path_bytes(Path::new("/m/b.wav"))],
            )
            .unwrap();
        assert_eq!(n, 1);
        clear_seen(&conn, &[PathBuf::from("/m/a.wav")]).unwrap();
        assert_eq!(delete_unseen(&conn).unwrap(), 2);
        let left: Vec<_> = load_tracks(&conn)
            .unwrap()
            .into_iter()
            .map(|t| t.path)
            .collect();
        assert_eq!(
            left,
            [PathBuf::from("/m/a.wav2"), PathBuf::from("/m/b.wav")]
        );
    }

    #[test]
    fn delete_outside_roots_keeps_only_roots() {
        let mut conn = open_memory().unwrap();
        let tx = conn.transaction().unwrap();
        for p in ["/m/a/x.mp3", "/m/ab/y.mp3", "/n/z.mp3"] {
            upsert_track(&tx, &track(p, "t")).unwrap();
        }
        tx.commit().unwrap();
        assert_eq!(delete_outside_roots(&conn, &[]).unwrap(), 0);
        assert_eq!(
            delete_outside_roots(&conn, &[PathBuf::from("/m/a")]).unwrap(),
            2
        );
        let left: Vec<_> = load_tracks(&conn)
            .unwrap()
            .into_iter()
            .map(|t| t.path)
            .collect();
        assert_eq!(left, [PathBuf::from("/m/a/x.mp3")]);
    }

    #[test]
    fn delete_outside_roots_keeps_eq_auto_rows() {
        let mut conn = open_memory().unwrap();
        let tx = conn.transaction().unwrap();
        for p in ["/m/a/x.mp3", "/n/z.mp3"] {
            upsert_track(&tx, &track(p, "t")).unwrap();
        }
        tx.commit().unwrap();
        for p in ["/m/a/x.mp3", "/n/z.mp3", "/elsewhere/free.mp3"] {
            conn.execute(
                "INSERT INTO eq_auto (path, preset) VALUES (?1, 'Pop')",
                params![p.as_bytes()],
            )
            .unwrap();
        }
        // Trailing slash root keeps its tracks.
        assert_eq!(
            delete_outside_roots(&conn, &[PathBuf::from("/m/a/")]).unwrap(),
            1
        );
        assert!(get_track(&conn, Path::new("/n/z.mp3")).unwrap().is_none());
        let mut stmt = conn
            .prepare("SELECT path FROM eq_auto ORDER BY path")
            .unwrap();
        let rows: Vec<Vec<u8>> = stmt
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(
            rows,
            [
                b"/elsewhere/free.mp3".to_vec(),
                b"/m/a/x.mp3".to_vec(),
                b"/n/z.mp3".to_vec()
            ]
        );
    }

    #[test]
    fn refuses_newer_schema() {
        let conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "user_version", SCHEMA_VERSION + 1)
            .unwrap();
        assert!(migrate(&conn).is_err());
        let v: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, SCHEMA_VERSION + 1);
    }

    #[test]
    fn v5_migrates_to_v6_keeping_rows() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA_V1).unwrap();
        conn.execute_batch(
            "INSERT INTO tracks (path, mtime, size, title) VALUES (CAST('/m/a.mp3' AS BLOB), 1234, 2, 'Known'); \
             INSERT INTO playlists (id, name, position) VALUES (1, 'Rock', 0); \
             INSERT INTO playlist_items (playlist_id, position, path) VALUES (1, 0, CAST('/m/a.mp3' AS BLOB)); \
             INSERT INTO eq_auto (path, preset) VALUES (CAST('/m/a.mp3' AS BLOB), 'Pop'); \
             PRAGMA user_version = 5;",
        )
        .unwrap();
        migrate(&conn).unwrap();
        let v: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, SCHEMA_VERSION);
        let t = get_track(&conn, Path::new("/m/a.mp3")).unwrap().unwrap();
        assert_eq!(t.title.as_deref(), Some("Known"));
        assert_eq!(t.meta, Meta::Stale);
        assert_eq!(t.replay_gain, ReplayGain::default());
        let lists = load_playlists(&conn).unwrap();
        assert_eq!(lists[0].tracks[0].title.as_deref(), Some("Known"));
        assert_eq!(
            eq_auto_get(&conn, Path::new("/m/a.mp3"))
                .unwrap()
                .as_deref(),
            Some("Pop")
        );
        assert_eq!(
            stamps(&conn).unwrap()[Path::new("/m/a.mp3").as_os_str()],
            (-1, 2)
        );
        assert!(crate::app::needs_rescan(
            &load_tracks(&conn).unwrap(),
            || vec![PathBuf::from("/m")]
        ));
    }

    #[test]
    fn replay_gain_roundtrip() {
        let mut conn = open_memory().unwrap();
        let full = ReplayGain {
            track_gain_db: Some(-6.54),
            track_peak: Some(0.988553),
            album_gain_db: Some(-7.1),
            album_peak: Some(1.0),
        };
        let part = ReplayGain {
            track_gain_db: Some(-3.0),
            ..Default::default()
        };
        let tx = conn.transaction().unwrap();
        upsert_track(
            &tx,
            &Track {
                replay_gain: full,
                ..track("/m/a.mp3", "A")
            },
        )
        .unwrap();
        upsert_track(
            &tx,
            &Track {
                replay_gain: part,
                ..track("/m/b.mp3", "B")
            },
        )
        .unwrap();
        tx.commit().unwrap();

        let rg = |conn: &Connection, p: &str| {
            get_track(conn, Path::new(p)).unwrap().unwrap().replay_gain
        };
        assert_eq!(rg(&conn, "/m/a.mp3"), full);
        assert_eq!(rg(&conn, "/m/b.mp3"), part);
        let all = load_tracks(&conn).unwrap();
        assert_eq!(all[0].replay_gain, full);
        assert_eq!(all[1].replay_gain, part);

        let mut p = Playlist::new("Rock");
        p.add([
            Track::from_path("/m/a.mp3".into()),
            Track::from_path("/m/b.mp3".into()),
        ]);
        save_playlist(&mut conn, &mut p, 0).unwrap();
        let lists = load_playlists(&conn).unwrap();
        assert_eq!(lists[0].tracks[0].replay_gain, full);
        assert_eq!(lists[0].tracks[1].replay_gain, part);

        let tx = conn.transaction().unwrap();
        upsert_track(&tx, &track("/m/a.mp3", "A")).unwrap();
        tx.commit().unwrap();
        assert_eq!(rg(&conn, "/m/a.mp3"), ReplayGain::default());
    }

    #[test]
    fn stored_out_of_range_gain_is_dropped_on_load() {
        let mut conn = open_memory().unwrap();
        let rg = ReplayGain {
            track_gain_db: Some(800.0),
            track_peak: Some(0.5),
            album_gain_db: Some(-65.0),
            album_peak: Some(1.0),
        };
        let tx = conn.transaction().unwrap();
        upsert_track(
            &tx,
            &Track {
                replay_gain: rg,
                ..track("/m/a.mp3", "A")
            },
        )
        .unwrap();
        tx.commit().unwrap();
        let want = ReplayGain {
            track_gain_db: None,
            album_gain_db: None,
            ..rg
        };
        assert_eq!(
            get_track(&conn, Path::new("/m/a.mp3"))
                .unwrap()
                .unwrap()
                .replay_gain,
            want
        );
        assert_eq!(load_tracks(&conn).unwrap()[0].replay_gain, want);
    }

    #[test]
    fn v4_text_paths_migrate() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA_V1).unwrap();
        conn.execute_batch(
            "INSERT INTO tracks (path, mtime, size, title) VALUES ('/m/a.mp3', 1, 2, 'Known'); \
             INSERT INTO playlists (id, name, position) VALUES (1, 'Rock', 0); \
             INSERT INTO playlist_items (playlist_id, position, path) VALUES (1, 0, '/m/a.mp3'); \
             INSERT INTO eq_auto (path, preset) VALUES ('/m/a.mp3', 'Pop'); \
             PRAGMA user_version = 4;",
        )
        .unwrap();
        migrate(&conn).unwrap();
        let t = get_track(&conn, Path::new("/m/a.mp3")).unwrap().unwrap();
        assert_eq!(t.title.as_deref(), Some("Known"));
        let lists = load_playlists(&conn).unwrap();
        assert_eq!(lists[0].tracks[0].title.as_deref(), Some("Known"));
        assert_eq!(
            eq_auto_get(&conn, Path::new("/m/a.mp3"))
                .unwrap()
                .as_deref(),
            Some("Pop")
        );
        let n: i64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE name = 'idx_tracks_artist_album'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 0);
    }

    #[test]
    fn upsert_skips_unstorable_meta() {
        let mut conn = open_memory().unwrap();
        let tx = conn.transaction().unwrap();
        upsert_track(
            &tx,
            &Track {
                meta: Meta::Unread,
                ..track("/m/u.mp3", "u")
            },
        )
        .unwrap();
        upsert_track(
            &tx,
            &Track {
                meta: Meta::Missing,
                ..track("/m/x.mp3", "x")
            },
        )
        .unwrap();
        tx.commit().unwrap();
        assert!(load_tracks(&conn).unwrap().is_empty());
        let tx = conn.transaction().unwrap();
        upsert_track(&tx, &track("/m/a.mp3", "a")).unwrap();
        upsert_track(
            &tx,
            &Track {
                meta: Meta::Stale,
                ..track("/m/a.mp3", "a")
            },
        )
        .unwrap();
        tx.commit().unwrap();
        assert_eq!(
            get_track(&conn, Path::new("/m/a.mp3"))
                .unwrap()
                .unwrap()
                .meta,
            Meta::Stale
        );
        assert_eq!(
            stamps(&conn).unwrap()[Path::new("/m/a.mp3").as_os_str()],
            (-1, 2)
        );
    }

    #[test]
    fn non_utf8_path_roundtrip() {
        let mut conn = open_memory().unwrap();
        let p = PathBuf::from(std::ffi::OsStr::from_bytes(b"/m/bad\xff.mp3"));
        let tx = conn.transaction().unwrap();
        upsert_track(
            &tx,
            &Track {
                path: p.clone(),
                ..track("x", "bad")
            },
        )
        .unwrap();
        tx.commit().unwrap();
        assert!(get_track(&conn, &p).unwrap().is_some());
        assert_eq!(stamps(&conn).unwrap()[p.as_os_str()], (1, 2));
    }

    #[test]
    fn track_cols_as_follows_track_cols() {
        assert!(TRACK_COLS.starts_with("path,"));
        let cols = track_cols_as("i.path", "t");
        assert!(cols.starts_with("i.path, t.mtime, t.size,"));
        assert!(cols.ends_with("t.rg_album_peak, t.added_at"));
        assert_eq!(cols.matches(',').count(), TRACK_COLS.matches(',').count());
    }

    #[test]
    fn playlist_roundtrip() {
        let mut conn = open_memory().unwrap();
        let tx = conn.transaction().unwrap();
        upsert_track(&tx, &track("/m/a.mp3", "Known")).unwrap();
        tx.commit().unwrap();

        let mut p = Playlist::new("Rock");
        p.add([
            Track::from_path("/m/a.mp3".into()),
            Track::from_path("/m/unknown.flac".into()),
        ]);
        save_playlist(&mut conn, &mut p, 0).unwrap();
        assert!(p.id.is_some() && !p.dirty);
        let mut q = Playlist::new("Default");
        save_playlist(&mut conn, &mut q, 1).unwrap();

        let lists = load_playlists(&conn).unwrap();
        assert_eq!(lists.len(), 2);
        assert_eq!(lists[0].name, "Rock");
        assert_eq!(lists[0].tracks[0].title.as_deref(), Some("Known"));
        assert_eq!(lists[0].tracks[1].path, PathBuf::from("/m/unknown.flac"));
        assert_eq!(lists[0].tracks[1].title, None);

        // Re-save with fewer items replaces them.
        p.remove(&[0].into_iter().collect());
        save_playlist(&mut conn, &mut p, 0).unwrap();
        assert_eq!(load_playlists(&conn).unwrap()[0].tracks.len(), 1);

        delete_playlist(&conn, p.id.unwrap()).unwrap();
        let n: i64 = conn
            .query_row("SELECT count(*) FROM playlist_items", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0);
    }

    #[test]
    fn eq_auto() {
        let conn = open_memory().unwrap();
        let p = Path::new("/m/a.mp3");
        assert_eq!(eq_auto_get(&conn, p).unwrap(), None);
        eq_auto_set(&conn, p, Some("Rock")).unwrap();
        eq_auto_set(&conn, p, Some("Pop")).unwrap();
        assert_eq!(eq_auto_get(&conn, p).unwrap().as_deref(), Some("Pop"));
        eq_auto_set(&conn, p, None).unwrap();
        assert_eq!(eq_auto_get(&conn, p).unwrap(), None);
    }

    #[test]
    fn eq_auto_forget_preset_removes_only_that_preset() {
        let conn = open_memory().unwrap();
        let (a, b) = (Path::new("/m/a.mp3"), Path::new("/m/b.mp3"));
        eq_auto_set(&conn, a, Some("Rock")).unwrap();
        eq_auto_set(&conn, b, Some("Pop")).unwrap();
        assert_eq!(eq_auto_forget_preset(&conn, "Rock").unwrap(), 1);
        assert_eq!(eq_auto_get(&conn, a).unwrap(), None);
        assert_eq!(eq_auto_get(&conn, b).unwrap().as_deref(), Some("Pop"));
    }

    #[test]
    fn delete_unseen_keeps_eq_auto_rows() {
        let mut conn = open_memory().unwrap();
        let tx = conn.transaction().unwrap();
        upsert_track(&tx, &track("/m/a.mp3", "A")).unwrap();
        upsert_track(&tx, &track("/m/b.mp3", "B")).unwrap();
        tx.commit().unwrap();
        eq_auto_set(&conn, Path::new("/m/a.mp3"), Some("Rock")).unwrap();
        eq_auto_set(&conn, Path::new("/m/b.mp3"), Some("Pop")).unwrap();
        clear_seen(&conn, &[PathBuf::from("/m")]).unwrap();
        let tx = conn.transaction().unwrap();
        mark_seen(&tx, Path::new("/m/b.mp3")).unwrap();
        tx.commit().unwrap();
        assert_eq!(delete_unseen(&conn).unwrap(), 1);
        let a = Path::new("/m/a.mp3");
        assert!(get_track(&conn, a).unwrap().is_none());
        assert_eq!(eq_auto_get(&conn, a).unwrap().as_deref(), Some("Rock"));
        upsert_one(&conn, &track("/m/a.mp3", "A")).unwrap();
        assert_eq!(eq_auto_get(&conn, a).unwrap().as_deref(), Some("Rock"));
        assert_eq!(
            eq_auto_get(&conn, Path::new("/m/b.mp3"))
                .unwrap()
                .as_deref(),
            Some("Pop")
        );
    }

    #[test]
    fn failed_v6_rolls_back_with_its_error() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA_V1).unwrap();
        conn.execute(
            "INSERT INTO tracks (path, mtime, size) VALUES (CAST('/m/a.mp3' AS BLOB), 7, 2)",
            [],
        )
        .unwrap();
        conn.execute_batch(
            "PRAGMA user_version = 5; \
             CREATE TRIGGER fail_v6 BEFORE UPDATE ON tracks \
             BEGIN SELECT RAISE(ABORT, 'forced v6 failure'); END;",
        )
        .unwrap();
        let err = migrate(&conn).unwrap_err();
        assert!(err.to_string().contains("forced v6 failure"), "{err}");
        let v: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, 5);
        assert!(!has_column(&conn, "tracks", "rg_track_gain").unwrap());
        assert!(conn.is_autocommit());
    }

    #[test]
    fn step_sets_version_after_its_body() {
        fn body_sees_old_version(conn: &Connection) -> rusqlite::Result<()> {
            let v: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
            assert_eq!(v, 5, "user_version written before the step body");
            Ok(())
        }
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA user_version = 5;").unwrap();
        locked_step(&conn, 6, body_sees_old_version).unwrap();
        let v: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, 6);
    }

    #[test]
    fn pre_v4_playlists_survive() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA_V1).unwrap();
        conn.execute_batch(
            "INSERT INTO tracks (path, mtime, size, title) VALUES ('/m/a.mp3', 1, 2, 'Known'); \
             INSERT INTO playlists (id, name, position) VALUES (1, 'Rock', 0); \
             INSERT INTO playlist_items (playlist_id, position, path) VALUES (1, 0, '/m/a.mp3'); \
             INSERT INTO playlist_items (playlist_id, position, path) VALUES (1, 1, '/m/b.mp3'); \
             PRAGMA user_version = 3;",
        )
        .unwrap();
        migrate(&conn).unwrap();
        let v: i64 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v, SCHEMA_VERSION);
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM tracks", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0);
        let lists = load_playlists(&conn).unwrap();
        assert_eq!(lists.len(), 1);
        assert_eq!(lists[0].name, "Rock");
        let paths: Vec<&Path> = lists[0].tracks.iter().map(|t| t.path.as_path()).collect();
        assert_eq!(paths, [Path::new("/m/a.mp3"), Path::new("/m/b.mp3")]);
    }

    #[test]
    fn measured_gain_needs_the_same_stamp() {
        let mut conn = open_memory().unwrap();
        let own = |n: f32| ReplayGain {
            track_gain_db: Some(-n),
            track_peak: Some(n / 16.0),
            album_gain_db: Some(-n - 0.5),
            album_peak: Some(n / 8.0),
        };
        let none = ReplayGain::default();
        let bad = PathBuf::from(OsString::from_vec(b"/m/bad\xff.wav".to_vec()));
        // (path, has a library row, stamp of the loudness row, its values, what is read)
        let cases = [
            (
                PathBuf::from("/m/fresh.wav"),
                true,
                Some((1, 2)),
                own(1.0),
                own(1.0),
            ),
            (
                PathBuf::from("/m/mtime.wav"),
                true,
                Some((3, 2)),
                own(2.0),
                none,
            ),
            (
                PathBuf::from("/m/size.wav"),
                true,
                Some((1, 3)),
                own(3.0),
                none,
            ),
            (
                PathBuf::from("/m/stale.wav"),
                true,
                Some((1, 2)),
                own(4.0),
                none,
            ),
            (PathBuf::from("/m/unmeasured.wav"), true, None, none, none),
            (
                PathBuf::from("/m/silent.wav"),
                true,
                Some((1, 2)),
                none,
                none,
            ),
            (bad, true, Some((1, 2)), own(5.0), own(5.0)),
            (
                PathBuf::from("/m/away.wav"),
                false,
                Some((1, 2)),
                own(6.0),
                none,
            ),
        ];
        let tx = conn.transaction().unwrap();
        for (path, in_library, ..) in &cases {
            if *in_library {
                let t = Track {
                    path: path.clone(),
                    ..track("x", "t")
                };
                upsert_track(&tx, &t).unwrap();
            }
        }
        mark_seen_stale(&tx, Path::new("/m/stale.wav")).unwrap();
        tx.commit().unwrap();
        let measured: Vec<Loudness> = cases
            .iter()
            .filter_map(|(path, _, stamp, gain, _)| {
                stamp.map(|stamp| Loudness {
                    path: path.clone(),
                    stamp,
                    gain: *gain,
                })
            })
            .collect();
        store_loudness(&conn, &measured).unwrap();
        let mut playlist = Playlist::new("L");
        playlist.tracks = cases
            .iter()
            .map(|c| Track::from_path(c.0.clone()))
            .collect();
        save_playlist(&mut conn, &mut playlist, 0).unwrap();

        let library = load_tracks(&conn).unwrap();
        let entries = load_playlists(&conn).unwrap().remove(0).tracks;
        assert_eq!(library.len(), 7);
        assert_eq!(entries.len(), cases.len());
        for ((path, in_library, _, _, read), entry) in cases.iter().zip(&entries) {
            let at = path.display();
            assert_eq!(entry.measured, *read, "playlist: {at}");
            let listed = library.iter().find(|t| &t.path == path);
            let got = get_track(&conn, path).unwrap();
            assert_eq!(listed.is_some(), *in_library, "{at}");
            assert_eq!(got.is_some(), *in_library, "{at}");
            if *in_library {
                assert_eq!(listed.unwrap().measured, *read, "library: {at}");
                assert_eq!(got.unwrap().measured, *read, "one track: {at}");
            }
        }

        let loudness = "SELECT * FROM track_loudness ORDER BY path";
        let tags = "SELECT rg_track_gain, rg_track_peak, rg_album_gain, rg_album_peak \
                    FROM tracks ORDER BY path";
        let before = (rows(&conn, loudness), rows(&conn, tags));
        for (path, ..) in cases.iter().filter(|c| c.1) {
            let t = Track {
                path: path.clone(),
                measured: own(9.0),
                ..track("x", "again")
            };
            upsert_one(&conn, &t).unwrap();
        }
        assert_eq!((rows(&conn, loudness), rows(&conn, tags)), before);
    }

    #[test]
    fn loudness_is_replaced_whole() {
        let conn = open_memory().unwrap();
        store_loudness(&conn, &[]).unwrap();
        assert!(load_loudness(&conn).unwrap().is_empty());
        let row = |path: &str, stamp, n: f32| Loudness {
            path: PathBuf::from(path),
            stamp,
            gain: ReplayGain {
                track_gain_db: Some(-n - 0.1),
                track_peak: Some(n / 7.0),
                album_gain_db: Some(-n - 0.3),
                album_peak: Some(n / 3.0),
            },
        };
        let stored = |rows: &[&Loudness]| -> HashMap<PathBuf, Loudness> {
            rows.iter()
                .map(|r| (r.path.clone(), (*r).clone()))
                .collect()
        };
        upsert_one(&conn, &track("/m/a.mp3", "A")).unwrap();
        // The stamp of `/m/a.mp3` in `tracks` is (1, 2), so this row is stale.
        let a = row("/m/a.mp3", (9, 9), 1.0);
        let b = row("/m/b.mp3", (1, 2), 2.0);
        store_loudness(&conn, &[a.clone(), b.clone()]).unwrap();
        assert_eq!(load_loudness(&conn).unwrap(), stored(&[&a, &b]));

        let mut again = row("/m/a.mp3", (5, 6), 3.0);
        again.gain.album_gain_db = None;
        again.gain.album_peak = None;
        store_loudness(&conn, std::slice::from_ref(&again)).unwrap();
        assert_eq!(load_loudness(&conn).unwrap(), stored(&[&again, &b]));

        conn.execute_batch(
            "CREATE TEMP TRIGGER fail_bad BEFORE INSERT ON track_loudness \
             WHEN NEW.path = CAST('/m/b.mp3' AS BLOB) BEGIN SELECT RAISE(ABORT, 'boom'); END;",
        )
        .unwrap();
        let two = [row("/m/a.mp3", (7, 8), 4.0), row("/m/b.mp3", (7, 8), 5.0)];
        assert!(store_loudness(&conn, &two).is_err());
        assert_eq!(load_loudness(&conn).unwrap(), stored(&[&again, &b]));
    }

    #[test]
    fn tags_written_follows_the_file() {
        const OLD: (i64, i64) = (1, 2);
        const NEW: (i64, i64) = (10, 20);
        const ADDED: i64 = 12345;
        #[derive(Clone, Copy, PartialEq)]
        enum Then {
            /// The loudness row is as before, or still absent.
            Untouched,
            /// New stamp, all four values.
            Followed,
            /// New stamp, track gain and peak only.
            LostAlbum,
        }
        use Then::{Followed, LostAlbum, Untouched};
        type Edit = fn(&mut Track);
        /// Name, set-up of the track, the edit, library row, stamp of the loudness row, outcome.
        type Case = (&'static str, Edit, Edit, bool, Option<(i64, i64)>, Then);
        let keep: Edit = |_| {};
        let other_title: Edit = |t| t.title = Some("New".into());
        let other_artist: Edit = |t| t.artist = Some("B".into());
        let with_album_artist: Edit = |t| t.album_artist = Some("AA".into());
        let no_album: Edit = |t| t.album = None;
        let cases: [Case; 12] = [
            ("title", keep, other_title, true, Some(OLD), Followed),
            (
                "album",
                keep,
                |t| t.album = Some("Y".into()),
                true,
                Some(OLD),
                LostAlbum,
            ),
            (
                "album artist",
                with_album_artist,
                |t| t.album_artist = Some("BB".into()),
                true,
                Some(OLD),
                LostAlbum,
            ),
            (
                "artist under an album artist",
                with_album_artist,
                other_artist,
                true,
                Some(OLD),
                Followed,
            ),
            ("artist", keep, other_artist, true, Some(OLD), LostAlbum),
            (
                "case and outer spaces",
                keep,
                |t| t.album = Some(" x ".into()),
                true,
                Some(OLD),
                Followed,
            ),
            ("no album", no_album, other_title, true, Some(OLD), Followed),
            (
                "stale loudness row",
                keep,
                |t| t.album = Some("Y".into()),
                true,
                Some((1, 3)),
                Untouched,
            ),
            ("no loudness row", keep, other_title, true, None, Untouched),
            (
                "no library row",
                keep,
                other_title,
                false,
                Some(OLD),
                LostAlbum,
            ),
            (
                "same stamp",
                keep,
                |t| {
                    t.title = Some("New".into());
                    t.meta = Meta::Read { mtime: OLD.0 };
                    t.size = OLD.1;
                },
                true,
                Some(OLD),
                Followed,
            ),
            (
                "file cannot be stat'ed",
                keep,
                |t| {
                    t.title = Some("New".into());
                    t.meta = Meta::Missing;
                },
                true,
                Some(OLD),
                Untouched,
            ),
        ];
        let gain = ReplayGain {
            track_gain_db: Some(-1.5),
            track_peak: Some(0.25),
            album_gain_db: Some(-2.5),
            album_peak: Some(0.5),
        };
        for (name, setup, edit, in_library, loudness, then) in cases {
            let conn = open_memory().unwrap();
            let path = PathBuf::from("/m/a.mp3");
            let mut before = Track {
                album: Some("X".into()),
                ..track("/m/a.mp3", "Old")
            };
            setup(&mut before);
            if in_library {
                upsert_one(&conn, &before).unwrap();
                conn.execute("UPDATE tracks SET added_at = ?1", [ADDED])
                    .unwrap();
            }
            if let Some(stamp) = loudness {
                let row = Loudness {
                    path: path.clone(),
                    stamp,
                    gain,
                };
                store_loudness(&conn, &[row]).unwrap();
            }
            let mut after = before.clone();
            (after.meta, after.size) = (Meta::Read { mtime: NEW.0 }, NEW.1);
            edit(&mut after);
            let stored = load_loudness(&conn).unwrap();
            let listed = get_track(&conn, &path).unwrap();

            tags_written(&conn, OLD, &after).unwrap();

            let stamp = after.meta.db_mtime().map(|mtime| (mtime, after.size));
            let mut expected = stored;
            if then != Untouched {
                let row = expected.get_mut(&path).unwrap();
                row.stamp = stamp.unwrap();
                if then == LostAlbum {
                    row.gain.album_gain_db = None;
                    row.gain.album_peak = None;
                }
            }
            assert_eq!(load_loudness(&conn).unwrap(), expected, "{name}");

            let track_row = match stamp {
                Some(stamp) if in_library => Some(Track {
                    added_at: Some(ADDED),
                    measured: expected
                        .get(&path)
                        .filter(|row| row.stamp == stamp)
                        .map(|row| row.gain)
                        .unwrap_or_default(),
                    ..after
                }),
                _ => listed,
            };
            assert_eq!(get_track(&conn, &path).unwrap(), track_row, "{name}");
        }
    }

    #[test]
    fn meta_round_trips_through_every_reader() {
        let mut conn = open_memory().unwrap();
        let with = |p: &str, meta| Track {
            meta,
            ..track(p, p)
        };
        let a = with(
            "/m/a.wav",
            Meta::Read {
                mtime: 1_700_000_000,
            },
        );
        let b = with("/m/b.wav", Meta::Stale);
        let c = with("/m/c.wav", Meta::Unread);
        let d = with("/m/d.wav", Meta::Missing);
        let tx = conn.transaction().unwrap();
        for t in [&a, &b, &c, &d] {
            upsert_track(&tx, t).unwrap();
        }
        tx.commit().unwrap();
        let strip = |mut t: Track| {
            t.added_at = None;
            t
        };
        let loaded = load_tracks(&conn).unwrap();
        assert!(loaded.iter().all(|t| t.added_at.is_some()));
        let loaded: Vec<Track> = loaded.into_iter().map(strip).collect();
        assert_eq!(loaded, [a.clone(), b.clone()]);
        let ra = get_track(&conn, &a.path).unwrap().unwrap();
        assert!(ra.added_at.is_some());
        assert_eq!(Some(strip(ra)), Some(a.clone()));
        let rb = get_track(&conn, &b.path).unwrap().unwrap();
        assert!(rb.added_at.is_some());
        assert_eq!(Some(strip(rb)), Some(b.clone()));
        assert_eq!(get_track(&conn, &c.path).unwrap(), None);
        assert_eq!(get_track(&conn, &d.path).unwrap(), None);
        let raw = |t: &Track| -> i64 {
            conn.query_row(
                "SELECT mtime FROM tracks WHERE path = ?",
                [path_bytes(&t.path)],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert_eq!(raw(&a), 1_700_000_000);
        assert_eq!(raw(&b), -1);
        let mut p = Playlist::new("L");
        p.tracks = vec![a.clone(), b.clone(), c.clone()];
        save_playlist(&mut conn, &mut p, 0).unwrap();
        let lists = load_playlists(&conn).unwrap();
        let metas: Vec<Meta> = lists[0].tracks.iter().map(|t| t.meta).collect();
        assert_eq!(
            metas,
            [
                Meta::Read {
                    mtime: 1_700_000_000
                },
                Meta::Stale,
                Meta::Unread
            ]
        );
        assert_eq!(lists[0].tracks[0].title, a.title);
    }
}
