//! `VideoPlayer` over libmpv: one mpv core with its own window, one event thread.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use anyhow::anyhow;
use crossbeam_channel::{Receiver, Sender};
use libmpv2::events::{Event, PropertyData};
use libmpv2::{Format, Mpv, mpv_end_file_reason, mpv_error};

use super::events::{
    EndReason, KEY_MSG, Levels, Mapper, Raw, VideoEvent, WINDOW_KEYS, mpv_audio_device, mpv_secs,
    mpv_sleep_volume,
};
use super::{Closer, MpvPort, hypr};
use crate::shortcuts::Action;

const WAIT_SECS: f64 = 0.5;

/// Label of the one audio filter the player adds, so that no other filter is touched.
const TEMPO_LABEL: &str = "@khz-tempo";
/// The stretcher for Tempo, in place of mpv's default, which sounds choppy at slow speeds.
const TEMPO_FILTER: &str = "rubberband";

pub struct VideoPlayer {
    /// Taken only by `drop`, which closes it through `closer`.
    mpv: Option<Arc<Mpv>>,
    closer: Closer,
    rx: Receiver<VideoEvent>,
    /// For events made on the caller's side (a path mpv cannot be given).
    tx: Sender<VideoEvent>,
    /// Path of the newest accepted `loadfile replace`. mpv's `path` property is not synchronous
    /// with `StartFile` (a missing file may have cleared it already), so this is the fallback.
    /// mpv may skip or coalesce older loads but always ends on the newest one, which is also the
    /// only path the app accepts events for. Matching by path can mislabel a fast-failing older
    /// load; see `start_path`.
    last_load: Arc<Mutex<Option<PathBuf>>>,
    /// How many loads mpv accepted.
    loads: AtomicU32,
    /// mpv began the newest load. Written only under `last_load`.
    begun: Arc<AtomicBool>,
    /// The wanted speed and volume. Held while writing them, so the event thread's guard
    /// cannot put back an older value.
    levels: Arc<Mutex<Levels>>,
    pos_ms: Arc<AtomicU64>,
    alive: Arc<AtomicBool>,
    closing: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl VideoPlayer {
    /// Creates the mpv core and its event thread. The window appears with the first file.
    pub fn new(repaint: egui::Context, closer: Closer) -> anyhow::Result<Self> {
        Self::with_options(repaint, closer, &[])
    }

    /// `extra` options are applied after the defaults (tests use them for a null output).
    fn with_options(
        repaint: egui::Context,
        closer: Closer,
        extra: &[(&str, &str)],
    ) -> anyhow::Result<Self> {
        let mpv = Mpv::with_initializer(|init| {
            for (k, v) in [
                ("ytdl", "no"),
                ("idle", "yes"),
                ("keep-open", "yes"),
                ("force-window", "yes"),
                ("input-default-bindings", "yes"),
                ("input-vo-keyboard", "yes"),
            ] {
                init.set_option(k, v)?;
            }
            for (k, v) in [
                ("wayland-app-id", "khz-player-video"),
                ("title", "${media-title} - khz-player"),
                ("audio-client-name", "khz-player"),
            ] {
                if let Err(e) = init.set_option(k, v) {
                    tracing::warn!("mpv option {k}: {}", error_text(&e));
                }
            }
            for &(k, v) in extra {
                init.set_option(k, v)?;
            }
            Ok(())
        })
        .map_err(|e| anyhow!("libmpv: {}", error_text(&e)))?;
        for (name, format, id) in [
            ("pause", Format::Flag, 1),
            ("time-pos", Format::Double, 2),
            ("duration", Format::Double, 3),
            ("eof-reached", Format::Flag, 4),
            ("speed", Format::Double, 5),
            ("volume", Format::Double, 6),
            ("mute", Format::Flag, 7),
        ] {
            mpv.observe_property(name, format, id)
                .map_err(|e| anyhow!("libmpv: observe {name}: {}", error_text(&e)))?;
        }
        // mpv's own Alt+v (secondary subtitles) is dropped so the key means one thing here.
        Self::log("keybind", mpv.command("keybind", &["Alt+v", "ignore"]));
        // mpv would change speed, volume, mute and position itself; these keys go to the app
        // instead.
        for &(key, action) in WINDOW_KEYS {
            let command = match action {
                // A seek through the client API draws no bar, so the binding shows it.
                Some(Action::SeekRel(_)) => {
                    format!("repeatable script-message {KEY_MSG} \"{key}\"; osd-bar show-progress")
                }
                Some(_) => format!("repeatable script-message {KEY_MSG} \"{key}\""),
                None => "ignore".to_string(),
            };
            Self::log("keybind", mpv.command("keybind", &[key, &command]));
        }
        let mpv = Arc::new(mpv);
        let (tx, rx) = crossbeam_channel::unbounded();
        let last_load = Arc::new(Mutex::new(None));
        let begun = Arc::new(AtomicBool::new(false));
        let levels = Arc::new(Mutex::new(Levels::default()));
        let pos_ms = Arc::new(AtomicU64::new(0));
        let alive = Arc::new(AtomicBool::new(true));
        let closing = Arc::new(AtomicBool::new(false));
        let thread = {
            let (mpv, tx, pos_ms) = (mpv.clone(), tx.clone(), pos_ms.clone());
            let (last_load, levels) = (last_load.clone(), levels.clone());
            let begun = begun.clone();
            let (alive, closing) = (alive.clone(), closing.clone());
            std::thread::Builder::new()
                .name("mpv-events".into())
                .spawn(move || {
                    event_loop(
                        &mpv, &tx, &last_load, &begun, &levels, &pos_ms, &alive, &closing, &repaint,
                    )
                })?
        };
        Ok(VideoPlayer {
            mpv: Some(mpv),
            closer,
            rx,
            tx,
            last_load,
            loads: AtomicU32::new(0),
            begun,
            levels,
            pos_ms,
            alive,
            closing,
            thread: Some(thread),
        })
    }

    fn mpv(&self) -> &Mpv {
        self.mpv.as_deref().expect("mpv is taken only in drop")
    }

    fn alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    fn osd(&self, text: &str) -> libmpv2::Result<()> {
        self.mpv().command("show-text", &[text])
    }

    fn log<T>(what: &str, r: libmpv2::Result<T>) {
        if let Err(e) = r {
            tracing::debug!("mpv {what}: {}", error_text(&e));
        }
    }
}

impl MpvPort for VideoPlayer {
    /// Loads `path` replacing the current file; `start` and `pause` are set as properties
    /// because the argument position of `loadfile` per-file options differs between mpv versions.
    fn load(&self, path: &Path, play: bool, start: Duration) {
        if !self.alive() {
            return;
        }
        let Some(p) = path.to_str() else {
            let _ = self.tx.send(VideoEvent::Ended {
                path: path.to_path_buf(),
                error: Some("path is not valid UTF-8".into()),
            });
            return;
        };
        Self::log("pause", self.mpv().set_property("pause", !play));
        // A set `start` makes mpv queue a start seek, even "0.000"; "none" avoids it.
        let start = if start == Duration::ZERO {
            "none".to_string()
        } else {
            mpv_secs(start)
        };
        Self::log("start", self.mpv().set_property("start", start.as_str()));
        // Lock across the command so the slot always names mpv's newest accepted load.
        let mut last_load = self.last_load.lock().unwrap();
        match self.mpv().command("loadfile", &[p, "replace"]) {
            Ok(()) => {
                *last_load = Some(path.to_path_buf());
                self.loads.fetch_add(1, Ordering::Relaxed);
                self.begun.store(false, Ordering::Release);
            }
            Err(e) => {
                tracing::debug!("mpv loadfile: {}", error_text(&e));
                let _ = self.tx.send(VideoEvent::Ended {
                    path: path.to_path_buf(),
                    error: Some(error_text(&e)),
                });
            }
        }
    }

