//! Job that decodes whole library files and stores what it measures. It only reads the files.

#![cfg_attr(not(test), expect(dead_code, reason = "used from Task 3"))]

use std::fs::File;
use std::os::unix::fs::MetadataExt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

use rusqlite::Connection;

use crate::audio::decoder::Decoder;
use crate::job::{self, Job, Terminal};
use crate::library::{ReplayGain, Track, db, tags};

#[derive(Debug, Clone, PartialEq)]
pub enum LoudnessEvent {
    /// Files finished, out of those this run measures.
    Progress {
        done: usize,
        total: usize,
    },
    Done(LoudnessReport),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct LoudnessReport {
    /// Files whose values were stored.
    pub measured: usize,
    pub failed: Vec<(PathBuf, String)>,
    pub cancelled: bool,
    /// The database error that ended the run.
    pub error: Option<String>,
}

impl LoudnessReport {
    fn fail(&mut self, path: &Path, reason: String) {
        tracing::warn!("loudness {}: {reason}", path.display());
        self.failed.push((path.to_path_buf(), reason));
    }
}

impl Terminal for LoudnessEvent {
    fn is_terminal(&self) -> bool {
        matches!(self, Self::Done(_))
    }
}

/// Measures, one file at a time, those of `tracks` that have no gain yet.
pub fn start(tracks: Vec<Track>, db_path: PathBuf, repaint: egui::Context) -> Job<LoudnessEvent> {
    job::spawn("loudness", repaint, move |sink, cancel| {
        lower_priority();
        let report = match db::open(&db_path) {
            Ok(conn) => run(&conn, &tracks, &|| cancel.is_set(), &|ev| sink.send(ev)),
            Err(e) => LoudnessReport {
                error: Some(e.to_string()),
                ..Default::default()
            },
        };
        sink.send(LoudnessEvent::Done(report));
    })
}

/// Gives the calling thread the lowest priority, so that playback goes first.
fn lower_priority() {
    // SAFETY: takes plain numbers only. On Linux the id 0 is the calling thread.
    if unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, 19) } != 0 {
        let e = std::io::Error::last_os_error();
        tracing::warn!("loudness: cannot lower the priority: {e}");
    }
}

/// The body of the job. `cancelled` is asked before each file and between two packets.
fn run(
    conn: &Connection,
    tracks: &[Track],
    cancelled: &dyn Fn() -> bool,
    send: &dyn Fn(LoudnessEvent),
) -> LoudnessReport {
    let mut report = LoudnessReport::default();
    let rows = match db::load_loudness(conn) {
        Ok(rows) => rows,
        Err(e) => {
            report.error = Some(e.to_string());
            return report;
        }
    };
    let mut todo = Vec::new();
    for track in tracks {
        // A row is fresh when it is of the version of the file that the library has read.
        let fresh = rows.get(&track.path).is_some_and(|row| {
            track.meta.db_mtime() == Some(row.stamp.0) && track.size == row.stamp.1
        });
        if track.replay_gain.has_gain() || fresh {
            continue;
        }
        if cancelled() {
            report.cancelled = true;
            return report;
        }
        let path = track.path.as_path();
        if let Err(e) = File::open(path) {
            report.fail(path, e.to_string());
        } else if !catch_unwind(|| tags::has_video(path)).unwrap_or(false) {
            todo.push(path);
        }
    }
    let total = todo.len();
    send(LoudnessEvent::Progress { done: 0, total });
    for (i, path) in todo.into_iter().enumerate() {
        let (stamp, gain, failure) = match measure(path, cancelled) {
            Measured::Peak(stamp, peak) => {
                let gain = ReplayGain {
                    track_peak: Some(peak),
                    ..Default::default()
                };
                (Some(stamp), gain, None)
            }
            // A row without values: the file is not tried again until it changes.
            Measured::Undecodable(stamp, reason) => {
                (Some(stamp), ReplayGain::default(), Some(reason))
            }
            Measured::Failed(reason) => (None, ReplayGain::default(), Some(reason)),
            Measured::Cancelled => {
                report.cancelled = true;
                return report;
            }
        };
        if let Some(stamp) = stamp {
            let row = db::Loudness {
                path: path.to_path_buf(),
                stamp,
                gain,
            };
            if let Err(e) = db::store_loudness(conn, &[row]) {
                report.error = Some(e.to_string());
                return report;
            }
        }
        match failure {
            Some(reason) => report.fail(path, reason),
            None => report.measured += 1,
        }
        send(LoudnessEvent::Progress { done: i + 1, total });
    }
    report
}

