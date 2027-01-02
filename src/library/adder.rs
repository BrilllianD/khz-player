//! Background add: expands files, folders and M3U lists into tracks off the UI thread.

use std::path::{Path, PathBuf};

use rusqlite::Connection;

use super::formats::{self, Container};
use super::scanner::{folders_above, walk_dir};
use super::{Track, db, tags};
use crate::audio::decoder::Decoder;
use crate::job::{self, Job, Terminal};
use crate::m3u;

/// Tracks per `AddEvent::Tracks`.
pub const BATCH: usize = 100;

#[derive(Debug)]
pub enum AddEvent {
    Tracks(Vec<Track>),
    Problem(String),
    Done,
}

pub fn is_playlist_file(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("m3u") || e.eq_ignore_ascii_case("m3u8"))
}

/// A file the player can open when it is named itself: a scanned extension, else a probed video
/// stream, else Matroska sound that this build decodes. The probes are blocking I/O and run only
/// for other extensions.
fn is_media(p: &Path) -> bool {
    tags::is_audio(p)
        || tags::has_video(p)
        || (formats::of(p).is_some_and(|f| f.container == Container::Matroska)
            && Decoder::open(p).is_ok())
}

/// Track metadata from the library, else read from the file.
pub fn track_for(conn: Option<&Connection>, path: &Path) -> Track {
    conn.and_then(|c| db::get_track(c, path).ok().flatten())
        .unwrap_or_else(|| tags::read(path))
}

/// Sends `tracks` in batches; a cancel between batches drops the rest. The caller checks
/// cancel before the first batch.
fn send_chunks(tracks: Vec<Track>, cancel: &dyn Fn() -> bool, send: &dyn Fn(AddEvent)) {
    let mut it = tracks.into_iter().peekable();
    let mut first = true;
    while it.peek().is_some() {
        if !first && cancel() {
            return;
        }
        first = false;
        send(AddEvent::Tracks(it.by_ref().take(BATCH).collect()));
    }
}

fn collect(
    paths: &[PathBuf],
    conn: Option<&Connection>,
    cancel: &dyn Fn() -> bool,
    send: &dyn Fn(AddEvent),
) {
    for p in paths {
        if p.is_dir() {
            let real = std::fs::canonicalize(p).unwrap_or_else(|_| p.clone());
            let walk = walk_dir(p, &folders_above(&real, Path::new("/")), cancel);
            if let Some(first_error) = walk.errors.first() {
                // A cancelled walk is incomplete, so its count is not told.
                if cancel() {
                    return;
                }
                send(AddEvent::Problem(format!(
                    "{}: {} entries could not be read ({first_error})",
                    p.display(),
                    walk.errors.len()
                )));
            }
            let mut files = walk.files;
            files.sort();
            let mut batch = Vec::new();
            for f in &files {
                if cancel() {
                    return;
                }
                batch.push(track_for(conn, f));
                if batch.len() == BATCH {
                    if cancel() {
                        return;
                    }
                    send(AddEvent::Tracks(std::mem::take(&mut batch)));
                }
            }
            if cancel() {
                return;
            }
            send_chunks(batch, cancel, send);
        } else if is_playlist_file(p) {
            match m3u::read(p) {
                Ok(entries) => {
                    let mut tracks = Vec::new();
                    let mut skipped = 0usize;
                    let mut not_media = 0usize;
                    for e in &entries {
                        if cancel() {
                            return;
                        }
                        if e.path.exists() {
                            if e.path.is_dir() || is_playlist_file(&e.path) {
                                skipped += 1;
                            } else if !is_media(&e.path) {
                                not_media += 1;
                            } else {
                                tracks.push(track_for(conn, &e.path));
                            }
                        } else {
                            let mut t = Track::from_path(e.path.clone());
                            t.title = e.title.clone();
                            t.duration_ms = e
                                .duration_secs
                                .and_then(|s| u64::try_from(s).ok()?.checked_mul(1000));
                            tracks.push(t);
                        }
                    }
                    if skipped > 0 {
                        send(AddEvent::Problem(format!(
                            "{}: skipped {skipped} entries that are folders or playlists",
                            p.display()
                        )));
                    }
                    if not_media > 0 {
                        send(AddEvent::Problem(format!(
                            "{}: skipped {not_media} entries that are not audio or video",
                            p.display()
                        )));
                    }
                    if cancel() {
                        return;
                    }
                    send_chunks(tracks, cancel, send);
                }
                Err(e) => send(AddEvent::Problem(format!(
                    "Cannot read {}: {e}",
                    p.display()
                ))),
            }
        } else if p.is_file() {
            if is_media(p) {
                send(AddEvent::Tracks(vec![track_for(conn, p)]));
            } else {
                send(AddEvent::Problem(format!(
                    "Not audio or video: {}",
                    p.display()
                )));
            }
        } else {
            send(AddEvent::Problem(format!("Not found: {}", p.display())));
        }
    }
}

