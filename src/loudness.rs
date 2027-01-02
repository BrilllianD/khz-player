//! Job that decodes whole library files and stores what it measures. It only reads the files.

use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::os::unix::fs::MetadataExt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

use ebur128::{EbuR128, Mode};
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

/// ReplayGain 2: a gain brings a track or an album to this integrated loudness.
const REFERENCE_LUFS: f64 = -18.0;

/// Measures, one file at a time, those of `tracks` that have no gain yet, and with such a track
/// the whole of its album.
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

/// The body of the job. `cancelled` is asked before each file, between two packets and between
/// blocks of the raw read.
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
    for unit in units(tracks) {
        let (asking, rest): (Vec<&Track>, Vec<&Track>) =
            unit.into_iter().partition(|track| wants(track, &rows));
        let mut files = Vec::new();
        for members in [asking, rest] {
            for track in members {
                if cancelled() {
                    report.cancelled = true;
                    return report;
                }
                let path = track.path.as_path();
                if let Err(e) = File::open(path) {
                    report.fail(path, e.to_string());
                } else if !catch_unwind(|| tags::has_video(path)).unwrap_or(false) {
                    files.push(track);
                }
            }
            // No member asks for the unit.
            if files.is_empty() {
                break;
            }
        }
        if !files.is_empty() {
            todo.push(files);
        }
    }
    let total = todo.iter().map(Vec::len).sum();
    let mut done = 0;
    send(LoudnessEvent::Progress { done, total });
    for unit in todo {
        let album = unit[0].album_key().is_some();
        let mut decoded = Vec::new();
        for track in unit {
            let path = track.path.as_path();
            match measure(path, cancelled) {
                Measured::Read(before, sound) => decoded.push((track, before, sound)),
                Measured::Failed(reason) => report.fail(path, reason),
                Measured::Cancelled => {
                    report.cancelled = true;
                    return report;
                }
            }
            done += 1;
            send(LoudnessEvent::Progress { done, total });
        }
        // Only now, as a file can change while a later member of its album is decoded.
        decoded.retain(|(track, before, _)| {
            let path = track.path.as_path();
            let same = version(path).as_ref() == Some(before);
            if !same {
                report.fail(path, "changed while it was measured".into());
            }
            same
        });
        if let Err(e) = db::store_loudness(conn, &unit_rows(&decoded, album)) {
            report.error = Some(e.to_string());
            return report;
        }
        for (track, _, sound) in decoded {
            match sound {
                Ok(_) => report.measured += 1,
                Err(reason) => report.fail(&track.path, reason),
            }
        }
    }
    report
}

/// The albums and the tracks without one, in the order of `tracks`.
fn units(tracks: &[Track]) -> Vec<Vec<&Track>> {
    let mut units: Vec<Vec<&Track>> = Vec::new();
    let mut albums = HashMap::new();
    for track in tracks {
        match track.album_key() {
            Some(key) => {
                let i = *albums.entry(key).or_insert_with(|| {
                    units.push(Vec::new());
                    units.len() - 1
                });
                units[i].push(track);
            }
            None => units.push(vec![track]),
        }
    }
    units
}

/// Whether `track` asks for its album, or for itself, to be measured.
fn wants(track: &Track, rows: &HashMap<PathBuf, db::Loudness>) -> bool {
    if track.replay_gain.has_gain() {
        return false;
    }
    // A row is fresh when it is of the version of the file that the library has read.
    let fresh = rows
        .get(&track.path)
        .filter(|row| library_has_read(track, row.stamp));
    let Some(ReplayGain {
        track_gain_db,
        track_peak,
        album_gain_db,
        ..
    }) = fresh.map(|row| row.gain)
    else {
        return true;
    };
    match track_gain_db {
        // A peak alone is what a run without loudness left behind.
        None => track_peak.is_some(),
        // A tag write of the player drops the album values when the album may be another one.
        Some(_) => album_gain_db.is_none() && track.album_key().is_some(),
    }
}

/// Whether the library row of `track` is of the version of the file with `stamp`.
fn library_has_read(track: &Track, stamp: (i64, i64)) -> bool {
    track.meta.db_mtime() == Some(stamp.0) && track.size == stamp.1
}

/// A file as it was decoded: its library row, its version before that, and what it sounds like
/// or why it cannot be decoded.
type Decoded<'a> = (&'a Track, Version, Result<Sound, String>);