    fn play(&self) {
        if self.alive() {
            Self::log("play", self.mpv().set_property("pause", false));
        }
    }

    fn pause(&self) {
        if self.alive() {
            Self::log("pause", self.mpv().set_property("pause", true));
        }
    }

    fn stop(&self) {
        if self.alive() {
            Self::log("stop", self.mpv().command("stop", &[]));
        }
    }

    fn seek(&self, to: Duration) {
        if self.alive() {
            Self::log(
                "seek",
                self.mpv().command("seek", &[&mpv_secs(to), "absolute"]),
            );
        }
    }

    fn seek_rel(&self, ms: i64) {
        if self.alive() {
            let s = format!("{:.3}", ms as f64 / 1000.0);
            // mpv seeks to keyframes for relative seeks by default.
            Self::log("seek", self.mpv().command("seek", &[&s, "relative+exact"]));
        }
    }

    fn set_volume(&self, v: f32, sleep_gain: f32) {
        if self.alive() {
            let volume = mpv_sleep_volume(v, sleep_gain);
            let mut levels = self.levels.lock().unwrap();
            levels.volume = Some(volume);
            Self::log("volume", self.mpv().set_property("volume", volume));
        }
    }

    fn set_speed(&self, speed: f32, pitch_correction: bool) {
        if self.alive() {
            // Callers pass snapped speeds, so normal speed is exactly 1.0.
            let stretch = pitch_correction && speed != 1.0;
            // Added before the speed is written and removed after the pitch flag.
            if stretch {
                tempo_filter(self.mpv(), true, TEMPO_FILTER);
            }
            let speed = f64::from(speed);
            let mut levels = self.levels.lock().unwrap();
            levels.speed = Some(speed);
            Self::log("speed", self.mpv().set_property("speed", speed));
            drop(levels);
            Self::log(
                "audio-pitch-correction",
                self.mpv()
                    .set_property("audio-pitch-correction", pitch_correction),
            );
            if !stretch {
                tempo_filter(self.mpv(), false, TEMPO_FILTER);
            }
        }
    }

    fn set_device(&self, dev: Option<&str>) {
        if self.alive() {
            Self::log(
                "audio-device",
                self.mpv()
                    .set_property("audio-device", mpv_audio_device(dev).as_str()),
            );
        }
    }

    fn held_up(&self) -> bool {
        // Without the lock, which the event thread can hold while mpv does not answer.
        self.loads.load(Ordering::Relaxed) > 1 && !self.begun.load(Ordering::Acquire)
    }

    /// On Hyprland focuses the window through its socket on a background thread; elsewhere
    /// toggling `ontop` raises on X11 and other Wayland compositors decide.
    fn raise(&self) {
        if !self.alive() {
            return;
        }
        let sock = hypr::socket_path(
            std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").as_deref(),
            std::env::var_os("XDG_RUNTIME_DIR").as_deref(),
        );
        if let Some(sock) = sock {
            hypr::spawn_focus(sock);
            return;
        }
        Self::log("ontop", self.mpv().set_property("ontop", true));
        Self::log("ontop", self.mpv().set_property("ontop", false));
    }

