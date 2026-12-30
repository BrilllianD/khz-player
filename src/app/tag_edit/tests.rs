use std::sync::mpsc;
use std::time::Instant;

use super::super::downloads::{announced, finish_upserts, now_playing};
use super::super::playlists::AddJob;
use super::*;
use crate::config::test_dir;
use crate::library::adder::AddEvent;
use crate::library::scanner::ScanEvent;
use crate::library::tag_write::{Change, Step, pause_at};
use crate::library::{ReplayGain, db, tags};

fn title(value: &str) -> TagEdit {
    TagEdit {
        title: Change::Set(value.into()),
        ..Default::default()
    }
}

fn wav(path: &Path, amplitude: f32) {
    let samples: Vec<f32> = (0..44100)
        .map(|i| amplitude * (i as f32 * 0.142).sin())
        .collect();
    crate::audio::decoder::fixtures::write_float_wav(path, 44100, &samples);
}

struct Lib {
    app: App,
    ports: TestPorts,
    root: PathBuf,
    files: Vec<PathBuf>,
}

/// An App with a database of its own that holds `names` in the root, all in list 0 too.
fn lib(test: &str, names: &[&str]) -> Lib {
    let root = test_dir(&format!("tag-edit-{test}"));
    let files: Vec<PathBuf> = names.iter().map(|n| root.join(n)).collect();
    let mut cfg = Config {
        library_roots: vec![root.clone()],
        ..Config::default()
    };
    cfg.video.enabled = false;
    let (mut app, ports) = App::for_test(cfg, None);
    app.db_path = root.join("library.db");
    let conn = db::open(&app.db_path).unwrap();
    for file in &files {
        wav(file, 0.5);
        db::upsert_one(&conn, &tags::read(file)).unwrap();
    }
    app.library = db::load_tracks(&conn).unwrap();
    app.db = Some(conn);
    app.playlists[0].add(app.library.clone());
    Lib {
        app,
        ports,
        root,
        files,
    }
}