/// The rows of one unit; `album` says that its files share an album gain.
fn unit_rows(decoded: &[Decoded], album: bool) -> Vec<db::Loudness> {
    // A file that the library has read in another version may be on another album by now: it
    // has no part in this one, and asks again once a scan has read it.
    let member = |track, before: &Version| album && library_has_read(track, before.stamp);
    let sounds = || {
        decoded
            .iter()
            .filter(|(track, before, _)| member(track, before))
            .filter_map(|(_, _, sound)| sound.as_ref().ok())
    };
    let meters = sounds().filter_map(|s| s.meter.as_deref());
    let album_gain = gain_of(EbuR128::loudness_global_multiple(meters));
    let album_peak = album_gain.map(|_| sounds().fold(0.0f32, |peak, s| peak.max(s.peak)));
    decoded
        .iter()
        .map(|(track, before, sound)| {
            let member = member(track, before);
            db::Loudness {
                path: track.path.clone(),
                stamp: before.stamp,
                // A row without values: the file is not tried again until it changes.
                gain: match sound {
                    Ok(s) => ReplayGain {
                        track_gain_db: s.gain,
                        track_peak: s.gain.map(|_| s.peak),
                        album_gain_db: album_gain.filter(|_| member),
                        album_peak: album_peak.filter(|_| member),
                    },
                    Err(_) => ReplayGain::default(),
                },
            }
        })
        .collect()
}

/// The gain for an integrated loudness; `None` for silence and for less than 400 ms.
fn gain_of(loudness: Result<f64, ebur128::Error>) -> Option<f32> {
    let loudness = loudness.ok().filter(|l| l.is_finite())?;
    Some((REFERENCE_LUFS - loudness) as f32)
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
    /// The version of the file before it was decoded, and its sound, or why a file that was
    /// read well cannot be decoded.
    Read(Version, Result<Sound, String>),
    /// Nothing is known about this version of the file.
    Failed(String),
    Cancelled,
}

fn measure(path: &Path, cancelled: &dyn Fn() -> bool) -> Measured {
    let Some(before) = version(path) else {
        return Measured::Failed("the file cannot be found".into());
    };
    // A panic of the decoder is the fault of this file only.
    let decoded = catch_unwind(AssertUnwindSafe(|| decode(path, cancelled)))
        .unwrap_or_else(|_| Err(anyhow::anyhow!("the decoder panicked")));
    match decoded {
        Ok(Some(sound)) => Measured::Read(before, Ok(sound)),
        Ok(None) => Measured::Cancelled,
        Err(e) => {
            // When the whole file cannot be read either, the drive failed and not the decoder.
            match read_whole(path, cancelled) {
                Ok(true) => Measured::Read(before, Err(format!("{e:#}"))),
                Ok(false) => Measured::Cancelled,
                Err(e) => Measured::Failed(e.to_string()),
            }
        }
    }
}

/// Reads the bytes of `path` to the end; `false` when cancelled first.
fn read_whole(path: &Path, cancelled: &dyn Fn() -> bool) -> std::io::Result<bool> {
    let mut file = File::open(path)?;
    loop {
        if cancelled() {
            return Ok(false);
        }
        let mut block = (&mut file).take(1 << 20);
        if std::io::copy(&mut block, &mut std::io::sink())? == 0 {
            return Ok(true);
        }
    }
}

/// What one file sounds like.
struct Sound {
    /// The largest absolute sample.
    peak: f32,
    /// The gain of the file alone.
    gain: Option<f32>,
    /// Keeps the loudness history for the gain of the album; `None` without any packet.
    meter: Option<Box<EbuR128>>,
}