    fn show_text(&self, text: &str) {
        if self.alive() {
            Self::log("show-text", self.osd(text));
        }
    }

    fn position(&self) -> Duration {
        Duration::from_millis(self.pos_ms.load(Ordering::Relaxed))
    }

    fn poll(&self) -> Vec<VideoEvent> {
        self.rx.try_iter().collect()
    }
}

impl Drop for VideoPlayer {
    /// A core stuck in an open answers commands but cannot be destroyed until the open returns,
    /// so all that can wait runs under `closer`.
    fn drop(&mut self) {
        self.closing.store(true, Ordering::Release);
        let (mpv, thread) = (self.mpv.take(), self.thread.take());
        let alive = self.alive.clone();
        self.closer.close(move || {
            let Some(mpv) = mpv else { return };
            if alive.load(Ordering::Acquire) {
                // Closes the window even while an open is stuck.
                VideoPlayer::log("vo", mpv.set_property("vo", "null"));
                VideoPlayer::log("quit", mpv.command("quit", &[]));
            }
            if let Some(t) = thread {
                let _ = t.join();
            }
            // Last: dropping the only `Arc` left is `mpv_destroy`.
            drop(mpv);
        });
    }
}

/// Adds or removes the Tempo filter. Both may be repeated: mpv replaces a filter of the same
/// label and accepts the removal of a missing one. A `filter` libmpv does not have changes
/// nothing, so mpv's default stretches.
fn tempo_filter(mpv: &Mpv, on: bool, filter: &str) {
    let r = if on {
        mpv.command("af", &["add", &format!("{TEMPO_LABEL}:{filter}")])
    } else {
        mpv.command("af", &["remove", TEMPO_LABEL])
    };
    VideoPlayer::log("af", r);
}

#[allow(clippy::too_many_arguments)]
fn event_loop(
    mpv: &Mpv,
    tx: &Sender<VideoEvent>,
    last_load: &Mutex<Option<PathBuf>>,
    begun: &AtomicBool,
    levels: &Mutex<Levels>,
    pos_ms: &AtomicU64,
    alive: &AtomicBool,
    closing: &AtomicBool,
    repaint: &egui::Context,
) {
    let mut mapper = Mapper::new();
    loop {
        let (raw, last) = match mpv.wait_event(WAIT_SECS) {
            None => {
                if closing.load(Ordering::Acquire) {
                    break;
                }
                continue;
            }
            Some(Err(e)) => (
                Some(Raw::EndFile {
                    reason: EndReason::Error,
                    error: Some(error_text(&e)),
                }),
                false,
            ),
            Some(Ok(ev)) => match ev {
                Event::StartFile => {
                    note_begun(mpv, last_load, begun);
                    (Some(Raw::StartFile(start_path(mpv, last_load))), false)
                }
                Event::FileLoaded => (Some(Raw::FileLoaded), false),
                Event::EndFile(r) => (
                    Some(Raw::EndFile {
                        reason: end_reason(r),
                        error: None,
                    }),
                    false,
                ),
                Event::Seek => (Some(Raw::Seek), false),
                Event::PlaybackRestart => (
                    Some(Raw::PlaybackRestart(
                        mpv.get_property::<f64>("time-pos").ok(),
                    )),
                    false,
                ),
                Event::PropertyChange { name, change, .. } => {
                    guard_levels(mpv, levels, name, &change);
                    (property(mpv, name, change), false)
                }
                Event::ClientMessage(args) => (key_message(&args), false),
                Event::Shutdown => (
                    Some(Raw::Shutdown {
                        ours: closing.load(Ordering::Acquire),
                    }),
                    true,
                ),
                _ => (None, false),
            },
        };
        if let Some(raw) = raw {
            let events = mapper.feed(raw);
            pos_ms.store(mapper.position().as_millis() as u64, Ordering::Relaxed);
            if !events.is_empty() {
                for e in events {
                    let _ = tx.send(e);
                }
                repaint.request_repaint();
            }
        }
        if last {
            alive.store(false, Ordering::Release);
            break;
        }
    }
}

/// Records on a start-file event that mpv began the newest load. The event does not say which
/// load it is for, so mpv is asked whether it has taken up the only playlist entry, which
/// `loadfile replace` made the newest load: the event of an older load, read late, does not
/// count. The lock keeps a new load out between the question and the answer.
fn note_begun(mpv: &Mpv, last_load: &Mutex<Option<PathBuf>>, begun: &AtomicBool) {
    let _no_load = last_load.lock().unwrap();
    if mpv.get_property::<bool>("playlist/0/playing") == Ok(true) {
        begun.store(true, Ordering::Release);
    }
}

/// The path of the file a `StartFile` event is for: mpv's live `path`, else the newest accepted
/// load (mpv may already have cleared `path` for a missing file that fails fast).
///
/// Known limit (yman 161): a `StartFile` cannot be tied to its load, because libmpv2 7.0.1's
/// `Event::StartFile` has no payload and `Event::EndFile` drops `playlist_entry_id`. Residual
/// mislabel: when a missing file A is loaded and then B, A's `StartFile` (and so A's error) can
/// be labelled B. The app then reports B as failed and `skip_failed` skips it. This also happens
/// when the live `path` is already B. It is rare, as it needs a fast double load of a missing
/// file. Revisit when libmpv2 exposes `playlist_entry_id` on `StartFile`/`EndFile`, or when mpv
/// 0.38 or later can be required (`loadfile` returns the entry id there).
fn start_path(mpv: &Mpv, last_load: &Mutex<Option<PathBuf>>) -> Option<PathBuf> {
    let last = last_load.lock().unwrap();
    pick_start(
        mpv.get_property::<String>("path").ok().map(PathBuf::from),
        last.as_ref(),
    )
}

fn pick_start(live: Option<PathBuf>, last: Option<&PathBuf>) -> Option<PathBuf> {
    live.or_else(|| last.cloned())
}

/// Undoes a change of speed, volume or mute that the player did not make, as from the mpv
/// window's menu or console.
fn guard_levels(mpv: &Mpv, levels: &Mutex<Levels>, name: &str, change: &PropertyData<'_>) {
    match change {
        PropertyData::Double(got) => {
            let levels = levels.lock().unwrap();
            if let Some(want) = levels.restore(name, *got) {
                VideoPlayer::log(name, mpv.set_property(name, want));
            }
        }
        // The player never mutes.
        PropertyData::Flag(true) if name == "mute" => {
            VideoPlayer::log(name, mpv.set_property(name, false));
        }
        _ => {}
    }
}

/// The key of a bound window key's script message; other scripts' messages give `None`.
fn key_message(args: &[&str]) -> Option<Raw> {
    match args {
        [name, key] if *name == KEY_MSG => Some(Raw::Key(key.to_string())),
        _ => None,
    }
}

fn property(mpv: &Mpv, name: &str, change: PropertyData<'_>) -> Option<Raw> {
    match (name, change) {
        ("pause", PropertyData::Flag(on)) => Some(Raw::Pause {
            on,
            // False when it cannot be read, as with no file, so that the pause shows.
            at_end: on && mpv.get_property::<bool>("eof-reached") == Ok(true),
        }),
        ("eof-reached", PropertyData::Flag(b)) => Some(Raw::EofReached(b)),
        ("time-pos", PropertyData::Double(s)) => Some(Raw::TimePos(Some(s))),
        ("time-pos", PropertyData::None) => Some(Raw::TimePos(None)),
        ("duration", PropertyData::Double(s)) => Some(Raw::Duration(Some(s))),
        ("duration", PropertyData::None) => Some(Raw::Duration(None)),
        _ => None,
    }
}

fn end_reason(r: libmpv2::EndFileReason) -> EndReason {
    match r {
        mpv_end_file_reason::Eof => EndReason::Eof,
        mpv_end_file_reason::Stop => EndReason::Stop,
        mpv_end_file_reason::Quit => EndReason::Quit,
        mpv_end_file_reason::Error => EndReason::Error,
        mpv_end_file_reason::Redirect => EndReason::Redirect,
        _ => EndReason::Stop,
    }
}

/// Version of the libmpv in use. It opens a core of its own: no file, no window.
pub fn libmpv_version() -> Result<String, String> {
    let mpv = Mpv::new().map_err(|e| error_text(&e))?;
    let v = mpv
        .get_property::<String>("mpv-version")
        .map_err(|e| error_text(&e))?;
    Ok(v.strip_prefix("mpv ").unwrap_or(&v).to_string())
}

/// `libmpv2::Error` prints as `Debug`; this gives short texts for the codes users hit.
fn error_text(e: &libmpv2::Error) -> String {
    match e {
        libmpv2::Error::Raw(code) => match *code {
            mpv_error::LoadingFailed => "loading failed".into(),
            mpv_error::UnknownFormat => "unknown file format".into(),
            mpv_error::NothingToPlay => "nothing to play".into(),
            mpv_error::AoInitFailed => "audio output failed".into(),
            mpv_error::VoInitFailed => "video output failed".into(),
            c => format!("mpv error {c}"),
        },
        libmpv2::Error::VersionMismatch { loaded, .. } => {
            format!("libmpv API {}.{}, need 2.x", loaded >> 16, loaded & 0xffff)
        }
        other => format!("{other:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::decoder::fixtures::ffmpeg_fixture;
    use crate::video::MpvPort;
    use std::ffi::{c_char, c_int, c_void};
    use std::time::Instant;

    const NULL_OUT: &[(&str, &str)] = &[("vo", "null"), ("ao", "null"), ("force-window", "no")];

    #[test]
    fn libmpv_reports_its_version() {
        let v = libmpv_version().expect("libmpv version");
        assert!(!v.is_empty() && !v.starts_with("mpv "), "{v}");
    }

    #[test]
    fn start_path_prefers_live_then_newest_load() {
        let (a, b) = (PathBuf::from("/a.mp4"), PathBuf::from("/b.mp4"));
        // Live path wins, even over a different newest load (a late StartFile for an older file).
        assert_eq!(pick_start(Some(a.clone()), Some(&b)), Some(a));
        // mpv already cleared `path` (missing file): the newest accepted load, never an older one.
        assert_eq!(pick_start(None, Some(&b)), Some(b));
        assert_eq!(pick_start(None, None), None);
    }

    fn player() -> VideoPlayer {
        VideoPlayer::with_options(egui::Context::default(), Closer::default(), NULL_OUT)
            .expect("libmpv new")
    }

    fn fixture(name: &str) -> Option<PathBuf> {
        fixture_of(1, name)
    }

    /// A video with sound of `secs` seconds.
    fn fixture_of(secs: u32, name: &str) -> Option<PathBuf> {
        ffmpeg_fixture(
            &[
                "-f",
                "lavfi",
                "-i",
                &format!("testsrc=duration={secs}:size=64x48:rate=10"),
                "-f",
                "lavfi",
                "-i",
                &format!("sine=frequency=440:duration={secs}"),
                "-c:v",
                "mpeg4",
                "-c:a",
                "aac",
                "-shortest",
            ],
            name,
        )
    }

    /// Polls until `pick` returns a value from an event, or fails after 30 s, which only a hang
    /// reaches, with the events seen.
    fn wait_for<T>(
        vp: &VideoPlayer,
        seen: &mut Vec<VideoEvent>,
        what: &str,
        mut pick: impl FnMut(&VideoEvent) -> Option<T>,
    ) -> T {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            for e in vp.poll() {
                seen.push(e);
            }
            if let Some(i) = seen.iter().position(|e| pick(e).is_some()) {
                let e = seen.remove(i);
                return pick(&e).unwrap();
            }
            assert!(
                Instant::now() < deadline,
                "timeout waiting for {what}; seen {seen:?}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn plays_generated_file_to_end() {
        let Some(p) = fixture("video-mpv-1s.mp4") else {
            return;
        };
        let vp = player();
        vp.load(&p, true, Duration::ZERO);
        let mut seen = Vec::new();
        wait_for(&vp, &mut seen, "Started", |e| {
            (e == &VideoEvent::Started(p.clone())).then_some(())
        });
        let d = wait_for(&vp, &mut seen, "Duration", |e| match e {
            VideoEvent::Duration(d) => Some(*d),
            _ => None,
        });
        assert!((0.8..=1.3).contains(&d.as_secs_f64()), "duration {d:?}");
        wait_for(&vp, &mut seen, "Ended", |e| {
            (e == &VideoEvent::Ended {
                path: p.clone(),
                error: None,
            })
                .then_some(())
        });
        assert!(
            !seen.iter().any(|e| matches!(e, VideoEvent::Seeked(_))),
            "spurious Seeked after a plain load: {seen:?}"
        );
    }

    #[test]
    fn seek_reports_position() {
        let Some(p) = fixture("video-mpv-seek.mp4") else {
            return;
        };
        let vp = player();
        vp.load(&p, false, Duration::ZERO);
        let mut seen = Vec::new();
        wait_for(&vp, &mut seen, "Started", |e| {
            matches!(e, VideoEvent::Started(_)).then_some(())
        });
        vp.seek(Duration::from_millis(500));
        let d = wait_for(&vp, &mut seen, "Seeked", |e| match e {
            VideoEvent::Seeked(d) => Some(*d),
            _ => None,
        });
        assert!((0.35..=0.65).contains(&d.as_secs_f64()), "seeked {d:?}");
        let pos = vp.position().as_secs_f64();
        assert!((0.35..=0.65).contains(&pos), "position {pos}");
    }

    /// With keyframes at 0, 8 and 16 s a keyframe seek lands far from the requested time.
    #[test]
    fn relative_seek_ignores_keyframes() {
        let Some(p) = ffmpeg_fixture(
            &[
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=20:size=64x48:rate=10",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=20",
                "-c:v",
                "mpeg4",
                "-g",
                "600",
                "-force_key_frames",
                "0,8,16",
                "-c:a",
                "aac",
                "-shortest",
            ],
            "video-mpv-sparse.mkv",
        ) else {
            return;
        };
        let vp = player();
        vp.load(&p, false, Duration::ZERO);
        let mut seen = Vec::new();
        wait_for(&vp, &mut seen, "Started", |e| {
            matches!(e, VideoEvent::Started(_)).then_some(())
        });
        for (ms, want) in [(5000, 4.9..=5.1), (-2000, 2.9..=3.1)] {
            vp.seek_rel(ms);
            let d = wait_for(&vp, &mut seen, "Seeked", |e| match e {
                VideoEvent::Seeked(d) => Some(*d),
                _ => None,
            });
            assert!(want.contains(&d.as_secs_f64()), "seeked {d:?}");
            let pos = vp.position().as_secs_f64();
            assert!(want.contains(&pos), "position {pos}");
        }
    }

    #[test]
    fn missing_file_ends_with_error() {
        let vp = player();
        let p = PathBuf::from("/nonexistent/khz-video.mp4");
        vp.load(&p, true, Duration::ZERO);
        let mut seen = Vec::new();
        wait_for(&vp, &mut seen, "Ended with error", |e| match e {
            VideoEvent::Ended {
                path,
                error: Some(_),
            } if *path == p => Some(()),
            _ => None,
        });
    }

    #[test]
    fn missing_then_valid_starts_under_its_own_path() {
        let Some(good) = fixture("video-mpv-order.mp4") else {
            return;
        };
        let vp = player();
        let bad = PathBuf::from("/nonexistent/khz-video-order.mp4");
        vp.load(&bad, true, Duration::ZERO);
        vp.load(&good, true, Duration::ZERO);
        let mut seen = Vec::new();
        // mpv may drop the first load before it starts (then it reports nothing for it) or fail it;
        // either way the valid file must start and end under its own path.
        wait_for(&vp, &mut seen, "Started for the valid path", |e| {
            (e == &VideoEvent::Started(good.clone())).then_some(())
        });
        wait_for(&vp, &mut seen, "Ended for the valid path", |e| {
            (e == &VideoEvent::Ended {
                path: good.clone(),
                error: None,
            })
                .then_some(())
        });
    }

    #[test]
    fn drop_does_not_hang() {
        let Some(p) = fixture("video-mpv-drop.mp4") else {
            return;
        };
        let vp = player();
        let closer = vp.closer.clone();
        vp.load(&p, true, Duration::ZERO);
        drop(vp);
        assert_eq!(closer.stuck(), 0);
    }

    unsafe extern "C" {
        /// From the linked libmpv (`stream_cb.h`).
        fn mpv_stream_cb_add_ro(
            ctx: *mut c_void,
            protocol: *const c_char,
            user_data: *mut c_void,
            open_fn: unsafe extern "C" fn(*mut c_void, *mut c_char, *mut c_void) -> c_int,
        ) -> c_int;
    }

    /// An open that does not return until the flag given to `add_hang` is set, then fails. It
    /// gives up after 10 s, so that a caller held by it fails the test instead of hanging it.
    unsafe extern "C" fn open_stuck(release: *mut c_void, _: *mut c_char, _: *mut c_void) -> c_int {
        // SAFETY: `add_hang` passes a `&'static AtomicBool`.
        let release = unsafe { &*release.cast::<AtomicBool>() };
        let start = Instant::now();
        while !release.load(Ordering::Acquire) && start.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(10));
        }
        mpv_error::LoadingFailed
    }

    /// Makes `hang://` files open only once `release` is set.
    fn add_hang(vp: &VideoPlayer, release: &'static AtomicBool) {
        // SAFETY: the handle is live, the name is NUL-terminated and `open_stuck` only reads
        // the flag, which lives as long as the process.
        let added = unsafe {
            mpv_stream_cb_add_ro(
                vp.mpv().ctx.as_ptr().cast(),
                c"hang".as_ptr(),
                std::ptr::from_ref(release).cast_mut().cast(),
                open_stuck,
            )
        };
        assert_eq!(added, 0);
    }

    /// The order the app relies on: mpv's start-file event comes when mpv takes up a load,
    /// also one whose open then never returns, and not while an earlier open keeps mpv from it.
    #[test]
    fn held_up_until_mpv_begins_the_load() {
        static RELEASE: AtomicBool = AtomicBool::new(false);
        let Some(p) = fixture("video-mpv-held.mp4") else {
            return;
        };
        let vp = player();
        add_hang(&vp, &RELEASE);
        vp.load(&p, true, Duration::ZERO);
        assert!(!vp.held_up(), "a new mpv holds no earlier file");
        let mut seen = Vec::new();
        wait_for(&vp, &mut seen, "Started", |e| {
            (e == &VideoEvent::Started(p.clone())).then_some(())
        });

        vp.load(Path::new("hang://x"), true, Duration::ZERO);
        let deadline = Instant::now() + Duration::from_secs(5);
        while vp.held_up() {
            assert!(Instant::now() < deadline, "no start-file for a stuck open");
            std::thread::sleep(Duration::from_millis(20));
        }

        vp.load(&p, true, Duration::ZERO);
        std::thread::sleep(Duration::from_millis(500));
        // As when the start-file event of an older load is read only now.
        note_begun(vp.mpv(), &vp.last_load, &vp.begun);
        let held = vp.held_up();
        RELEASE.store(true, Ordering::Release);
        assert!(held, "the earlier open keeps mpv from this load");
        wait_for(&vp, &mut seen, "Started behind the released open", |e| {
            (e == &VideoEvent::Started(p.clone())).then_some(())
        });
        assert!(!vp.held_up());
    }

    #[test]
    fn closing_a_stuck_core_returns() {
        static RELEASE: AtomicBool = AtomicBool::new(false);
        let vp = player();
        let closer = vp.closer.clone();
        add_hang(&vp, &RELEASE);
        vp.load(Path::new("hang://x"), true, Duration::ZERO);
        std::thread::sleep(Duration::from_millis(300));
        let start = Instant::now();
        drop(vp);
        let (took, stuck) = (start.elapsed(), closer.stuck());
        RELEASE.store(true, Ordering::Release);
        assert!(took < Duration::from_secs(2), "drop took {took:?}");
        assert_eq!(stuck, 1);
        let deadline = Instant::now() + Duration::from_secs(5);
        while closer.stuck() != 0 {
            assert!(Instant::now() < deadline, "the close did not return");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn press(vp: &VideoPlayer, command: &str, key: &str) {
        vp.mpv().command(command, &[key]).expect(command);
    }

    fn wait_for_key(vp: &VideoPlayer, seen: &mut Vec<VideoEvent>, key: &str, a: Action) {
        wait_for(vp, seen, key, |e| (e == &VideoEvent::Key(a)).then_some(()));
    }

    fn keys(seen: &[VideoEvent]) -> Vec<&VideoEvent> {
        seen.iter()
            .filter(|e| matches!(e, VideoEvent::Key(_)))
            .collect()
    }

    #[test]
    fn window_keys_reach_the_app() {
        let vp = player();
        let mut seen = Vec::new();
        let names = vp.mpv().get_property::<String>("input-key-list").unwrap();
        for &(key, action) in WINDOW_KEYS {
            // mpv before 0.39 has no such names: the keypad types `*` and `/` there.
            let keypad = matches!(key, "KP_MULTIPLY" | "KP_DIVIDE");
            if keypad && !names.split(',').any(|n| n == key) {
                continue;
            }
            match action {
                Some(a) => {
                    press(&vp, "keypress", key);
                    wait_for_key(&vp, &mut seen, key, a);
                }
                // Messages arrive in order: one from `key` would come before that of `]`.
                None => {
                    press(&vp, "keypress", key);
                    press(&vp, "keypress", "]");
                    wait_for_key(&vp, &mut seen, key, Action::SpeedDelta(1));
                }
            }
            assert!(keys(&seen).is_empty(), "{key}: {seen:?}");
        }
    }

    #[test]
    fn held_window_key_repeats() {
        let vp = player();
        let mut seen = Vec::new();
        press(&vp, "keydown", "]");
        for i in 1..=3 {
            wait_for(&vp, &mut seen, &format!("event {i} of the held key"), |e| {
                (e == &VideoEvent::Key(Action::SpeedDelta(1))).then_some(())
            });
        }
        press(&vp, "keyup", "]");
    }

    #[test]
    fn arrows_seek_through_the_app() {
        let vp = player();
        let mut seen = Vec::new();
        for (key, ms) in [("LEFT", -5000), ("RIGHT", 5000)] {
            let seek = Action::SeekRel(ms);
            press(&vp, "keydown", key);
            for i in 1..=3 {
                wait_for(&vp, &mut seen, &format!("{key} {i}"), |e| {
                    (e == &VideoEvent::Key(seek)).then_some(())
                });
            }
            press(&vp, "keyup", key);
            // Messages arrive in order: a repeat of `key` still queued comes before that of `]`.
            press(&vp, "keypress", "]");
            wait_for_key(&vp, &mut seen, key, Action::SpeedDelta(1));
            seen.clear();
            // The shifted arrow stays mpv's own.
            press(&vp, "keypress", &format!("Shift+{key}"));
            press(&vp, "keypress", "]");
            wait_for_key(&vp, &mut seen, key, Action::SpeedDelta(1));
            assert!(keys(&seen).is_empty(), "Shift+{key}: {seen:?}");
        }
    }

    /// mpv pauses itself at the end, before it reports the end of a file without sound and of a
    /// seek past the end.
    #[test]
    fn no_pause_shows_at_the_end() {
        let silent = ffmpeg_fixture(
            &[
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=1:size=64x48:rate=10",
                "-c:v",
                "mpeg4",
            ],
            "video-mpv-end-silent.mp4",
        );
        let (Some(silent), Some(sound)) = (silent, fixture("video-mpv-end-sound.mp4")) else {
            return;
        };
        for (p, seek) in [
            (&silent, false),
            (&sound, false),
            (&silent, true),
            (&sound, true),
        ] {
            let row = format!("{}, seek {seek}", p.display());
            let vp = player();
            vp.load(p, true, Duration::ZERO);
            let mut seen = Vec::new();
            wait_for(&vp, &mut seen, "Started", |e| {
                matches!(e, VideoEvent::Started(_)).then_some(())
            });
            if seek {
                vp.seek_rel(5000);
            }
            // The events before `Ended` stay in `seen`.
            wait_for(&vp, &mut seen, "Ended", |e| {
                matches!(e, VideoEvent::Ended { .. }).then_some(())
            });
            // For a late pause of mpv.
            std::thread::sleep(Duration::from_millis(500));
            seen.extend(vp.poll());
            assert!(
                !seen
                    .iter()
                    .any(|e| matches!(e, VideoEvent::Paused(_) | VideoEvent::Ended { .. })),
                "{row}: {seen:?}"
            );
        }
    }

    /// Any pause before the end is the user's. The video is 10 s long, so that a machine that
    /// stops for a moment does not reach the end before the pause.
    #[test]
    fn a_pause_just_before_the_end_shows() {
        let Some(p) = fixture_of(10, "video-mpv-end-pause.mp4") else {
            return;
        };
        let vp = player();
        vp.load(&p, true, Duration::ZERO);
        let mut seen = Vec::new();
        wait_for(&vp, &mut seen, "Started", |e| {
            matches!(e, VideoEvent::Started(_)).then_some(())
        });
        let deadline = Instant::now() + Duration::from_secs(30);
        while vp.position() < Duration::from_millis(600) {
            assert!(Instant::now() < deadline, "no position 600 ms: {seen:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
        vp.pause();
        // Whichever comes first: an end before the pause fails at once.
        let first = wait_for(&vp, &mut seen, "Paused", |e| {
            matches!(e, VideoEvent::Paused(true) | VideoEvent::Ended { .. }).then(|| e.clone())
        });
        assert_eq!(first, VideoEvent::Paused(true));
    }

    /// The text of `field` in one object of mpv's JSON.
    fn json_string(object: &str, field: &str) -> Option<String> {
        let mut chars = object.split_once(&format!("\"{field}\":\""))?.1.chars();
        let mut out = String::new();
        loop {
            match chars.next()? {
                '"' => return Some(out),
                '\\' => out.push(chars.next()?),
                c => out.push(c),
            }
        }
    }

    #[test]
    fn every_default_level_key_is_bound() {
        let vp = player();
        let json = vp.mpv().get_property::<String>("input-bindings").unwrap();
        let bindings: Vec<(String, String)> = json
            .split("},{")
            .filter_map(|o| Some((json_string(o, "key")?, json_string(o, "cmd")?)))
            .collect();
        let level: Vec<&str> = bindings
            .iter()
            .filter(|(_, cmd)| ["speed", "volume", "mute"].iter().any(|w| cmd.contains(w)))
            .map(|(key, _)| key.as_str())
            .collect();
        assert!(level.len() >= 10, "{level:?}");
        for key in level {
            assert!(WINDOW_KEYS.iter().any(|(k, _)| *k == key), "{key} unbound");
        }
        for (key, _) in WINDOW_KEYS.iter().filter(|(_, a)| a.is_none()) {
            assert!(
                bindings.iter().any(|(k, c)| k == key && c == "ignore"),
                "{key} not ignored"
            );
        }
    }

    #[test]
    fn show_text_is_accepted() {
        assert_eq!(player().osd("Volume: 52%"), Ok(()));
    }

    #[test]
    fn foreign_level_changes_are_undone() {
        let vp = player();
        vp.set_speed(1.25, true);
        vp.set_volume(0.5, 1.0);
        for (command, args) in [
            ("set", ["speed", "4"].as_slice()),
            ("add", &["volume", "20"]),
            ("cycle", &["mute"]),
        ] {
            vp.mpv().command(command, args).expect(command);
        }
        let want = mpv_sleep_volume(0.5, 1.0);
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let speed = vp.mpv().get_property::<f64>("speed").unwrap();
            let volume = vp.mpv().get_property::<f64>("volume").unwrap();
            let mute = vp.mpv().get_property::<bool>("mute").unwrap();
            if speed == 1.25 && (volume - want).abs() < 0.01 && !mute {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "speed {speed}, volume {volume} (want {want}), mute {mute}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        // The player's own change stays.
        vp.set_speed(0.75, true);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(vp.mpv().get_property::<f64>("speed"), Ok(0.75));
    }

    /// mpv keeps the speed and the pitch flag across a load; later changes apply live.
    #[test]
    fn speed_survives_load() {
        let Some(p) = fixture("video-mpv-speed.mp4") else {
            return;
        };
        let vp = player();
        vp.set_speed(1.5, false);
        vp.load(&p, false, Duration::ZERO);
        let mut seen = Vec::new();
        wait_for(&vp, &mut seen, "Started", |e| {
            matches!(e, VideoEvent::Started(_)).then_some(())
        });
        assert_eq!(vp.mpv().get_property::<f64>("speed"), Ok(1.5));
        assert_eq!(
            vp.mpv().get_property::<bool>("audio-pitch-correction"),
            Ok(false)
        );
        vp.set_speed(0.75, true);
        assert_eq!(vp.mpv().get_property::<f64>("speed"), Ok(0.75));
        assert_eq!(
            vp.mpv().get_property::<bool>("audio-pitch-correction"),
            Ok(true)
        );
    }

    fn filters(vp: &VideoPlayer) -> String {
        vp.mpv().get_property::<String>("af").unwrap()
    }

    #[test]
    fn missing_tempo_filter_changes_nothing() {
        let Some(p) = fixture("video-mpv-nofilter.mp4") else {
            return;
        };
        let vp = player();
        vp.load(&p, true, Duration::ZERO);
        let mut seen = Vec::new();
        wait_for(&vp, &mut seen, "Started", |e| {
            matches!(e, VideoEvent::Started(_)).then_some(())
        });
        tempo_filter(vp.mpv(), true, "nosuch");
        assert_eq!(filters(&vp), "");
        assert_eq!(
            vp.mpv().get_property::<bool>("audio-pitch-correction"),
            Ok(true)
        );
        wait_for(&vp, &mut seen, "Ended", |e| {
            (e == &VideoEvent::Ended {
                path: p.clone(),
                error: None,
            })
                .then_some(())
        });
    }

    #[test]
    fn tempo_filter_follows_speed_and_mode() {
        let probe = player();
        if let Err(e) = probe.mpv().command("af", &["add", TEMPO_FILTER]) {
            eprintln!("skipped: libmpv has no {TEMPO_FILTER}: {}", error_text(&e));
            return;
        }
        drop(probe);
        let Some(p) = fixture("video-mpv-tempo.mp4") else {
            return;
        };
        for other in [None, Some("lavfi=[volume=1]")] {
            let vp = player();
            if let Some(f) = other {
                vp.mpv().command("af", &["add", f]).expect("af add");
            }
            let check = |step: &str, on: bool| {
                let af = filters(&vp);
                let want = usize::from(on);
                assert_eq!(af.matches(TEMPO_FILTER).count(), want, "{step}: {af}");
                assert_eq!(af.matches(TEMPO_LABEL).count(), want, "{step}: {af}");
                assert_eq!(af.contains("volume=1"), other.is_some(), "{step}: {af}");
            };
            vp.set_speed(0.7, true);
            check("0.7 tempo", true);
            vp.set_speed(0.75, true);
            check("0.75 tempo", true);
            vp.load(&p, true, Duration::ZERO);
            let mut seen = Vec::new();
            wait_for(&vp, &mut seen, "Duration", |e| {
                matches!(e, VideoEvent::Duration(_)).then_some(())
            });
            check("after a load", true);
            vp.set_speed(0.7, false);
            check("0.7 varispeed", false);
            vp.set_speed(0.7, true);
            check("0.7 tempo again", true);
            vp.set_speed(1.0, true);
            check("1.0 tempo", false);
        }
    }
}