/// What tells one version of a file from the next.
#[derive(PartialEq)]
struct Version {
    stamp: (i64, i64),
    device: u64,
    inode: u64,
    mtime_nsec: i64,
}

fn version(path: &Path) -> Option<Version> {
    let meta = std::fs::metadata(path).ok()?;
    Some(Version {
        stamp: tags::file_stamp(path)?,
        device: meta.dev(),
        inode: meta.ino(),
        mtime_nsec: meta.mtime_nsec(),
    })
}

enum Measured {
    /// Stamp of the file and its largest absolute sample.
    Peak((i64, i64), f32),
    /// The file was read well, but it cannot be decoded.
    Undecodable((i64, i64), String),
    /// Nothing is known about this version of the file.
    Failed(String),
    Cancelled,
}

fn measure(path: &Path, cancelled: &dyn Fn() -> bool) -> Measured {
    let Some(before) = version(path) else {
        return Measured::Failed("the file cannot be found".into());
    };
    // A panic of the decoder is the fault of this file only.
    let decoded = catch_unwind(AssertUnwindSafe(|| decode_peak(path, cancelled)))
        .unwrap_or_else(|_| Err(anyhow::anyhow!("the decoder panicked")));
    let decoded = match decoded {
        Ok(Some(peak)) => Ok(peak),
        Ok(None) => return Measured::Cancelled,
        Err(e) => {
            // When the whole file cannot be read either, the drive failed and not the decoder.
            let raw = File::open(path)
                .and_then(|mut file| std::io::copy(&mut file, &mut std::io::sink()));
            if let Err(e) = raw {
                return Measured::Failed(e.to_string());
            }
            Err(format!("{e:#}"))
        }
    };
    if version(path).as_ref() != Some(&before) {
        return Measured::Failed("changed while it was measured".into());
    }
    match decoded {
        Ok(peak) => Measured::Peak(before.stamp, peak),
        Err(reason) => Measured::Undecodable(before.stamp, reason),
    }
}

/// The largest absolute sample of what the player would play; `None` when cancelled.
fn decode_peak(path: &Path, cancelled: &dyn Fn() -> bool) -> anyhow::Result<Option<f32>> {
    #[cfg(test)]
    DECODINGS.with_borrow_mut(|d| d.push(path.to_path_buf()));
    let mut decoder = Decoder::open(path)?;
    let mut frames = Vec::new();
    let mut peak = 0.0f32;
    loop {
        if cancelled() {
            return Ok(None);
        }
        if !decoder.next_frames(&mut frames)? {
            return Ok(Some(peak));
        }
        peak = frames.iter().fold(peak, |peak, s| peak.max(s.abs()));
        frames.clear();
    }
}

/// Files decoded on this thread; the call empties the list.
#[cfg(test)]
fn decodings() -> Vec<PathBuf> {
    DECODINGS.take()
}