/// Measures what the player would play; `None` when cancelled.
fn decode(path: &Path, cancelled: &dyn Fn() -> bool) -> anyhow::Result<Option<Sound>> {
    #[cfg(test)]
    DECODINGS.with_borrow_mut(|d| d.push(path.to_path_buf()));
    let mut decoder = Decoder::open(path)?;
    let mut frames = Vec::new();
    let mut one_side = Vec::new();
    let mut meter: Option<Box<EbuR128>> = None;
    let mut peak = 0.0f32;
    loop {
        if cancelled() {
            return Ok(None);
        }
        if !decoder.next_frames(&mut frames)? {
            break;
        }
        peak = frames.iter().fold(peak, |peak, s| peak.max(s.abs()));
        // The decoder gives a mono file on both sides; measured is one channel, as in the file.
        let channels = if decoder.info.channels == Some(1) {
            1
        } else {
            2
        };
        let rate = anyhow::Context::context(decoder.info.sample_rate, "no sample rate")?;
        let meter = match &mut meter {
            Some(meter) => {
                // A chained stream. The history stays; nothing happens when both are equal.
                meter.change_parameters(channels, rate)?;
                meter
            }
            None => meter.insert(Box::new(EbuR128::new(channels, rate, Mode::I)?)),
        };
        if channels == 1 {
            one_side.clear();
            one_side.extend(frames.iter().step_by(2));
            meter.add_frames_f32(&one_side)?;
        } else {
            meter.add_frames_f32(&frames)?;
        }
        frames.clear();
    }
    let mut gain = None;
    if let Some(meter) = &mut meter {
        gain = gain_of(meter.loudness_global());
        // Frees the filter buffer of some 300 KB, as an album keeps all its meters.
        meter.change_parameters(1, 16)?;
    }
    Ok(Some(Sound { peak, gain, meter }))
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

/// What ffmpeg says about a file, to check the job against: its integrated loudness in LUFS.
/// `args` are the inputs and filters that come before the meter.
#[cfg(test)]
pub(crate) fn ffmpeg_lufs(args: &[&std::ffi::OsStr], complex: Option<&str>, filter: &str) -> f64 {
    const METER: &str = "ebur128=framelog=quiet:metadata=1,ametadata=print:key=lavfi.r128.I:file=-";
    let mut cmd = std::process::Command::new("ffmpeg");
    cmd.args(["-nostdin", "-hide_banner", "-loglevel", "error"])
        .args(args);
    match complex {
        Some(graph) => cmd.args(["-filter_complex", &format!("{graph}{filter}{METER}")]),
        None => cmd.args(["-af", &format!("{filter}{METER}")]),
    };
    let out = cmd.args(["-f", "null", "-"]).output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8(out.stdout).unwrap();
    let last = text.lines().last().unwrap();
    last.strip_prefix("lavfi.r128.I=").unwrap().parse().unwrap()
}

/// The largest absolute sample of `path` as ffmpeg decodes it, behind `filter`.
#[cfg(test)]
pub(crate) fn ffmpeg_peak(path: &Path, filter: &str) -> f32 {
    let out = std::process::Command::new("ffmpeg")
        .args(["-nostdin", "-hide_banner", "-loglevel", "error", "-i"])
        .arg(path)
        .args(["-af", &format!("{filter}anull"), "-f", "f32le", "-"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let samples = out.stdout.as_chunks::<4>().0.iter();
    samples.fold(0.0, |peak, b| f32::from_le_bytes(*b).abs().max(peak))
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

    /// A 1 kHz sine.
    fn sine(rate: u32, ms: u32, amplitude: f32) -> Vec<f32> {
        let step = std::f32::consts::TAU * 1000.0 / rate as f32;
        (0..rate * ms / 1000)
            .map(|i| amplitude * (step * i as f32).sin())
            .collect()
    }

    /// A mono WAV of a sine at half of `peak`, with one sample of `-peak`.
    fn spiked(path: &Path, ms: u32, peak: f32) {
        let mut samples = sine(44100, ms, peak / 2.0);
        samples[100] = -peak;
        write_float_wav(path, 44100, &samples);
    }

    fn wav(path: &Path, peak: f32) {
        spiked(path, 1000, peak);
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
        assert_eq!(measure_all(&conn, &tracks), LoudnessReport::default());
        assert_eq!(decodings(), Vec::<PathBuf>::new());

        // Another size, as a scan would read it after the file was replaced.
        spiked(&a.path, 500, 0.125);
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
    fn a_mono_mp4_without_a_channel_count_is_measured_as_mono() {
        let sine = "sine=frequency=1000:sample_rate=44100:duration=3";
        let args = ["-f", "lavfi", "-i", sine, "-ac", "1", "-c:a", "libmp3lame"];
        let gain = |name| {
            let path = ffmpeg_fixture(&args, name)?;
            let sound = decode(&path, &|| false).unwrap().unwrap();
            Some(sound.gain.expect("no gain"))
        };
        let (Some(mp4), Some(mp3)) = (gain("loud-mono-mp3.mp4"), gain("loud-mono.mp3")) else {
            return;
        };
        assert!((mp4 - mp3).abs() <= 0.1, "{mp4} in an mp4, {mp3} alone");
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
        let mut samples = sine(44100, 1000, 0.25);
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

    /// The integrated loudness of one channel, from a meter of the test.
    fn lufs(rate: u32, samples: &[f32]) -> f64 {
        let mut meter = EbuR128::new(1, rate, Mode::I).unwrap();
        meter.add_frames_f32(samples).unwrap();
        meter.loudness_global().unwrap()
    }

    fn close(got: Option<f32>, want: f64) -> bool {
        got.is_some_and(|g| (f64::from(g) - want).abs() < 0.1)
    }

    fn file(path: PathBuf, rate: u32, samples: &[f32]) -> Track {
        write_float_wav(&path, rate, samples);
        tags::read(&path)
    }

    fn on_album(mut t: Track, album: &str) -> Track {
        t.album = Some(album.into());
        t
    }

    #[test]
    fn the_track_gain_brings_a_track_to_the_reference() {
        let dir = test_dir("loud-gain");
        let tone = sine(48000, 2000, 0.25);
        let tracks = [
            file(dir.join("tone.wav"), 48000, &tone),
            file(dir.join("silent.wav"), 48000, &[0.0; 48000]),
            file(dir.join("399.wav"), 48000, &sine(48000, 399, 0.5)),
            file(dir.join("400.wav"), 48000, &sine(48000, 400, 0.5)),
        ];
        let conn = db::open_memory().unwrap();

        let report = measure_all(&conn, &tracks);
        assert_eq!(report.measured, 4, "{report:?}");
        let stored = rows(&conn);
        let gain = |i: usize| stored[&tracks[i].path].gain;

        let want = -18.0 - lufs(48000, &tone);
        let got = gain(0).track_gain_db.unwrap();
        assert!((f64::from(got) - want).abs() < 1e-3, "{got} {want}");
        assert_eq!(gain(0).track_peak, Some(0.25));
        assert_eq!(gain(0).album_gain_db, None);
        assert_eq!(gain(0).album_peak, None);
        assert_eq!(gain(1), ReplayGain::default());
        assert_eq!(gain(2), ReplayGain::default());
        assert!(gain(3).track_gain_db.is_some());
        assert_eq!(gain(3).track_peak, Some(0.5));
    }

    #[test]
    fn an_album_has_one_gain_from_all_its_tracks_together() {
        let dir = test_dir("loud-album");
        let quiet = sine(44100, 30_000, 0.05);
        // Long, as one meter also measures the blocks across the join of two sounds.
        let loud = sine(48000, 10_000, 0.5);
        let short = sine(44100, 200, 0.9);
        let garbage = dir.join("garbage.wav");
        std::fs::write(&garbage, "not audio").unwrap();
        let tracks = [
            file(dir.join("quiet.wav"), 44100, &quiet),
            file(dir.join("loud.wav"), 48000, &loud),
            file(dir.join("short.wav"), 44100, &short),
            tags::read(&garbage),
        ]
        .map(|t| on_album(t, "One"));
        let conn = db::open_memory().unwrap();

        let report = measure_all(&conn, &tracks);
        assert_eq!(report.measured, 3, "{report:?}");
        assert_eq!(failed(&report), [garbage.as_path()]);
        let stored = rows(&conn);
        let gain = |i: usize| stored[&tracks[i].path].gain;

        let mut both = sine(48000, 30_000, 0.05);
        both.extend_from_slice(&loud);
        let want = -18.0 - lufs(48000, &both);
        let peak = short.iter().fold(0.0f32, |p, s| p.max(s.abs()));
        for i in 0..3 {
            assert!(close(gain(i).album_gain_db, want), "{:?} {want}", gain(i));
            assert_eq!(gain(i).album_peak, Some(peak));
        }
        assert!(close(gain(0).track_gain_db, -18.0 - lufs(44100, &quiet)));
        assert!(close(gain(1).track_gain_db, -18.0 - lufs(48000, &loud)));
        let mean = (gain(0).track_gain_db.unwrap() + gain(1).track_gain_db.unwrap()) / 2.0;
        assert!((f64::from(mean) - want).abs() > 1.0, "{mean} {want}");
        assert_eq!(gain(2).track_gain_db, None);
        assert_eq!(gain(2).track_peak, None);
        assert_eq!(gain(3), ReplayGain::default());
    }

    #[test]
    fn an_album_without_loudness_has_rows_without_values() {
        let dir = test_dir("loud-album-silent");
        let tracks = [
            file(dir.join("silent.wav"), 48000, &[0.0; 48000]),
            file(dir.join("short.wav"), 48000, &sine(48000, 100, 0.5)),
        ]
        .map(|t| on_album(t, "One"));
        let conn = db::open_memory().unwrap();

        assert_eq!(measure_all(&conn, &tracks).measured, 2);
        for t in &tracks {
            assert_eq!(rows(&conn)[&t.path].gain, ReplayGain::default());
        }
    }

    #[test]
    fn a_chained_file_is_measured_across_its_rates_and_channels() {
        let part = |rate: u32, channels: &str, volume: &str, name: &str| {
            let src = format!("sine=frequency=1000:sample_rate={rate}:duration=2");
            let filter = format!("volume={volume}");
            ffmpeg_fixture(
                &[
                    "-f",
                    "lavfi",
                    "-i",
                    &src,
                    "-af",
                    &filter,
                    "-ac",
                    channels,
                    "-c:a",
                    "libvorbis",
                ],
                name,
            )
        };
        let (Some(first), Some(second)) = (
            part(44100, "1", "1", "loud-link-1.ogg"),
            part(48000, "2", "0.5", "loud-link-2.ogg"),
        ) else {
            return;
        };
        let dir = test_dir("loud-chained");
        let chained = dir.join("chained.ogg");
        let mut bytes = std::fs::read(&first).unwrap();
        bytes.extend(std::fs::read(&second).unwrap());
        std::fs::write(&chained, bytes).unwrap();
        let tracks = [chained, first, second].map(|p| tags::read(&p));
        let conn = db::open_memory().unwrap();

        let report = measure_all(&conn, &tracks);
        assert_eq!(report.measured, 3, "{report:?}");
        let stored = rows(&conn);
        let [all, first, second] = tracks.map(|t| stored[&t.path].gain.track_gain_db.unwrap());
        assert!(first < all && all < second, "{first} {all} {second}");
    }

    /// Runs, lets `between` change the library, and runs again. Names the files each run
    /// decoded.
    fn assert_runs(
        rows: &[db::Loudness],
        mut tracks: Vec<Track>,
        first: &[&str],
        between: impl FnOnce(&mut Vec<Track>),
        second: &[&str],
    ) {
        let conn = db::open_memory().unwrap();
        db::store_loudness(&conn, rows).unwrap();
        let run = |tracks: &[Track]| {
            decodings();
            let report = measure_all(&conn, tracks);
            assert_eq!(report.error, None);
            let mut names: Vec<String> = decodings()
                .iter()
                .map(|p| p.file_stem().unwrap().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        };
        assert_eq!(run(&tracks), first, "first run of {tracks:?}");
        between(&mut tracks);
        assert_eq!(run(&tracks), second, "second run of {tracks:?}");
    }

    fn row(t: &Track, gain: ReplayGain) -> db::Loudness {
        db::Loudness {
            path: t.path.clone(),
            stamp: tags::file_stamp(&t.path).unwrap(),
            gain,
        }
    }

    #[test]
    fn a_file_retagged_before_the_run_is_no_part_of_its_old_album() {
        let dir = test_dir("loud-moved");
        let member = |name: &str, peak, album| {
            on_album(track(&dir.join(format!("{name}.wav")), peak), album)
        };
        let a = member("a", 0.25, "A");
        let x = member("x", 0.5, "A");
        let b = member("b", 0.125, "B");
        let conn = db::open_memory().unwrap();
        // Retagged to B on disk after the library was read.
        spiked(&x.path, 1500, 0.75);

        measure_all(&conn, &[a.clone(), x.clone(), b.clone()]);
        let gain = |t: &Track| rows(&conn)[&t.path].gain;
        assert_eq!(gain(&a).album_gain_db, gain(&a).track_gain_db);
        assert_eq!(gain(&a).album_peak, Some(0.25));
        assert!(gain(&x).track_gain_db.is_some());
        assert_eq!(gain(&x).track_peak, Some(0.75));
        assert_eq!((gain(&x).album_gain_db, gain(&x).album_peak), (None, None));
        assert_eq!(
            rows(&conn)[&x.path].stamp,
            tags::file_stamp(&x.path).unwrap()
        );

        let x = on_album(tags::read(&x.path), "B");
        decodings();
        measure_all(&conn, &[a.clone(), x.clone(), b.clone()]);
        assert_eq!(decodings(), [x.path.clone(), b.path.clone()]);
        assert_eq!(gain(&x).album_gain_db, gain(&b).album_gain_db);
        assert_ne!(gain(&b).album_gain_db, gain(&b).track_gain_db);
        assert_eq!(gain(&b).album_peak, Some(0.75));
    }

    #[test]
    fn a_cancel_stops_the_raw_read_of_a_file_that_cannot_be_decoded() {
        let dir = test_dir("loud-cancel-raw");
        let garbage = dir.join("garbage.wav");
        std::fs::write(&garbage, "not audio").unwrap();
        let tracks = [tags::read(&garbage)];
        let conn = db::open_memory().unwrap();
        // The first question is asked before the file is counted; the decoder cannot open the
        // file, so the second one comes from the raw read.
        let asked = Cell::new(0);
        let cancelled = || {
            asked.set(asked.get() + 1);
            asked.get() > 1
        };

        decodings();
        let report = run(&conn, &tracks, &cancelled, &|_| {});
        assert_eq!(decodings(), std::slice::from_ref(&garbage));
        assert!(report.cancelled, "{report:?}");
        assert!(report.failed.is_empty(), "{report:?}");
        assert!(rows(&conn).is_empty());
    }

    #[test]
    fn a_unit_is_decoded_when_one_of_its_members_asks() {
        let dir = test_dir("loud-units");
        let track = |name: &str| track(&dir.join(format!("{name}.wav")), 0.5);
        let album = |name: &str| on_album(track(name), "One");
        let tagged = |name: &str| {
            let mut t = album(name);
            t.replay_gain.track_gain_db = Some(-3.0);
            t
        };
        let full = ReplayGain {
            track_gain_db: Some(-1.0),
            track_peak: Some(0.5),
            album_gain_db: Some(-2.0),
            album_peak: Some(0.5),
        };
        let no_album_gain = ReplayGain {
            album_gain_db: None,
            album_peak: None,
            ..full
        };
        let peak_only = ReplayGain {
            track_peak: Some(0.5),
            ..Default::default()
        };
        let same = |_: &mut Vec<Track>| {};

        // Without an album tag two tracks of one artist stay apart.
        let apart = ["apart-a", "apart-b"].map(|n| {
            let mut t = track(n);
            t.artist = Some("Band".into());
            t
        });
        assert_runs(&[], apart.to_vec(), &["apart-a", "apart-b"], same, &[]);

        let part = vec![tagged("part-a"), album("part-b")];
        assert_runs(&[], part, &["part-a", "part-b"], same, &[]);

        let all = vec![tagged("all-a"), tagged("all-b")];
        assert_runs(&[], all, &[], same, &[]);

        let done = vec![album("done-a"), album("done-b")];
        let stored = [row(&done[0], full), row(&done[1], full)];
        assert_runs(&stored, done, &[], same, &[]);

        let changed = vec![album("changed-a"), album("changed-b")];
        let both = ["changed-a", "changed-b"];
        let replace = |tracks: &mut Vec<Track>| {
            spiked(&tracks[0].path, 500, 0.5);
            tracks[0] = on_album(tags::read(&tracks[0].path), "One");
        };
        assert_runs(&[], changed, &both, replace, &both);

        let grown = vec![album("new-a"), album("new-b")];
        let add = |tracks: &mut Vec<Track>| tracks.push(album("new-c"));
        let three = ["new-a", "new-b", "new-c"];
        assert_runs(&[], grown, &["new-a", "new-b"], add, &three);

        // As a tag write of the player leaves a row whose album changed.
        let moved = vec![album("moved-a"), album("moved-b")];
        let stored = [row(&moved[0], no_album_gain), row(&moved[1], full)];
        assert_runs(&stored, moved, &["moved-a", "moved-b"], same, &[]);

        // A track without an album never has an album gain.
        let alone = vec![track("alone-a")];
        let stored = [row(&alone[0], no_album_gain)];
        assert_runs(&stored, alone, &[], same, &[]);

        // As the run before loudness was measured left its rows.
        let old = vec![track("old-a")];
        let stored = [row(&old[0], peak_only)];
        assert_runs(&stored, old, &["old-a"], same, &[]);
        let old = vec![album("older-a"), album("older-b")];
        let stored = [row(&old[0], peak_only), row(&old[1], full)];
        assert_runs(&stored, old, &["older-a", "older-b"], same, &[]);

        // A finished row without values stays, whatever album its file is moved to.
        let short = vec![album("short-a"), album("short-b")];
        let stored = [row(&short[0], ReplayGain::default()), row(&short[1], full)];
        assert_runs(&stored, short, &[], same, &[]);

        let garbage = dir.join("broken-a.wav");
        std::fs::write(&garbage, "not audio").unwrap();
        let broken = vec![on_album(tags::read(&garbage), "One"), album("broken-b")];
        assert_runs(&[], broken, &["broken-a", "broken-b"], same, &[]);

        let gone = on_album(Track::from_path(dir.join("gone-a.wav")), "One");
        assert_runs(&[], vec![gone, album("gone-b")], &["gone-b"], same, &[]);

        let locked = album("locked-a");
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o0);
        std::fs::set_permissions(&locked.path, mode).unwrap();
        // Root opens it all the same.
        if File::open(&locked.path).is_err() {
            let tracks = vec![locked, album("locked-b")];
            assert_runs(&[], tracks, &["locked-b"], same, &[]);
        }

        if let Some(video) = ffmpeg_fixture(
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
            "video-member.mp4",
        ) {
            let video = on_album(tags::read(&video), "One");
            let tracks = vec![video, album("seen-b")];
            assert_runs(&[], tracks, &["seen-b"], same, &[]);
        }
    }

    #[test]
    fn a_member_changed_while_its_album_is_in_work_is_left_out() {
        let dir = test_dir("loud-album-changed");
        let mtime = UNIX_EPOCH + Duration::new(1_700_000_000, 500);
        let a = dir.join("a.wav");
        wav(&a, 0.5);
        set_mtime(&a, mtime);
        let tracks = [tags::read(&a), track(&dir.join("b.wav"), 0.25)].map(|t| on_album(t, "One"));
        let conn = db::open_memory().unwrap();
        // Set while the second file is decoded.
        let second = Cell::new(false);
        let cancelled = || {
            if second.replace(false) {
                wav(&a, 0.75);
                set_mtime(&a, mtime + Duration::from_nanos(1));
            }
            false
        };

        let report = run(&conn, &tracks, &cancelled, &|ev| {
            if ev == (LoudnessEvent::Progress { done: 1, total: 2 }) {
                second.set(true);
            }
        });
        assert_eq!(failed(&report), [a.as_path()]);
        assert_eq!(report.failed[0].1, "changed while it was measured");
        assert_eq!(report.measured, 1);
        let stored = rows(&conn);
        assert_eq!(stored.len(), 1);
        let b = stored[&tracks[1].path].gain;
        assert_eq!(b.album_gain_db, b.track_gain_db);
        assert_eq!(b.album_peak, Some(0.25));

        decodings();
        assert_eq!(measure_all(&conn, &tracks).measured, 2);
        assert_eq!(decodings().len(), 2);
    }

    #[test]
    fn a_cancel_stores_nothing_of_the_album_in_work() {
        let dir = test_dir("loud-album-cancel");
        let tracks = [("a", "One"), ("b", "One"), ("c", "Two"), ("d", "Two")]
            .map(|(n, album)| on_album(track(&dir.join(format!("{n}.wav")), 0.5), album));
        let conn = db::open_memory().unwrap();
        let cancel = Cell::new(false);

        let report = run(&conn, &tracks, &|| cancel.get(), &|ev| {
            if ev == (LoudnessEvent::Progress { done: 3, total: 4 }) {
                cancel.set(true);
            }
        });
        assert!(report.cancelled);
        assert_eq!(report.measured, 2);
        let mut stored: Vec<PathBuf> = rows(&conn).into_keys().collect();
        stored.sort();
        assert_eq!(stored, [&*tracks[0].path, &*tracks[1].path]);
    }

    /// 12 s of pink noise (or `secs`), louder after 5 s, each channel with a level of its own.
    fn noise(name: &str, channels: usize, rate: u32, secs: u32, level: f64) -> Option<PathBuf> {
        let sources: Vec<String> = (0..channels)
            .map(|c| {
                let amplitude = level / (1.0 + 0.4 * c as f64);
                format!(
                    "anoisesrc=color=pink:sample_rate={rate}:duration={secs}:\
                     amplitude={amplitude}:seed={}",
                    c + 1
                )
            })
            .collect();
        let layout = match channels {
            1 => "mono",
            2 => "stereo",
            _ => "5.1",
        };
        let inputs: String = (0..channels).map(|c| format!("[{c}]")).collect();
        let join = match channels {
            1 => "[0]".to_string(),
            n => format!("{inputs}join=inputs={n}:channel_layout={layout},"),
        };
        let graph = format!("{join}volume='if(gte(t,5),1,0.3)':eval=frame");
        let mut args = Vec::new();
        for source in &sources {
            args.extend(["-f", "lavfi", "-i", source]);
        }
        args.extend(["-filter_complex", &graph]);
        if name.ends_with(".flac") {
            args.extend(["-sample_fmt", "s16"]);
        }
        ffmpeg_fixture(&args, name)
    }

    /// The player's downmix of 5.1.
    const DOWNMIX: &str = "aformat=sample_fmts=flt,pan=stereo|\
        c0=0.7*c0+0.0875*c2+0.0875*c3+0.0875*c4+0.0875*c5|\
        c1=0.7*c1+0.0875*c2+0.0875*c3+0.0875*c4+0.0875*c5,";

    /// The loudness behind a stored gain.
    fn lufs_of(gain: Option<f32>) -> f64 {
        -18.0 - f64::from(gain.expect("no gain"))
    }

    #[test]
    fn the_stored_loudness_and_peak_agree_with_ffmpeg() {
        let mut files = Vec::new();
        for (channels, rate) in [(1, 44100), (2, 44100), (1, 48000), (2, 48000)] {
            for ext in ["wav", "flac", "mp3"] {
                files.push((format!("ff-{channels}-{rate}.{ext}"), channels, rate));
            }
        }
        files.push(("ff-1.opus".into(), 1, 48000));
        files.push(("ff-2.opus".into(), 2, 48000));
        files.push(("ff-6.wav".into(), 6, 48000));
        files.push(("ff-6.flac".into(), 6, 44100));
        let conn = db::open_memory().unwrap();
        let mut wrong = Vec::new();
        for (name, channels, rate) in files {
            let Some(path) = noise(&name, channels, rate, 12, 0.6) else {
                return;
            };
            let t = tags::read(&path);
            let report = measure_all(&conn, std::slice::from_ref(&t));
            assert_eq!(report.measured, 1, "{name}: {report:?}");
            let gain = rows(&conn)[&t.path].gain;

            let filter = if channels == 6 { DOWNMIX } else { "" };
            let want = ffmpeg_lufs(&["-i".as_ref(), path.as_os_str()], None, filter);
            let have = lufs_of(gain.track_gain_db);
            println!("{name}: {have:.3} LUFS, ffmpeg {want:.3}");
            if (have - want).abs() > 0.1 {
                wrong.push(format!("{name}: {have} LUFS, ffmpeg {want}"));
            }
            if name.ends_with(".wav") || name.ends_with(".flac") {
                let (have, want) = (gain.track_peak.unwrap(), ffmpeg_peak(&path, filter));
                println!("{name}: peak {have:.5}, ffmpeg {want:.5}");
                if (have - want).abs() > 0.001 {
                    wrong.push(format!("{name}: peak {have}, ffmpeg {want}"));
                }
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");

        // The player cannot decode 5.1 Opus, so it is not measured either.
        let Some(opus) = noise("ff-6.opus", 6, 48000, 12, 0.6) else {
            return;
        };
        let report = measure_all(&conn, &[tags::read(&opus)]);
        assert_eq!(report.measured, 0, "{report:?}");
        assert_eq!(failed(&report), [opus.as_path()]);
    }

    #[test]
    fn the_stored_album_loudness_agrees_with_ffmpeg() {
        // The loud one first: only one join has blocks that no single meter sees.
        let (Some(a), Some(b), Some(c)) = (
            noise("al-a.wav", 2, 44100, 20, 0.6),
            noise("al-b.flac", 2, 48000, 12, 0.03),
            noise("al-c.mp3", 1, 44100, 7, 0.05),
        ) else {
            return;
        };
        let tracks = [&a, &b, &c].map(|p| on_album(tags::read(p), "One"));
        let conn = db::open_memory().unwrap();
        let report = measure_all(&conn, &tracks);
        assert_eq!(report.measured, 3, "{report:?}");
        let rows = rows(&conn);
        let gains = tracks.each_ref().map(|t| rows[&t.path].gain);

        // The mono member goes to one side, so that it counts once, as in its own meter.
        let graph = "[0]aresample=48000[a];[1]aresample=48000[b];\
                     [2]aresample=48000,pan=stereo|c0=c0[c];[a][b][c]concat=n=3:v=0:a=1,";
        let inputs = [
            "-i".as_ref(),
            a.as_os_str(),
            "-i".as_ref(),
            b.as_os_str(),
            "-i".as_ref(),
            c.as_os_str(),
        ];
        let want = ffmpeg_lufs(&inputs, Some(graph), "");
        let have = lufs_of(gains[0].album_gain_db);
        println!("album: {have:.3} LUFS, ffmpeg {want:.3}");
        assert!((have - want).abs() <= 0.1, "{have} LUFS, ffmpeg {want}");

        // These files tell the album gain apart from the mean of the track gains.
        let mean: f64 = gains.iter().map(|g| lufs_of(g.track_gain_db)).sum::<f64>() / 3.0;
        assert!((mean - want).abs() > 1.0, "mean {mean}, ffmpeg {want}");
        let peak = [&a, &b]
            .map(|p| ffmpeg_peak(p, ""))
            .into_iter()
            .fold(0.0, f32::max);
        let have = gains[0].album_peak.unwrap();
        assert!((have - peak).abs() <= 0.001, "peak {have}, ffmpeg {peak}");
    }
}