impl Terminal for AddEvent {
    fn is_terminal(&self) -> bool {
        matches!(self, AddEvent::Done)
    }
}

pub fn start(paths: Vec<PathBuf>, db_path: PathBuf, repaint: egui::Context) -> Job<AddEvent> {
    job::spawn("playlist-add", repaint, move |sink, cancel| {
        let conn = match db::open(&db_path) {
            Ok(c) => Some(c),
            Err(e) => {
                tracing::warn!("add: cannot open library db {}: {e}", db_path.display());
                None
            }
        };
        for p in &paths {
            if cancel.is_set() {
                break;
            }
            collect(
                std::slice::from_ref(p),
                conn.as_ref(),
                &|| cancel.is_set(),
                &|ev| sink.send(ev),
            );
        }
        sink.send(AddEvent::Done);
    })
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;
    use crate::config::test_dir;
    use crate::library::scanner::tests::write_wav;

    fn run(paths: &[PathBuf]) -> Vec<AddEvent> {
        let sink = RefCell::new(Vec::new());
        collect(paths, None, &|| false, &|ev| sink.borrow_mut().push(ev));
        sink.into_inner()
    }

    fn track_paths(events: &[AddEvent]) -> Vec<PathBuf> {
        events
            .iter()
            .flat_map(|e| match e {
                AddEvent::Tracks(t) => t.iter().map(|t| t.path.clone()).collect(),
                _ => Vec::new(),
            })
            .collect()
    }

    #[test]
    fn folder_is_sorted_and_batched() {
        let d = test_dir("adder-folder");
        std::fs::create_dir_all(d.join("sub")).unwrap();
        write_wav(&d.join("b.wav"), 800);
        write_wav(&d.join("a.wav"), 800);
        write_wav(&d.join("sub/c.wav"), 800);
        std::fs::write(d.join("notes.txt"), "x").unwrap();
        let ev = run(std::slice::from_ref(&d));
        assert_eq!(
            track_paths(&ev),
            vec![d.join("a.wav"), d.join("b.wav"), d.join("sub/c.wav")]
        );
        assert!(ev.iter().all(|e| match e {
            AddEvent::Tracks(t) => !t.is_empty() && t.len() <= BATCH,
            _ => true,
        }));
    }

    #[test]
    fn m3u_keeps_missing_entries_with_title() {
        let d = test_dir("adder-m3u");
        write_wav(&d.join("here.wav"), 800);
        let list = d.join("l.m3u");
        std::fs::write(
            &list,
            format!(
                "#EXTM3U\n{}\n#EXTINF:12,Gone\n{}\n",
                d.join("here.wav").display(),
                d.join("gone.mp3").display()
            ),
        )
        .unwrap();
        let ev = run(&[list]);
        let tracks: Vec<&Track> = ev
            .iter()
            .flat_map(|e| match e {
                AddEvent::Tracks(t) => t.iter().collect(),
                _ => Vec::new(),
            })
            .collect();
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[1].title.as_deref(), Some("Gone"));
        assert_eq!(tracks[1].duration_ms, Some(12000));
    }

    #[test]
    fn missing_path_reports_not_found() {
        let d = test_dir("adder-missing");
        let ev = run(&[d.join("nope.wav")]);
        assert_eq!(ev.len(), 1);
        assert!(matches!(&ev[0], AddEvent::Problem(m) if m.starts_with("Not found: ")));
    }

    #[test]
    fn paths_keep_request_order() {
        let d = test_dir("adder-order");
        std::fs::create_dir_all(d.join("dir")).unwrap();
        write_wav(&d.join("dir/a.wav"), 800);
        write_wav(&d.join("z.wav"), 800);
        let ev = run(&[d.join("z.wav"), d.join("dir")]);
        assert_eq!(track_paths(&ev), vec![d.join("z.wav"), d.join("dir/a.wav")]);
    }

    fn problems(events: &[AddEvent]) -> Vec<&String> {
        events
            .iter()
            .filter_map(|e| match e {
                AddEvent::Problem(m) => Some(m),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn cancel_stops_inside_a_folder() {
        let d = test_dir("adder-cancel");
        write_wav(&d.join("a.wav"), 800);
        write_wav(&d.join("b.wav"), 800);
        let sink = RefCell::new(Vec::new());
        collect(std::slice::from_ref(&d), None, &|| true, &|ev| {
            sink.borrow_mut().push(ev)
        });
        assert!(
            !sink
                .into_inner()
                .iter()
                .any(|e| matches!(e, AddEvent::Tracks(_)))
        );
    }

    /// Runs `collect` with a cancel that is true only on its `n`th call (1-based);
    /// returns the events and the number of cancel calls made.
    fn run_cancel_at(paths: &[PathBuf], n: usize) -> (Vec<AddEvent>, usize) {
        let sink = RefCell::new(Vec::new());
        let calls = std::cell::Cell::new(0usize);
        collect(
            paths,
            None,
            &|| {
                calls.set(calls.get() + 1);
                calls.get() == n
            },
            &|ev| sink.borrow_mut().push(ev),
        );
        (sink.into_inner(), calls.get())
    }

    fn tracks_sent(ev: &[AddEvent]) -> usize {
        ev.iter()
            .filter(|e| matches!(e, AddEvent::Tracks(_)))
            .count()
    }

    #[test]
    fn cancel_between_files_of_a_folder() {
        let d = test_dir("adder-cancel-file");
        for n in ["a", "b", "c"] {
            write_wav(&d.join(format!("{n}.wav")), 800);
        }
        // Walk: 4 entries (calls 1-4); per-file checks are calls 5-7; call 6 is file b.
        let (ev, calls) = run_cancel_at(std::slice::from_ref(&d), 6);
        assert_eq!(tracks_sent(&ev), 0);
        assert_eq!(calls, 6);
    }

    #[test]
    fn cancel_during_the_last_file_drops_the_folder_batch() {
        let d = test_dir("adder-cancel-last");
        write_wav(&d.join("a.wav"), 800);
        // Walk: 2 entries, per-file check is call 3, final check before sending is call 4.
        let (ev, _) = run_cancel_at(std::slice::from_ref(&d), 4);
        assert_eq!(tracks_sent(&ev), 0);
    }

    #[test]
    fn cancel_during_the_file_that_fills_a_batch_drops_it() {
        let d = test_dir("adder-cancel-full");
        for i in 0..BATCH {
            write_wav(&d.join(format!("{i:03}.wav")), 800);
        }
        // Walk: BATCH + 1 entries, BATCH per-file checks, then the full-batch check.
        let (ev, _) = run_cancel_at(std::slice::from_ref(&d), 2 * BATCH + 2);
        assert_eq!(tracks_sent(&ev), 0);
    }

    #[test]
    fn cancel_between_m3u_entries() {
        let d = test_dir("adder-cancel-m3u");
        let list = d.join("l.m3u");
        let body: String = ["a", "b", "c"]
            .iter()
            .map(|n| {
                write_wav(&d.join(format!("{n}.wav")), 800);
                format!("{}\n", d.join(format!("{n}.wav")).display())
            })
            .collect();
        std::fs::write(&list, body).unwrap();
        // Per-entry checks are calls 1-3; call 2 is entry b.
        let (ev, calls) = run_cancel_at(std::slice::from_ref(&list), 2);
        assert_eq!(tracks_sent(&ev), 0);
        assert_eq!(calls, 2);
    }

    #[test]
    fn cancel_between_m3u_batches_drops_the_rest() {
        let d = test_dir("adder-cancel-m3u-batches");
        let list = d.join("l.m3u");
        let body: String = (0..=BATCH)
            .map(|i| format!("{}\n", d.join(format!("gone-{i}.wav")).display()))
            .collect();
        std::fs::write(&list, body).unwrap();
        // BATCH+1 per-entry checks, the check before the first batch, then the one before
        // the second batch.
        let (ev, calls) = run_cancel_at(std::slice::from_ref(&list), BATCH + 3);
        assert_eq!(tracks_sent(&ev), 1);
        assert_eq!(calls, BATCH + 3);
    }

    #[test]
    fn cancel_during_the_last_m3u_entry_drops_the_batch() {
        let d = test_dir("adder-cancel-m3u-last");
        let list = d.join("l.m3u");
        write_wav(&d.join("a.wav"), 800);
        std::fs::write(&list, format!("{}\n", d.join("a.wav").display())).unwrap();
        // Per-entry check is call 1, final check before sending is call 2.
        let (ev, _) = run_cancel_at(std::slice::from_ref(&list), 2);
        assert_eq!(tracks_sent(&ev), 0);
    }

    #[test]
    fn a_folder_adds_nothing_from_above_it_through_a_link() {
        use std::os::unix::fs::symlink;
        let d = test_dir("adder-link-up");
        let m = d.join("m");
        let box_ = m.join("box");
        std::fs::create_dir_all(box_.join("in")).unwrap();
        std::fs::create_dir_all(m.join("else")).unwrap();
        std::fs::create_dir_all(d.join("far")).unwrap();
        for f in [
            "m/a.wav",
            "m/else/e.wav",
            "m/box/b.wav",
            "m/box/in/c.wav",
            "far/f.wav",
        ] {
            write_wav(&d.join(f), 800);
        }
        symlink(&m, box_.join("up")).unwrap();
        symlink("..", box_.join("in/self")).unwrap();
        symlink(d.join("far"), box_.join("far")).unwrap();
        symlink(m.join("else"), box_.join("else")).unwrap();
        let lnk = d.join("lnk");
        symlink(&box_, &lnk).unwrap();

        let check = |dir: &Path, skipped: usize| {
            // The limit keeps a walk that follows `/` from reading the whole disk.
            let (sink, calls) = (RefCell::new(Vec::new()), std::cell::Cell::new(0));
            let limit = || {
                calls.set(calls.get() + 1);
                calls.get() > 100
            };
            collect(&[dir.to_path_buf()], None, &limit, &|ev| {
                sink.borrow_mut().push(ev)
            });
            let ev = sink.into_inner();
            let expected: Vec<PathBuf> = ["b.wav", "else/e.wav", "far/f.wav", "in/c.wav"]
                .iter()
                .map(|f| dir.join(f))
                .collect();
            assert_eq!(track_paths(&ev), expected);
            let p = problems(&ev);
            assert_eq!(p.len(), 1);
            let start = format!("{}: {skipped} entries could not be read (", dir.display());
            assert!(p[0].starts_with(&start), "{}", p[0]);
        };
        check(&box_, 2);
        check(&lnk, 2);
        // Made last: a walk that follows it ends at the limit.
        symlink("/", box_.join("root")).unwrap();
        check(&box_, 3);
        check(&lnk, 3);
        std::fs::remove_file(box_.join("root")).unwrap();
    }

    #[test]
    fn cancel_during_the_walk_sends_nothing() {
        let d = test_dir("adder-cancel-walk");
        write_wav(&d.join("a.wav"), 800);
        std::os::unix::fs::symlink(&d, d.join("self")).unwrap();
        // Walk: 3 entries (calls 1-3), one of them a problem; call 4 follows the walk.
        for n in 1..=4 {
            let sink = RefCell::new(Vec::new());
            let calls = std::cell::Cell::new(0usize);
            collect(
                std::slice::from_ref(&d),
                None,
                &|| {
                    calls.set(calls.get() + 1);
                    calls.get() >= n
                },
                &|ev| sink.borrow_mut().push(ev),
            );
            let ev = sink.into_inner();
            assert!(ev.is_empty(), "cancel at call {n}: {ev:?}");
        }
    }

    #[test]
    fn walk_errors_are_reported() {
        let d = test_dir("adder-walk-err");
        write_wav(&d.join("a.wav"), 800);
        std::os::unix::fs::symlink(d.join("nowhere.wav"), d.join("l.wav")).unwrap();
        let ev = run(std::slice::from_ref(&d));
        let p = problems(&ev);
        assert_eq!(p.len(), 1);
        assert!(p[0].contains("1 entries could not be read"), "{}", p[0]);
        assert_eq!(track_paths(&ev), vec![d.join("a.wav")]);
    }

    #[test]
    fn m3u_skips_folders_and_playlists() {
        let d = test_dir("adder-m3u-skip");
        std::fs::create_dir_all(d.join("sub")).unwrap();
        write_wav(&d.join("a.wav"), 800);
        std::fs::write(d.join("other.m3u"), "#EXTM3U\n").unwrap();
        let list = d.join("l.m3u");
        std::fs::write(
            &list,
            format!(
                "{}\n{}\n{}\n",
                d.join("a.wav").display(),
                d.join("sub").display(),
                d.join("other.m3u").display()
            ),
        )
        .unwrap();
        let ev = run(&[list]);
        assert_eq!(track_paths(&ev), vec![d.join("a.wav")]);
        let p = problems(&ev);
        assert_eq!(p.len(), 1);
        assert!(p[0].contains("skipped 2"), "{}", p[0]);
    }

    #[test]
    fn single_non_audio_file_is_a_problem() {
        let d = test_dir("adder-single-txt");
        let path = d.join("notes.txt");
        std::fs::write(&path, "x").unwrap();
        let ev = run(std::slice::from_ref(&path));
        assert_eq!(track_paths(&ev), Vec::<PathBuf>::new());
        assert_eq!(
            problems(&ev),
            vec![&format!("Not audio or video: {}", path.display())]
        );
    }

    #[test]
    fn m3u_skips_non_audio_entries() {
        let d = test_dir("adder-m3u-media");
        write_wav(&d.join("a.wav"), 800);
        std::fs::write(d.join("notes.txt"), "x").unwrap();
        let list = d.join("l.m3u");
        std::fs::write(
            &list,
            format!(
                "{}\n{}\n{}\n",
                d.join("a.wav").display(),
                d.join("notes.txt").display(),
                d.join("gone.mp3").display()
            ),
        )
        .unwrap();
        let ev = run(&[list]);
        assert_eq!(track_paths(&ev), vec![d.join("a.wav"), d.join("gone.mp3")]);
        let p = problems(&ev);
        assert_eq!(p.len(), 1);
        assert!(
            p[0].contains("skipped 1 entries that are not audio or video"),
            "{}",
            p[0]
        );
    }

    #[test]
    fn single_video_mkv_still_adds() {
        use crate::audio::decoder::fixtures::ffmpeg_fixture;
        let Some(path) = ffmpeg_fixture(
            &[
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=160x120:rate=25:duration=1",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=48000:duration=1",
                "-c:v",
                "libvpx-vp9",
                "-deadline",
                "realtime",
                "-cpu-used",
                "8",
                "-c:a",
                "libopus",
                "-shortest",
            ],
            "s7-video.mkv",
        ) else {
            return;
        };
        let ev = run(std::slice::from_ref(&path));
        assert_eq!(track_paths(&ev), vec![path.clone()]);
        assert!(problems(&ev).is_empty());
        std::fs::remove_file(path).unwrap();
    }

    /// One second of sound in `codec` at `path`, with a picture track too when `picture` is set.
    fn make_media(path: &Path, codec: &str, picture: bool) -> bool {
        use crate::audio::decoder::fixtures::ffmpeg_fixture;
        let mut args = vec![
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000:duration=1",
        ];
        if picture {
            args.extend([
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=160x120:rate=25:duration=1",
                "-c:v",
                "mpeg4",
            ]);
        }
        args.extend(["-c:a", codec]);
        ffmpeg_fixture(&args, path.to_str().unwrap()).is_some()
    }

    #[test]
    fn sound_only_mkv_is_added_when_picked() {
        let d = test_dir("adder-mkv-picked");
        for (name, codec) in [
            ("opus.mkv", "libopus"),
            ("aac.mkv", "aac"),
            ("CAPS.MKV", "aac"),
        ] {
            let path = d.join(name);
            if !make_media(&path, codec, false) {
                return;
            }
            let ev = run(std::slice::from_ref(&path));
            assert_eq!(track_paths(&ev), vec![path], "{name}");
            assert!(problems(&ev).is_empty(), "{name}");
        }
    }

    #[test]
    fn mkv_without_sound_this_build_decodes_is_a_problem() {
        let d = test_dir("adder-mkv-refused");
        let text = d.join("text.mkv");
        std::fs::write(&text, "x").unwrap();
        let ac3 = d.join("ac3.mkv");
        if !make_media(&ac3, "ac3", false) {
            return;
        }
        for path in [text, ac3] {
            let ev = run(std::slice::from_ref(&path));
            assert_eq!(track_paths(&ev), Vec::<PathBuf>::new());
            assert_eq!(
                problems(&ev),
                vec![&format!("Not audio or video: {}", path.display())]
            );
        }
    }

    #[test]
    fn a_folder_adds_its_mka_and_no_mkv() {
        let d = test_dir("adder-mkv-folder");
        if !(make_media(&d.join("sound.mka"), "libopus", false)
            && make_media(&d.join("sound.mkv"), "libopus", false)
            && make_media(&d.join("film.mkv"), "libopus", true))
        {
            return;
        }
        let ev = run(std::slice::from_ref(&d));
        assert_eq!(track_paths(&ev), vec![d.join("sound.mka")]);
        assert!(problems(&ev).is_empty());
    }

    #[test]
    fn m3u_adds_a_sound_only_mkv() {
        let d = test_dir("adder-mkv-m3u");
        let path = d.join("sound.mkv");
        if !make_media(&path, "libopus", false) {
            return;
        }
        let list = d.join("l.m3u");
        std::fs::write(&list, format!("{}\n", path.display())).unwrap();
        let ev = run(&[list]);
        assert_eq!(track_paths(&ev), vec![path]);
        assert!(problems(&ev).is_empty());
    }

    #[test]
    fn huge_extinf_duration_does_not_overflow() {
        let d = test_dir("adder-huge");
        let list = d.join("l.m3u");
        std::fs::write(
            &list,
            format!(
                "#EXTM3U\n#EXTINF:9223372036854775807,Huge\n{}\n",
                d.join("gone.mp3").display()
            ),
        )
        .unwrap();
        let ev = run(&[list]);
        let tracks: Vec<&Track> = ev
            .iter()
            .flat_map(|e| match e {
                AddEvent::Tracks(t) => t.iter().collect(),
                _ => Vec::new(),
            })
            .collect();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].duration_ms, None);
    }
}