#[cfg(test)]
thread_local! {
    static DECODINGS: std::cell::RefCell<Vec<PathBuf>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    use super::*;
    use crate::audio::decoder::fixtures::{ffmpeg_fixture, write_float_wav};
    use crate::config::test_dir;
    use crate::job::Poll;
    use crate::library::Meta;

    /// One second of a mono WAV at 0.25, with one sample of `-peak`.
    fn wav(path: &Path, peak: f32) {
        let mut samples = vec![0.25f32; 44100];
        samples[100] = -peak;
        write_float_wav(path, 44100, &samples);
    }

    fn track(path: &Path, peak: f32) -> Track {
        wav(path, peak);
        tags::read(path)
    }

    fn measure_all(conn: &Connection, tracks: &[Track]) -> LoudnessReport {
        run(conn, tracks, &|| false, &|_| {})
    }

    fn rows(conn: &Connection) -> std::collections::HashMap<PathBuf, db::Loudness> {
        db::load_loudness(conn).unwrap()
    }

    fn peak_of(conn: &Connection, t: &Track) -> Option<f32> {
        rows(conn)[&t.path].gain.track_peak
    }

    fn failed(report: &LoudnessReport) -> Vec<&Path> {
        report.failed.iter().map(|(p, _)| p.as_path()).collect()
    }

    #[test]
    fn peaks_are_stored_once_per_version_of_a_file() {
        let dir = test_dir("loud-once");
        let db_path = dir.join("library.db");
        let a = track(&dir.join("a.wav"), 0.75);
        let b = track(&dir.join("b.wav"), 0.5);
        let tracks = [a.clone(), b.clone()];

        let conn = db::open(&db_path).unwrap();
        let report = measure_all(&conn, &tracks);
        assert_eq!(
            report,
            LoudnessReport {
                measured: 2,
                ..Default::default()
            }
        );
        assert_eq!(decodings(), [a.path.clone(), b.path.clone()]);
        drop(conn);

        let conn = db::open(&db_path).unwrap();
        assert_eq!(peak_of(&conn, &a), Some(0.75));
        assert_eq!(peak_of(&conn, &b), Some(0.5));
        assert_eq!(
            rows(&conn)[&a.path].stamp,
            tags::file_stamp(&a.path).unwrap()
        );
        assert_eq!(rows(&conn)[&a.path].gain.track_gain_db, None);
        assert_eq!(measure_all(&conn, &tracks), LoudnessReport::default());
        assert_eq!(decodings(), Vec::<PathBuf>::new());

        // Another size, as a scan would read it after the file was replaced.
        write_float_wav(&a.path, 44100, &[0.125; 100]);
        let a = tags::read(&a.path);
        let report = measure_all(&conn, &[a.clone(), b]);
        assert_eq!(report.measured, 1);
        assert_eq!(decodings(), std::slice::from_ref(&a.path));
        assert_eq!(peak_of(&conn, &a), Some(0.125));
    }

    #[test]
    fn a_stale_or_older_library_row_is_measured_at_every_run() {
        let dir = test_dir("loud-stale");
        let mut stale = track(&dir.join("stale.wav"), 0.5);
        stale.meta = Meta::Stale;
        let mut older = track(&dir.join("older.wav"), 0.5);
        older.meta = Meta::Read { mtime: 1 };
        let tracks = [stale.clone(), older.clone()];
        let conn = db::open_memory().unwrap();

        for _ in 0..2 {
            assert_eq!(measure_all(&conn, &tracks).measured, 2);
            assert_eq!(decodings().len(), 2);
        }
        for t in &tracks {
            assert_eq!(
                rows(&conn)[&t.path].stamp,
                tags::file_stamp(&t.path).unwrap()
            );
        }
    }

    #[test]
    fn nothing_is_decoded_for_an_empty_list_a_tagged_track_or_a_finished_row() {
        let dir = test_dir("loud-skip");
        let mut tagged = track(&dir.join("tagged.wav"), 0.5);
        tagged.replay_gain.track_gain_db = Some(-3.0);
        let done = track(&dir.join("done.wav"), 0.5);
        let conn = db::open_memory().unwrap();
        let row = db::Loudness {
            path: done.path.clone(),
            stamp: tags::file_stamp(&done.path).unwrap(),
            gain: ReplayGain::default(),
        };
        db::store_loudness(&conn, std::slice::from_ref(&row)).unwrap();

        assert_eq!(measure_all(&conn, &[]), LoudnessReport::default());
        assert_eq!(
            measure_all(&conn, &[tagged, done]),
            LoudnessReport::default()
        );
        assert_eq!(decodings(), Vec::<PathBuf>::new());
        assert_eq!(rows(&conn).into_values().collect::<Vec<_>>(), [row]);
    }

    #[test]
    fn a_video_is_neither_measured_nor_failed() {
        let Some(video) = ffmpeg_fixture(
            &[
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=64x64:rate=10",
                "-f",
                "lavfi",
                "-i",
                "sine",
                "-t",
                "1",
                "-c:v",
                "mpeg4",
                "-c:a",
                "aac",
            ],
            "video.mp4",
        ) else {
            return;
        };
        let conn = db::open_memory().unwrap();

        let report = measure_all(&conn, &[tags::read(&video)]);
        assert_eq!(report, LoudnessReport::default());
        assert_eq!(decodings(), Vec::<PathBuf>::new());
        assert!(rows(&conn).is_empty());
    }

    #[test]
    fn a_truncated_file_is_measured_up_to_its_end() {
        let dir = test_dir("loud-truncated");
        let path = dir.join("cut.wav");
        let mut samples = vec![0.25f32; 44100];
        samples[100] = -0.5;
        samples[40000] = -0.9;
        write_float_wav(&path, 44100, &samples);
        let file = File::options().write(true).open(&path).unwrap();
        file.set_len(44 + 20000 * 4).unwrap();
        let t = tags::read(&path);
        let conn = db::open_memory().unwrap();

        let report = measure_all(&conn, std::slice::from_ref(&t));
        assert_eq!(report.measured, 1, "{report:?}");
        assert_eq!(peak_of(&conn, &t), Some(0.5));
    }

    #[test]
    fn a_bad_file_is_one_failure_and_the_rest_goes_on() {
        let dir = test_dir("loud-bad");
        let gone = Track::from_path(dir.join("gone.wav"));
        let away = Track::from_path(dir.join("drive").join("away.wav"));
        let folder_path = dir.join("folder.wav");
        std::fs::create_dir(&folder_path).unwrap();
        let folder = Track::from_path(folder_path);
        let garbage_path = dir.join("garbage.wav");
        std::fs::write(&garbage_path, "not audio").unwrap();
        let garbage = tags::read(&garbage_path);
        let good = track(&dir.join("good.wav"), 0.5);
        let tracks = [gone, away, folder, garbage.clone(), good.clone()];
        let conn = db::open_memory().unwrap();

        let report = measure_all(&conn, &tracks);
        assert_eq!(report.measured, 1);
        assert_eq!(report.error, None);
        assert_eq!(
            failed(&report),
            tracks[..4].iter().map(|t| &*t.path).collect::<Vec<_>>()
        );
        let stored = rows(&conn);
        assert_eq!(stored.len(), 2);
        assert_eq!(stored[&garbage.path].gain, ReplayGain::default());
        assert_eq!(stored[&good.path].gain.track_peak, Some(0.5));

        decodings();
        let report = measure_all(&conn, std::slice::from_ref(&garbage));
        assert_eq!(report, LoudnessReport::default());
        assert_eq!(decodings(), Vec::<PathBuf>::new());
    }

    #[test]
    fn a_decoder_panic_is_one_failure() {
        let dir = test_dir("loud-panic");
        let a = track(&dir.join("a.wav"), 0.5);
        let b = track(&dir.join("b.wav"), 0.75);
        let conn = db::open_memory().unwrap();
        // Two calls count the files; the third is the first between two packets.
        let calls = Cell::new(0);
        let cancelled = || {
            calls.set(calls.get() + 1);
            assert!(calls.get() != 3, "stands for a panic in the decoder");
            false
        };

        let report = run(&conn, &[a.clone(), b.clone()], &cancelled, &|_| {});
        assert_eq!(failed(&report), [a.path.as_path()]);
        assert_eq!(report.measured, 1);
        assert_eq!(rows(&conn)[&a.path].gain, ReplayGain::default());
        assert_eq!(peak_of(&conn, &b), Some(0.75));
    }

    fn set_mtime(path: &Path, time: SystemTime) {
        let file = File::options().write(true).open(path).unwrap();
        file.set_modified(time).unwrap();
    }

    /// Runs on one file and calls `change` while it is decoded.
    fn assert_change_stores_nothing(t: &Track, change: &dyn Fn()) {
        let conn = db::open_memory().unwrap();
        let before = tags::file_stamp(&t.path);
        let calls = Cell::new(0);
        let cancelled = || {
            calls.set(calls.get() + 1);
            if calls.get() == 2 {
                change();
            }
            false
        };

        let report = run(&conn, std::slice::from_ref(t), &cancelled, &|_| {});
        assert_eq!(tags::file_stamp(&t.path), before);
        assert_eq!(failed(&report), [t.path.as_path()]);
        assert_eq!(report.measured, 0);
        assert!(rows(&conn).is_empty());
    }

    #[test]
    fn a_file_changed_while_it_is_decoded_stores_nothing() {
        let dir = test_dir("loud-changed");
        let mtime = UNIX_EPOCH + Duration::new(1_700_000_000, 500);

        let path = dir.join("renamed.wav");
        wav(&path, 0.5);
        set_mtime(&path, mtime);
        let other = dir.join("other.wav");
        wav(&other, 0.75);
        set_mtime(&other, mtime);
        assert_change_stores_nothing(&tags::read(&path), &|| {
            std::fs::rename(&other, &path).unwrap();
        });

        let path = dir.join("rewritten.wav");
        wav(&path, 0.5);
        set_mtime(&path, mtime);
        assert_change_stores_nothing(&tags::read(&path), &|| {
            wav(&path, 0.75);
            set_mtime(&path, mtime + Duration::from_nanos(1));
        });
    }

    #[test]
    fn progress_counts_the_files() {
        let dir = test_dir("loud-progress");
        let tracks = [
            track(&dir.join("a.wav"), 0.5),
            Track::from_path(dir.join("gone.wav")),
            track(&dir.join("b.wav"), 0.5),
        ];
        let conn = db::open_memory().unwrap();
        let events = RefCell::new(Vec::new());

        run(&conn, &tracks, &|| false, &|ev| {
            events.borrow_mut().push(ev)
        });
        let progress = |done| LoudnessEvent::Progress { done, total: 2 };
        assert_eq!(events.into_inner(), [progress(0), progress(1), progress(2)]);
    }

    #[test]
    fn a_cancel_acts_between_two_packets() {
        let dir = test_dir("loud-cancel");
        let tracks = ["a.wav", "b.wav", "c.wav"].map(|n| track(&dir.join(n), 0.5));
        let conn = db::open_memory().unwrap();

        let report = run(&conn, &tracks, &|| true, &|_| {});
        assert!(report.cancelled);
        assert_eq!(decodings(), Vec::<PathBuf>::new());
        assert!(rows(&conn).is_empty());

        let events = RefCell::new(Vec::new());
        // Calls since the first file was finished.
        let calls = Cell::new(None);
        let cancelled = || {
            calls.set(calls.get().map(|n| n + 1));
            calls.get().is_some_and(|n| n > 1)
        };
        let report = run(&conn, &tracks, &cancelled, &|ev| {
            if ev == (LoudnessEvent::Progress { done: 1, total: 3 }) {
                calls.set(Some(0));
            }
            events.borrow_mut().push(ev);
        });
        assert_eq!(
            report,
            LoudnessReport {
                measured: 1,
                cancelled: true,
                ..Default::default()
            }
        );
        assert_eq!(calls.get(), Some(2));
        let progress = |done| LoudnessEvent::Progress { done, total: 3 };
        assert_eq!(events.into_inner(), [progress(0), progress(1)]);
        assert_eq!(decodings(), [&*tracks[0].path, &*tracks[1].path]);
        assert_eq!(
            rows(&conn).into_keys().collect::<Vec<_>>(),
            std::slice::from_ref(&tracks[0].path)
        );
    }

    #[test]
    fn a_failed_write_ends_the_run() {
        let dir = test_dir("loud-write");
        let tracks = ["a.wav", "b.wav"].map(|n| track(&dir.join(n), 0.5));
        let conn = db::open_memory().unwrap();
        conn.execute_batch(
            "CREATE TEMP TRIGGER fail BEFORE INSERT ON track_loudness \
             BEGIN SELECT RAISE(ABORT, 'boom'); END;",
        )
        .unwrap();

        let report = measure_all(&conn, &tracks);
        assert!(
            report.error.as_ref().unwrap().contains("boom"),
            "{report:?}"
        );
        assert_eq!(report.measured, 0);
        assert_eq!(decodings(), std::slice::from_ref(&tracks[0].path));
    }

    fn done(mut job: Job<LoudnessEvent>) -> LoudnessReport {
        let start = Instant::now();
        loop {
            for poll in job.poll() {
                match poll {
                    Poll::Event(LoudnessEvent::Done(report)) => return report,
                    Poll::Event(_) => {}
                    Poll::Lost => panic!("job lost"),
                }
            }
            assert!(start.elapsed() < Duration::from_secs(20), "job did not end");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn the_job_stores_in_its_database_or_says_why_not() {
        let dir = test_dir("loud-job");
        let db_path = dir.join("library.db");
        let t = track(&dir.join("a.wav"), 0.75);

        let report = done(start(vec![t.clone()], db_path.clone(), Default::default()));
        assert_eq!(report.measured, 1, "{report:?}");
        assert_eq!(peak_of(&db::open(&db_path).unwrap(), &t), Some(0.75));

        // A folder is not a database.
        let report = done(start(vec![t], dir.clone(), Default::default()));
        assert!(report.error.is_some(), "{report:?}");
        assert_eq!(report.measured, 0);
    }

    #[test]
    fn only_the_thread_that_asks_gets_the_lowest_priority() {
        // SAFETY: takes plain numbers only; 0 is the calling thread.
        let nice = || unsafe { libc::getpriority(libc::PRIO_PROCESS, 0) };
        let old = nice();
        let lowered = std::thread::spawn(move || {
            lower_priority();
            nice()
        });
        assert_eq!(lowered.join().unwrap(), 19);
        assert_eq!(nice(), old);
    }
}