/// Lets the runs end.
#[track_caller]
fn finish(app: &mut App) {
    let start = Instant::now();
    while app.tags_busy() {
        assert!(start.elapsed() < Duration::from_secs(10), "the run hangs");
        app.handle_tag_events();
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Makes the next job wait until the sender is used or dropped.
fn hold(app: &mut App) -> mpsc::Sender<()> {
    let (tx, rx) = mpsc::channel();
    app.tags.before_run = Some(Box::new(move || {
        let _ = rx.recv();
    }));
    tx
}

fn row_title(app: &App, path: &Path) -> Option<String> {
    let row = db::get_track(app.db.as_ref().unwrap(), path).unwrap();
    row.and_then(|t| t.title)
}

fn titles(tracks: &[Track]) -> Vec<Option<&str>> {
    tracks.iter().map(|t| t.title.as_deref()).collect()
}

fn file_title(path: &Path) -> Option<String> {
    tags::read(path).title
}

fn bytes(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap()
}

fn report(written: usize, failed: &[&Path], not_tried: usize) -> (usize, Vec<PathBuf>, usize) {
    (
        written,
        failed.iter().map(|p| p.to_path_buf()).collect(),
        not_tried,
    )
}

#[track_caller]
fn take_report(app: &mut App) -> (usize, Vec<PathBuf>, usize) {
    assert_eq!(app.tags.reports.len(), 1, "one report waits");
    let id = *app.tags.reports.keys().next().unwrap();
    let r = app.take_tag_report(id).expect("no report");
    assert_eq!(app.take_tag_report(id), None);
    let failed = r.failed.into_iter().map(|(p, _)| p).collect();
    (r.written, failed, r.not_tried)
}

#[test]
fn an_empty_list_or_edit_starts_nothing() {
    let mut l = lib("empty", &["a.wav"]);
    assert_eq!(l.app.write_tags(Vec::new(), title("New")), None);
    let none = l.app.write_tags(l.files.clone(), TagEdit::default());
    assert_eq!(none, None);
    assert!(!l.app.tags_busy());
    assert!(l.app.tags.reports.is_empty());
}

#[test]
fn the_new_tags_show_everywhere_without_a_scan() {
    let mut l = lib("everywhere", &["a.wav", "b.wav"]);
    let measured = ReplayGain {
        track_gain_db: Some(-4.0),
        ..Default::default()
    };
    let rows: Vec<db::Loudness> = l
        .files
        .iter()
        .map(|path| db::Loudness {
            path: path.clone(),
            stamp: tags::file_stamp(path).unwrap(),
            gain: measured,
        })
        .collect();
    let conn = l.app.db.as_ref().unwrap();
    db::store_loudness(conn, &rows).unwrap();
    l.app.library = db::load_tracks(conn).unwrap();
    l.app.playlists[0] = Playlist::new("A");
    l.app.playlists[0].add(l.app.library.clone());
    l.app.playlists[0].set_current(0);
    l.app.now = Some(now_playing(&l.files[0]));
    l.app.now_track = Some(l.app.library[0].clone());
    l.app.state = PlayerState::Playing;
    l.app.refresh_prefetch();
    assert_eq!(
        announced(&l.ports).pop(),
        Some((l.files[1].clone(), measured))
    );
    l.app.ui.modals.info = Some(l.app.library[0].clone());
    while l.ports.mpris.try_recv().is_ok() {}
    let library_gen = l.app.library_gen;

    let id = l
        .app
        .write_tags(l.files.clone(), title("New title"))
        .unwrap();
    assert_eq!(l.app.tag_run(id), Some((0, 2)));
    assert!(!l.app.tag_run_waits(id));
    finish(&mut l.app);

    let new = [Some("New title"); 2];
    for (file, row) in l.files.iter().zip(&l.app.library) {
        assert_eq!(file_title(file).as_deref(), Some("New title"));
        assert_eq!(row_title(&l.app, file).as_deref(), Some("New title"));
        assert_eq!(row.gain(), measured);
    }
    assert_eq!(titles(&l.app.library), new);
    assert_eq!(titles(&l.app.playlists[0].tracks), new);
    for t in &l.app.playlists[0].tracks {
        assert_eq!(t.gain(), measured, "in the playlist");
    }
    assert_eq!(l.app.library_gen, library_gen + 1);
    let now = l.app.now_track.as_ref().unwrap();
    assert_eq!(now.title.as_deref(), Some("New title"));
    let info = l.app.ui.modals.info.as_ref().unwrap();
    assert_eq!(info, &l.app.library[0]);
    let mpris: Vec<String> = std::iter::from_fn(|| l.ports.mpris.try_recv().ok())
        .map(|u| format!("{u:?}"))
        .collect();
    assert!(mpris.iter().any(|u| u.contains("New title")), "{mpris:?}");
    for next in announced(&l.ports) {
        assert_eq!(next, (l.files[1].clone(), measured));
    }
    assert_eq!(l.app.scans_started, 0);
    assert_eq!(take_report(&mut l.app), report(2, &[], 0));

    // A stopped player is not started either.
    l.app.state = PlayerState::Stopped;
    l.app.now = None;
    l.app.now_track = None;
    l.app.write_tags(l.files.clone(), title("Again"));
    finish(&mut l.app);
    announced(&l.ports);
    assert_eq!(titles(&l.app.library), [Some("Again"); 2]);
}

#[test]
fn a_run_waits_for_the_scan_and_goes_before_the_queued_one() {
    let mut l = lib("behind-scan", &["a.wav"]);
    let (scan_tx, scan) = job::fake::<ScanEvent>();
    l.app.scan = Some(scan);
    l.app
        .request_scan(ScanRequest::Full { force: false }, false);
    let before = bytes(&l.files[0]);
    let id = l.app.write_tags(l.files.clone(), title("New")).unwrap();
    l.app.handle_tag_events();
    assert!(l.app.tags.active.is_none());
    assert_eq!(l.app.tag_run(id), Some((0, 1)));
    assert!(l.app.tag_run_waits(id));
    assert!(bytes(&l.files[0]) == before);
    let notices = l.app.ui.toasts.len();

    scan_tx.send(ScanEvent::Error("boom".into())).unwrap();
    l.app.handle_scan_events();
    assert_eq!(l.app.scans_started, 0, "the queued scan overtook the run");
    assert!(l.app.scan.is_none() && l.app.scan_queued.is_some());
    assert_eq!(l.app.ui.toasts.len(), notices + 1, "queued is told twice");
    let release = hold(&mut l.app);
    l.app.handle_tag_events();
    assert!(l.app.tags.active.is_some());
    release.send(()).unwrap();
    finish(&mut l.app);
    assert_eq!(l.app.scans_started, 1);
    assert!(l.app.wait_for_scan());
    assert_eq!(row_title(&l.app, &l.files[0]).as_deref(), Some("New"));
}

#[test]
fn a_scan_asked_for_during_a_run_follows_it() {
    for (case, quiet) in [("visible", false), ("quiet", true)] {
        let mut l = lib(&format!("scan-behind-{case}"), &["a.wav"]);
        let release = hold(&mut l.app);
        l.app.write_tags(l.files.clone(), title("New"));
        l.app
            .request_scan(ScanRequest::Full { force: false }, quiet);
        // As the watcher asks.
        let changed = ScanRequest::Paths(l.files.clone().into());
        l.app.request_scan(changed, true);
        l.app.handle_tag_events();
        assert_eq!(l.app.scans_started, 0, "{case}");
        release.send(()).unwrap();
        finish(&mut l.app);
        assert_eq!(l.app.scans_started, 1, "{case}");
        assert_eq!(l.app.scan_quiet, quiet, "{case}");
        assert!(l.app.wait_for_scan(), "{case}");
    }
}

#[test]
fn roots_changed_during_the_scan_are_scanned_after_the_run() {
    let mut l = lib("roots", &["a.wav"]);
    let (scan_tx, scan) = job::fake::<ScanEvent>();
    l.app.scan = Some(scan);
    l.app.scan_roots = vec![l.root.join("old")];
    l.app.write_tags(l.files.clone(), title("New"));
    scan_tx
        .send(ScanEvent::Done {
            tracks: l.app.library.clone(),
            updated: 0,
            removed: 0,
            errors: Vec::new(),
        })
        .unwrap();
    l.app.handle_scan_events();
    assert_eq!(l.app.scans_started, 0);
    finish(&mut l.app);
    assert_eq!(l.app.scans_started, 1);
    assert!(l.app.wait_for_scan());
}

#[test]
fn a_run_waits_for_the_upsert() {
    let mut l = lib("behind-upsert", &["a.wav"]);
    l.app.owe_reload();
    l.app.handle_download_events();
    assert_eq!(l.app.dl.upserts_started.len(), 1);
    l.app.write_tags(l.files.clone(), title("New"));
    l.app.handle_tag_events();
    assert!(l.app.tags.active.is_none());
    finish_upserts(&mut l.app);
    finish(&mut l.app);
    assert_eq!(row_title(&l.app, &l.files[0]).as_deref(), Some("New"));
}

#[test]
fn an_upsert_and_an_owed_reload_wait_for_the_run() {
    let mut l = lib("upsert-behind", &["a.wav"]);
    let release = hold(&mut l.app);
    l.app.write_tags(l.files.clone(), title("New"));
    // As after a measurement, and after a download that ended.
    l.app.owe_reload();
    l.app.handle_download_events();
    l.app
        .dl
        .pending
        .push(Track::from_path(l.root.join("in.opus")));
    l.app.handle_download_events();
    assert!(l.app.dl.upserts_started.is_empty());
    release.send(()).unwrap();
    finish(&mut l.app);
    l.app.handle_download_events();
    assert_eq!(l.app.dl.upserts_started.len(), 1);
}

#[test]
fn an_add_job_cannot_bring_the_old_tags_back() {
    let mut l = lib("old-add", &["a.wav"]);
    let old = l.app.library[0].clone();
    let (tx, add) = AddJob::fake(0);
    l.app.add_job = Some(add);
    l.app.write_tags(l.files.clone(), title("New"));
    finish(&mut l.app);
    tx.send(AddEvent::Tracks(vec![old])).unwrap();
    tx.send(AddEvent::Done).unwrap();
    l.app.handle_add_events();
    assert_eq!(titles(&l.app.playlists[0].tracks), [Some("New"); 2]);
    assert_eq!(titles(&l.app.library), [Some("New")]);
    assert!(l.app.add_job.is_none() && l.app.tags.overtaken.is_empty());
}

#[test]
fn a_pending_upsert_cannot_bring_the_old_tags_back() {
    let mut l = lib("old-pending", &["a.wav"]);
    let old = l.app.library[0].clone();
    let release = hold(&mut l.app);
    l.app.write_tags(l.files.clone(), title("New"));
    // The same file downloaded twice.
    l.app.dl.pending.push(old.clone());
    l.app.dl.pending.push(old);
    release.send(()).unwrap();
    finish(&mut l.app);
    assert_eq!(titles(&l.app.playlists[0].tracks), [Some("New")]);
    l.app.handle_download_events();
    finish_upserts(&mut l.app);
    assert_eq!(row_title(&l.app, &l.files[0]).as_deref(), Some("New"));
    assert_eq!(titles(&l.app.library), [Some("New")]);
}

#[test]
fn a_file_outside_the_library_is_followed_and_gets_no_row() {
    let mut l = lib("outside", &["a.wav"]);
    let out = test_dir("tag-edit-outside-file").join("out.wav");
    wav(&out, 0.5);
    l.app.playlists[0].add([tags::read(&out)]);
    l.app.write_tags(vec![out.clone()], title("New"));
    finish(&mut l.app);
    assert_eq!(l.app.playlists[0].tracks[1].title.as_deref(), Some("New"));
    assert_eq!(row_title(&l.app, &out), None);
    assert_eq!(l.app.library.len(), 1);
}

#[test]
fn a_database_error_is_no_failed_file() {
    let mut l = lib("db-error", &["a.wav"]);
    let trigger = "CREATE TRIGGER fail_update BEFORE UPDATE ON tracks \
                   BEGIN SELECT RAISE(ABORT, 'boom'); END;";
    l.app.db.as_ref().unwrap().execute_batch(trigger).unwrap();
    l.app.write_tags(l.files.clone(), title("New"));
    finish(&mut l.app);
    assert_eq!(take_report(&mut l.app), report(1, &[], 0));
    assert_eq!(titles(&l.app.playlists[0].tracks), [Some("New")]);
    assert_ne!(row_title(&l.app, &l.files[0]).as_deref(), Some("New"));

    let conn = l.app.db.as_ref().unwrap();
    conn.execute_batch("DROP TRIGGER fail_update").unwrap();
    let start = Instant::now();
    l.app.request_scan(ScanRequest::Full { force: false }, true);
    while l.app.scan.is_some() {
        assert!(start.elapsed() < Duration::from_secs(10), "the scan hangs");
        l.app.handle_scan_events();
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(titles(&l.app.library), [Some("New")]);
}

#[test]
fn a_library_that_cannot_be_read_owes_a_reload() {
    for case in ["load", "open"] {
        let mut l = lib(&format!("no-load-{case}"), &["a.wav", "b.wav"]);
        if case == "load" {
            let conn = l.app.db.as_ref().unwrap();
            conn.execute(
                "UPDATE tracks SET size = 'x' WHERE path = ?1",
                [std::os::unix::ffi::OsStrExt::as_bytes(
                    l.files[1].as_os_str(),
                )],
            )
            .unwrap();
        } else {
            l.app.db_path = l.root.clone();
        }
        let library = l.app.library.clone();
        let library_gen = l.app.library_gen;
        l.app.write_tags(vec![l.files[0].clone()], title("New"));
        finish(&mut l.app);
        assert_eq!(take_report(&mut l.app), report(1, &[], 0), "{case}");
        assert_eq!(l.app.library, library, "{case}");
        assert_eq!(l.app.library_gen, library_gen, "{case}");
        let row = &l.app.playlists[0].tracks[0];
        assert_eq!(row.title.as_deref(), Some("New"), "{case}");
        l.app.handle_download_events();
        assert_eq!(l.app.dl.upserts_started.len(), 1, "{case}");
    }
}

#[test]
fn without_a_database_the_playlist_follows() {
    let mut l = lib("no-db", &["a.wav"]);
    l.app.db = None;
    l.app.library = Vec::new();
    l.app.db_path = l.root.join("never.db");
    l.app.write_tags(l.files.clone(), title("New"));
    finish(&mut l.app);
    assert_eq!(take_report(&mut l.app), report(1, &[], 0));
    assert_eq!(titles(&l.app.playlists[0].tracks), [Some("New")]);
    assert!(!l.root.join("never.db").exists());
}

#[test]
fn one_failure_does_not_stop_the_other_files() {
    let mut l = lib("missing", &["a.wav", "b.wav", "c.wav"]);
    std::fs::remove_file(&l.files[1]).unwrap();
    let mut paths = l.files.clone();
    paths.push(l.files[0].clone());
    let id = l.app.write_tags(paths, title("New")).unwrap();
    assert_eq!(l.app.tag_run(id), Some((0, 3)), "a path counts once");
    finish(&mut l.app);
    let why = &l.app.tags.reports.values().next().unwrap().failed[0].1;
    assert!(why.starts_with("opening the file failed"), "{why}");
    assert_eq!(take_report(&mut l.app), report(2, &[&l.files[1]], 0));
    for file in [&l.files[0], &l.files[2]] {
        assert_eq!(file_title(file).as_deref(), Some("New"));
    }
}

#[test]
fn a_panic_of_the_writer_fails_that_file_only() {
    let mut l = lib("panic", &["a.wav", "b.wav"]);
    let before = bytes(&l.files[0]);
    l.app.tags.before_run = Some(Box::new(|| {
        pause_at(Step::Check, || panic!("expected in test"));
    }));
    l.app.write_tags(l.files.clone(), title("New"));
    finish(&mut l.app);
    let why = &l.app.tags.reports.values().next().unwrap().failed[0].1;
    assert_eq!(why, "the tag writer panicked");
    assert_eq!(take_report(&mut l.app), report(1, &[&l.files[0]], 0));
    assert!(bytes(&l.files[0]) == before);
    assert_eq!(file_title(&l.files[1]).as_deref(), Some("New"));
}

/// Holds the job in the write of its first file, at the last look at the original, until the
/// sender is used; returns when the job is there.
fn hold_first_file(
    app: &mut App,
    start: impl FnOnce(&mut App),
    wait: Option<Duration>,
) -> mpsc::Sender<()> {
    let (there_tx, there) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    app.tags.before_run = Some(Box::new(move || {
        pause_at(Step::Compare, move || {
            there_tx.send(()).unwrap();
            match wait {
                Some(time) => std::thread::sleep(time),
                None => {
                    let _ = released.recv();
                }
            }
        });
    }));
    start(app);
    there.recv_timeout(Duration::from_secs(10)).unwrap();
    release
}

#[test]
fn cancel_stops_after_the_file_in_work() {
    let mut l = lib("cancel", &["a.wav", "b.wav", "c.wav"]);
    let before: Vec<Vec<u8>> = l.files.iter().map(|f| bytes(f)).collect();
    let files = l.files.clone();
    let mut id = None;
    let release = hold_first_file(&mut l.app, |a| id = a.write_tags(files, title("New")), None);
    l.app.cancel_tag_run(id.unwrap());
    release.send(()).unwrap();
    finish(&mut l.app);
    assert_eq!(take_report(&mut l.app), report(1, &[], 2));
    assert_eq!(file_title(&l.files[0]).as_deref(), Some("New"));
    assert!(bytes(&l.files[1]) == before[1] && bytes(&l.files[2]) == before[2]);
    let copies = std::fs::read_dir(&l.root).unwrap().filter(|e| {
        let name = e.as_ref().unwrap().file_name();
        name.to_string_lossy().starts_with(".khz-tag-")
    });
    assert_eq!(copies.count(), 0, "a copy was left behind");
}

#[test]
fn a_waiting_run_can_be_cancelled() {
    let mut l = lib("cancel-waiting", &["a.wav", "b.wav"]);
    let before = bytes(&l.files[0]);
    l.app.owe_reload();
    l.app.handle_download_events();
    let id = l.app.write_tags(l.files.clone(), title("New")).unwrap();
    l.app.request_scan(ScanRequest::Full { force: false }, true);
    l.app.cancel_tag_run(id);
    assert_eq!(l.app.tag_run(id), None);
    assert_eq!(take_report(&mut l.app), report(0, &[], 2));
    assert!(bytes(&l.files[0]) == before);
    assert_eq!(l.app.scans_started, 1, "the queued scan is left behind");
    assert!(l.app.wait_for_scan());
}

#[test]
fn a_run_has_its_own_report_and_cancel() {
    let mut l = lib("own", &["a.wav", "b.wav", "c.wav"]);
    let before = bytes(&l.files[2]);
    let release = hold(&mut l.app);
    let a = l.app.write_tags(l.files[..2].to_vec(), title("A")).unwrap();
    let b = l.app.write_tags(l.files[2..].to_vec(), title("B")).unwrap();
    let c = l.app.write_tags(l.files.clone(), title("C")).unwrap();
    assert!(a != b && b != c && a != c);
    assert_eq!(l.app.tag_run(c), Some((0, 3)));
    assert!(!l.app.tag_run_waits(a) && l.app.tag_run_waits(c));

    l.app.cancel_tag_run(c);
    assert_eq!(l.app.tag_run(c), None);
    assert_eq!(l.app.tag_run(b), Some((0, 1)), "B still waits");
    l.app.cancel_tag_run(b);
    assert_eq!(l.app.tag_run(b), None);
    assert_eq!(l.app.tag_run(a), Some((0, 2)));
    assert_eq!(l.app.take_tag_report(a), None, "A has not ended");

    release.send(()).unwrap();
    finish(&mut l.app);
    let counts = |app: &mut App, id| {
        let r = app.take_tag_report(id)?;
        Some((r.written, r.failed.len(), r.not_tried))
    };
    assert_eq!(counts(&mut l.app, c), Some((0, 0, 3)));
    assert_eq!(counts(&mut l.app, b), Some((0, 0, 1)));
    assert_eq!(counts(&mut l.app, a), Some((2, 0, 0)), "A goes on");
    assert_eq!(counts(&mut l.app, a), None);
    assert_eq!(file_title(&l.files[0]).as_deref(), Some("A"));
    assert!(bytes(&l.files[2]) == before);
}

#[test]
fn a_forgotten_run_goes_on_and_leaves_no_report() {
    let mut l = lib("forgotten", &["a.wav", "b.wav"]);
    let release = hold(&mut l.app);
    let active = l.app.write_tags(l.files.clone(), title("One")).unwrap();
    let waits = l.app.write_tags(l.files.clone(), title("Two")).unwrap();
    l.app.forget_tag_run(active);
    l.app.forget_tag_run(waits);
    release.send(()).unwrap();
    finish(&mut l.app);
    assert_eq!(file_title(&l.files[1]).as_deref(), Some("Two"));
    assert!(l.app.tags.reports.is_empty() && l.app.tags.unread.is_empty());

    // Forgotten after it ended.
    let ended = l.app.write_tags(l.files.clone(), title("Three")).unwrap();
    finish(&mut l.app);
    l.app.forget_tag_run(ended);
    assert!(l.app.tags.reports.is_empty() && l.app.tags.unread.is_empty());
}

#[test]
fn a_second_run_follows_the_first() {
    let mut l = lib("two-runs", &["a.wav"]);
    let release = hold(&mut l.app);
    l.app.write_tags(l.files.clone(), title("First"));
    l.app.write_tags(l.files.clone(), title("Second"));
    assert_eq!(l.app.tags.waiting.len(), 1);
    release.send(()).unwrap();
    finish(&mut l.app);
    assert_eq!(file_title(&l.files[0]).as_deref(), Some("Second"));
    assert_eq!(titles(&l.app.library), [Some("Second")]);
}

#[test]
fn a_lost_job_fails_the_file_in_work() {
    let mut l = lib("lost", &["a.wav", "b.wav", "c.wav"]);
    let (tx, job) = job::fake();
    l.app.tags.active = Some(Run::new(TagRunId(1), job, l.files.clone()));
    let mut track = tags::read(&l.files[0]);
    track.title = Some("New".into());
    let followed = Followed {
        track,
        stored: true,
    };
    tx.send(TagEvent::File(Ok(Box::new(followed)))).unwrap();
    l.app.handle_tag_events();
    assert_eq!(l.app.tag_run(TagRunId(1)), Some((1, 3)));
    drop(tx);
    l.app.handle_tag_events();
    let why = &l.app.tags.reports.values().next().unwrap().failed[0].1;
    assert_eq!(why, "stopped unexpectedly");
    assert_eq!(take_report(&mut l.app), report(1, &[&l.files[1]], 1));
    assert_eq!(l.app.playlists[0].tracks[0].title.as_deref(), Some("New"));
    l.app.handle_download_events();
    assert_eq!(l.app.dl.upserts_started.len(), 1);
}

#[test]
fn closing_lets_the_file_in_work_end() {
    let mut l = lib("quit", &["a.wav", "b.wav"]);
    let second = bytes(&l.files[1]);
    let files = l.files.clone();
    let wait = Some(Duration::from_millis(300));
    hold_first_file(
        &mut l.app,
        |a| {
            a.write_tags(files, title("New"));
        },
        wait,
    );
    l.app.write_tags(vec![l.files[1].clone()], title("Waiting"));
    eframe::App::on_exit(&mut l.app, None);
    assert!(l.app.tags.waiting.is_empty());
    assert_eq!(file_title(&l.files[0]).as_deref(), Some("New"));
    assert_eq!(row_title(&l.app, &l.files[0]).as_deref(), Some("New"));
    assert!(bytes(&l.files[1]) == second);
    let left = std::fs::read_dir(&l.root).unwrap().any(|e| {
        e.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".khz-tag-")
    });
    assert!(!left);
}

#[test]
fn closing_does_not_wait_for_a_write_that_hangs() {
    let mut l = lib("quit-hangs", &["a.wav"]);
    let files = l.files.clone();
    let release = hold_first_file(
        &mut l.app,
        |a| {
            a.write_tags(files, title("New"));
        },
        None,
    );
    let start = Instant::now();
    l.app.wait_tag_run(Duration::from_millis(50));
    let took = start.elapsed();
    assert!(
        took >= Duration::from_millis(50) && took < Duration::from_secs(1),
        "{took:?}"
    );
    release.send(()).unwrap();
    l.app.wait_tag_run(Duration::from_secs(10));
}
