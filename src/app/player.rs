//! The two players behind one interface. An adapter borrows what it drives and is built per
//! call by `App::player`.

use super::transport::Backend;
use super::*;
use crate::audio::{Command, LoadToken, SpeedMode};
use crate::library::ReplayGain;

/// How long mpv has to open a video before playback stops.
const VIDEO_OPEN_DEADLINE: Duration = Duration::from_secs(10);

/// How long mpv has to begin a video before one that holds an earlier file is replaced.
const VIDEO_RESTART: Duration = Duration::from_secs(1);

const VIDEO_NO_ANSWER: &str = "no answer, its disk or network mount may be down";

/// What the engine keeps internally for a track, kept here for one played by mpv.
pub(super) struct VideoCur {
    pub(super) path: PathBuf,
    /// For a reload after stop or end.
    pub(super) gain: ReplayGain,
    /// mpv holds the file (false after `t_stop`, `Ended`, `WindowClosed`).
    pub(super) loaded: bool,
    /// The last load asked to play (decides skip on a load error).
    pub(super) play: bool,
    /// State to enter on `Started`: Playing, Stopped (load paused) or Paused (resume).
    pub(super) initial: PlayerState,
    /// Length in ms that `fill_length` gave to rows during this load.
    pub(super) filled_ms: Option<u64>,
    /// When the file was given to mpv.
    pub(super) since: Instant,
    /// The position it was asked to start at.
    pub(super) at: Duration,
    /// mpv sent `Started` or `Ended`, or its window closed.
    pub(super) answered: bool,
}

/// What is left for the app to do after `Player::play`.
pub(super) enum Play {
    Done,
    /// The player no longer holds the track: load it again, with routing.
    Reload {
        path: PathBuf,
        gain: ReplayGain,
    },
}

pub(super) trait Player {
    /// Load a track, playing it at once when `play` is set.
    fn load(&mut self, path: PathBuf, play: bool, gain: ReplayGain, token: LoadToken);
    /// Load a track at position `at`, paused unless `play` is set.
    fn resume(
        &mut self,
        path: PathBuf,
        at: Duration,
        gain: ReplayGain,
        play: bool,
        token: LoadToken,
    );
    fn play(&mut self, state: PlayerState) -> Play;
    fn pause(&mut self, state: PlayerState);
    /// Returns a state the app enters at once.
    fn stop(&mut self) -> Option<PlayerState>;
    fn seek(&mut self, to: Duration);
    fn seek_rel(&mut self, ms: i64);
    /// `speed` changed.
    fn set_speed(&mut self, speed: f32, mode: SpeedMode);
    /// `mode` changed.
    fn set_speed_mode(&mut self, speed: f32, mode: SpeedMode);
    /// `volume` changed.
    fn set_volume(&mut self, volume: f32, sleep_gain: f32);
    /// `sleep_gain` changed.
    fn set_sleep_gain(&mut self, volume: f32, sleep_gain: f32);
}

/// The engine thread holds the transport rules; this only sends.
pub(super) struct EnginePlayer<'a>(pub &'a AudioHandle);

impl Player for EnginePlayer<'_> {
    fn load(&mut self, path: PathBuf, play: bool, gain: ReplayGain, token: LoadToken) {
        self.0.send(Command::Load {
            path,
            play,
            gain,
            token,
        });
    }

    fn resume(
        &mut self,
        path: PathBuf,
        at: Duration,
        gain: ReplayGain,
        play: bool,
        token: LoadToken,
    ) {
        self.0.send(Command::Resume {
            path,
            at,
            gain,
            token,
        });
        if play {
            self.0.send(Command::Play);
        }
    }

    fn play(&mut self, _state: PlayerState) -> Play {
        self.0.send(Command::Play);
        Play::Done
    }

    fn pause(&mut self, _state: PlayerState) {
        self.0.send(Command::Pause);
    }

    fn stop(&mut self) -> Option<PlayerState> {
        // The engine's `StateChanged` sets the state.
        self.0.send(Command::Stop);
        None
    }

    fn seek(&mut self, to: Duration) {
        self.0.send(Command::Seek(to));
    }

    fn seek_rel(&mut self, ms: i64) {
        self.0.send(Command::SeekRelMs(ms));
    }

    fn set_speed(&mut self, speed: f32, _mode: SpeedMode) {
        self.0.set_speed(speed);
    }

    fn set_speed_mode(&mut self, _speed: f32, mode: SpeedMode) {
        self.0.set_speed_mode(mode);
    }

    fn set_volume(&mut self, volume: f32, _sleep_gain: f32) {
        self.0.set_volume(volume);
    }

    fn set_sleep_gain(&mut self, _volume: f32, sleep_gain: f32) {
        self.0.set_sleep_gain(sleep_gain);
    }
}

/// mpv plus the app's record of its track. Without a `port` the calls are dropped, but the
/// record is still kept.
pub(super) struct MpvPlayer<'a> {
    pub port: Option<&'a dyn MpvPort>,
    pub cur: &'a mut Option<VideoCur>,
    /// Applied before each load.
    pub speed: f32,
    pub tempo: bool,
}

impl MpvPlayer<'_> {
    pub(super) fn open(
        &mut self,
        path: PathBuf,
        play: bool,
        at: Duration,
        gain: ReplayGain,
        initial: PlayerState,
    ) {
        if let Some(v) = self.port {
            v.set_speed(self.speed, self.tempo);
            v.load(&path, play, at);
        }
        *self.cur = Some(VideoCur {
            path,
            gain,
            loaded: true,
            play,
            initial,
            filled_ms: None,
            since: Instant::now(),
            at,
            answered: false,
        });
    }

    /// Keeps what Play or Pause asks for while mpv has not opened the file: for its start
    /// and for a restart. `false` once there is nothing to open.
    fn set_opening(&mut self, play: bool) -> bool {
        let Some(c) = self.cur.as_mut().filter(|c| c.loaded && !c.answered) else {
            return false;
        };
        c.play = play;
        c.initial = if play {
            PlayerState::Playing
        } else {
            PlayerState::Paused
        };
        true
    }

    fn loaded_port(&self) -> Option<&dyn MpvPort> {
        self.port
            .filter(|_| self.cur.as_ref().is_some_and(|c| c.loaded))
    }
}

impl Player for MpvPlayer<'_> {
    fn load(&mut self, path: PathBuf, play: bool, gain: ReplayGain, _token: LoadToken) {
        let initial = if play {
            PlayerState::Playing
        } else {
            PlayerState::Stopped
        };
        self.open(path, play, Duration::ZERO, gain, initial);
    }

    fn resume(
        &mut self,
        path: PathBuf,
        at: Duration,
        gain: ReplayGain,
        play: bool,
        _token: LoadToken,
    ) {
        let initial = if play {
            PlayerState::Playing
        } else {
            PlayerState::Paused
        };
        self.open(path, play, at, gain, initial);
    }

    fn play(&mut self, state: PlayerState) -> Play {
        // `state` may still be the previous track's, so mpv is told whatever it is.
        if self.set_opening(true) {
            if let Some(v) = self.port {
                v.play();
            }
            return Play::Done;
        }
        let Some(cur) = self.cur.as_ref() else {
            return Play::Done;
        };
        match state {
            PlayerState::Playing => {
                if let Some(v) = self.port {
                    v.seek(Duration::ZERO);
                }
            }
            PlayerState::Stopped if !cur.loaded => {
                return Play::Reload {
                    path: cur.path.clone(),
                    gain: cur.gain,
                };
            }
            PlayerState::Paused | PlayerState::Stopped => {
                if let Some(v) = self.port {
                    v.play();
                }
            }
        }
        Play::Done
    }

    fn pause(&mut self, state: PlayerState) {
        if (self.set_opening(false) || state == PlayerState::Playing)
            && let Some(v) = self.port
        {
            v.pause();
        }
    }

    fn stop(&mut self) -> Option<PlayerState> {
        self.cur.as_mut()?.loaded = false;
        if let Some(v) = self.port {
            v.stop();
        }
        // mpv sends no event for a stop.
        Some(PlayerState::Stopped)
    }

    fn seek(&mut self, to: Duration) {
        if let Some(v) = self.loaded_port() {
            v.seek(to);
        }
    }

    fn seek_rel(&mut self, ms: i64) {
        if let Some(v) = self.loaded_port() {
            v.seek_rel(ms);
        }
    }

    fn set_speed(&mut self, speed: f32, mode: SpeedMode) {
        if let Some(v) = self.port {
            v.set_speed(speed, mode == SpeedMode::Tempo);
        }
    }

    fn set_speed_mode(&mut self, speed: f32, mode: SpeedMode) {
        self.set_speed(speed, mode);
    }

    fn set_volume(&mut self, volume: f32, sleep_gain: f32) {
        if let Some(v) = self.port {
            v.set_volume(volume, sleep_gain);
        }
    }

    fn set_sleep_gain(&mut self, volume: f32, sleep_gain: f32) {
        self.set_volume(volume, sleep_gain);
    }
}

impl App {
    /// Gives up on a video that mpv has not opened in time, and gives a new mpv to one that
    /// mpv has not begun because of an earlier file.
    pub(super) fn tick_video_open(&mut self, now: Instant) {
        // A parked pick is newer than the video that is opening.
        if self.backend != Backend::Video || self.pick_parked() {
            return;
        }
        let Some(cur) = self.video_cur.as_mut().filter(|c| c.loaded && !c.answered) else {
            return;
        };
        let age = now.saturating_duration_since(cur.since);
        let held_up = self.video.as_ref().is_some_and(|v| v.held_up());
        if age >= VIDEO_OPEN_DEADLINE {
            self.give_up_video();
        } else if held_up && age >= VIDEO_RESTART {
            self.restart_video();
        } else {
            let limit = if held_up {
                VIDEO_RESTART
            } else {
                VIDEO_OPEN_DEADLINE
            };
            self.ctx.request_repaint_after(limit - age);
        }
    }

    /// Loads the video again into a new mpv: an earlier file keeps the old one from it.
    fn restart_video(&mut self) {
        // Bounded: `VideoPlayer` closes its core through `Closer`.
        self.video = None;
        let Some(cur) = &mut self.video_cur else {
            return;
        };
        // The dropped mpv owes no answer.
        cur.answered = true;
        let (path, play, at) = (cur.path.clone(), cur.play, cur.at);
        let (gain, initial) = (cur.gain, cur.initial);
        // After the drop: the core just closed may be the one that fills the limit.
        if self.video_is_full() {
            self.refuse_video(&path);
            return;
        }
        if !self.ensure_video() {
            self.give_up_video();
            return;
        }
        self.mpv_player().open(path, play, at, gain, initial);
        self.ctx.request_repaint_after(VIDEO_OPEN_DEADLINE);
    }

    /// Stops at the video mpv did not open: no skip, picking it again retries.
    fn give_up_video(&mut self) {
        let Some(cur) = &mut self.video_cur else {
            return;
        };
        cur.answered = true;
        cur.loaded = false;
        let path = cur.path.clone();
        self.video = None;
        self.set_state(PlayerState::Stopped);
        self.on_load_failed(&path, VIDEO_NO_ANSWER.into(), false);
    }
}

#[cfg(test)]
mod tests {
    use super::transport::Backend;
    use super::*;
    use crate::video::MpvCall;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    fn sent(ports: &crate::app::TestPorts) -> Vec<Command> {
        ports.commands.try_iter().collect()
    }

    /// An app whose mpv was opened by loading a video.
    fn mpv_app() -> (App, crate::app::TestPorts) {
        let (mut app, ports) = App::for_test(Config::default(), None);
        let v = PathBuf::from("/m/v.mkv");
        app.video_probe.insert(v.clone(), true);
        app.t_load(v, true, ReplayGain::default());
        (app, ports)
    }

    #[test]
    fn engine_adapter_commands() {
        let (app, ports) = App::for_test(Config::default(), None);
        let mut p = EnginePlayer(&app.audio);
        let a = PathBuf::from("/m/a.mp3");
        let gain = ReplayGain {
            track_gain_db: Some(-6.5),
            track_peak: Some(0.9),
            album_gain_db: Some(-4.0),
            album_peak: Some(0.8),
        };
        let at = Duration::from_secs(7);

        p.load(a.clone(), true, gain, 3);
        let got = sent(&ports);
        assert!(
            matches!(
                &got[..],
                [Command::Load { path, play: true, gain: g, token: 3 }]
                    if *path == a && *g == gain
            ),
            "{got:?}"
        );
        p.resume(a.clone(), at, gain, true, 4);
        let got = sent(&ports);
        assert!(
            matches!(
                &got[..],
                [Command::Resume { path, at: t, gain: g, token: 4 }, Command::Play]
                    if *path == a && *t == at && *g == gain
            ),
            "{got:?}"
        );
        p.resume(a.clone(), at, gain, false, 5);
        let got = sent(&ports);
        assert!(
            matches!(
                &got[..],
                [Command::Resume { path, at: t, gain: g, token: 5 }]
                    if *path == a && *t == at && *g == gain
            ),
            "{got:?}"
        );

        assert!(matches!(p.play(PlayerState::Stopped), Play::Done));
        let got = sent(&ports);
        assert!(matches!(got[..], [Command::Play]), "{got:?}");
        for state in [
            PlayerState::Playing,
            PlayerState::Paused,
            PlayerState::Stopped,
        ] {
            p.pause(state);
            let got = sent(&ports);
            assert!(matches!(got[..], [Command::Pause]), "{got:?}");
        }
        assert_eq!(p.stop(), None);
        let got = sent(&ports);
        assert!(matches!(got[..], [Command::Stop]), "{got:?}");
        p.seek(at);
        let got = sent(&ports);
        assert!(matches!(got[..], [Command::Seek(t)] if t == at), "{got:?}");
        p.seek_rel(-500);
        let got = sent(&ports);
        assert!(matches!(got[..], [Command::SeekRelMs(-500)]), "{got:?}");

        p.set_speed(1.5, SpeedMode::Tempo);
        let got = sent(&ports);
        assert!(
            matches!(got[..], [Command::SetSpeed(s)] if s == 1.5),
            "{got:?}"
        );
        p.set_speed_mode(1.5, SpeedMode::Tempo);
        let got = sent(&ports);
        assert!(
            matches!(got[..], [Command::SetSpeedMode(SpeedMode::Tempo)]),
            "{got:?}"
        );
        p.set_volume(0.5, 0.25);
        assert_eq!(ports.shared.volume.load(), 0.5);
        assert_eq!(ports.shared.sleep_gain.load(), 1.0);
        p.set_sleep_gain(0.75, 0.25);
        assert_eq!(ports.shared.volume.load(), 0.5);
        assert_eq!(ports.shared.sleep_gain.load(), 0.25);
        assert!(sent(&ports).is_empty());
    }

    #[test]
    fn mpv_adapter_calls() {
        let (app, ports) = mpv_app();
        assert_eq!(
            ports.video.take_calls(),
            [
                MpvCall::SetVolume {
                    volume: app.cfg.volume,
                    sleep_gain: 1.0,
                },
                MpvCall::SetDevice(app.cfg.output_device.clone()),
                MpvCall::SetSpeed {
                    speed: app.cfg.speed,
                    pitch_correction: app.cfg.speed_mode == SpeedMode::Tempo,
                },
                MpvCall::Load {
                    path: "/m/v.mkv".into(),
                    play: true,
                    start: Duration::ZERO,
                },
            ]
        );
        let got = sent(&ports);
        assert!(
            matches!(got[..], [Command::Stop, Command::PrefetchNext(None)]),
            "{got:?}"
        );
    }

    #[test]
    fn speed_and_volume_reach_both() {
        let (mut app, ports) = mpv_app();
        // mpv gets these whenever it is open, whichever backend owns the track.
        app.backend = Backend::Engine;
        sent(&ports);
        ports.video.take_calls();

        app.speed_action(Action::SpeedDelta(1));
        let got = sent(&ports);
        assert!(matches!(got[..], [Command::SetSpeed(_)]), "{got:?}");
        let tempo = app.cfg.speed_mode == SpeedMode::Tempo;
        assert_eq!(
            ports.video.take_calls(),
            [MpvCall::SetSpeed {
                speed: app.cfg.speed,
                pitch_correction: tempo,
            }]
        );

        let other = if tempo {
            SpeedMode::Varispeed
        } else {
            SpeedMode::Tempo
        };
        app.set_speed_mode(other);
        let got = sent(&ports);
        assert!(
            matches!(got[..], [Command::SetSpeedMode(m)] if m == other),
            "{got:?}"
        );
        assert_eq!(
            ports.video.take_calls(),
            [MpvCall::SetSpeed {
                speed: app.cfg.speed,
                pitch_correction: other == SpeedMode::Tempo,
            }]
        );

        app.set_volume(0.5);
        assert_eq!(
            ports.video.take_calls(),
            [MpvCall::SetVolume {
                volume: 0.5,
                sleep_gain: app.sleep_gain,
            }]
        );
        assert_eq!(ports.shared.volume.load(), 0.5);
    }

    /// What either backend is told, in the order it happens.
    #[derive(Debug)]
    enum Step {
        Engine(Command),
        Mpv(MpvCall),
        MpvClosed,
    }

    #[test]
    fn handover_order() {
        let (mut app, ports) = App::for_test(Config::default(), None);
        let (video, audio) = (PathBuf::from("/m/v.mkv"), PathBuf::from("/m/a.mp3"));
        app.video_probe.insert(video.clone(), true);
        app.video_probe.insert(audio.clone(), false);
        let log = Arc::new(Mutex::new(Vec::new()));
        let (steps, commands) = (log.clone(), ports.commands.clone());
        // Commands queued before an mpv call were sent before it.
        ports.video.observe(move |call| {
            let mut steps = steps.lock().unwrap();
            steps.extend(commands.try_iter().map(Step::Engine));
            steps.push(call.map_or(Step::MpvClosed, |c| Step::Mpv(c.clone())));
        });
        let take = || {
            let mut steps = std::mem::take(&mut *log.lock().unwrap());
            steps.extend(ports.commands.try_iter().map(Step::Engine));
            steps
        };
        take();

        for resume in [false, true] {
            let (gain, at) = (ReplayGain::default(), Duration::from_secs(7));
            if resume {
                app.t_resume(video.clone(), at, gain);
            } else {
                app.t_load(video.clone(), true, gain);
            }
            let got = take();
            // Opening the player configures it before the hand-over.
            assert!(
                matches!(
                    got[..],
                    [
                        Step::Mpv(MpvCall::SetVolume { .. }),
                        Step::Mpv(MpvCall::SetDevice(_)),
                        Step::Engine(Command::Stop),
                        Step::Engine(Command::PrefetchNext(None)),
                        Step::Mpv(MpvCall::SetSpeed { .. }),
                        Step::Mpv(MpvCall::Load { .. }),
                    ]
                ),
                "to mpv, resume {resume}: {got:?}"
            );

            if resume {
                app.t_resume(audio.clone(), at, gain);
            } else {
                app.t_load(audio.clone(), true, gain);
            }
            let got = take();
            let ok = match got[..] {
                [Step::MpvClosed, Step::Engine(Command::Load { .. })] => !resume,
                [Step::MpvClosed, Step::Engine(Command::Resume { .. })] => resume,
                _ => false,
            };
            assert!(ok, "to the engine, resume {resume}: {got:?}");
        }
    }

    const KEY_PATH: &str = "/nonexistent/khz-key/a.mkv";

    /// One key press with what each backend is told, what it answers and the state after.
    struct Row {
        name: &'static str,
        press: fn(&mut App),
        engine_sent: fn(&[Command]) -> bool,
        engine_reply: Option<PlayerState>,
        mpv_sent: Vec<MpvCall>,
        mpv_reply: Option<VideoEvent>,
        state: PlayerState,
    }

    fn mpv_load(play: bool, secs: u64) -> MpvCall {
        MpvCall::Load {
            path: KEY_PATH.into(),
            play,
            start: Duration::from_secs(secs),
        }
    }

    fn winamp_rows(cfg: &Config) -> Vec<Row> {
        use PlayerState::{Paused, Playing, Stopped};
        let speed = MpvCall::SetSpeed {
            speed: cfg.speed,
            pitch_correction: cfg.speed_mode == SpeedMode::Tempo,
        };
        // What a new player gets first, then the load.
        let opened = vec![
            MpvCall::SetVolume {
                volume: cfg.volume,
                sleep_gain: 1.0,
            },
            MpvCall::SetDevice(None),
            speed.clone(),
            mpv_load(true, 0),
        ];
        let started = || Some(VideoEvent::Started(KEY_PATH.into()));
        let play: fn(&mut App) = |app| app.t_play();
        let pause: fn(&mut App) = |app| app.t_pause();
        let engine_play: fn(&[Command]) -> bool = |c| matches!(c, [Command::Play]);
        let engine_pause: fn(&[Command]) -> bool = |c| matches!(c, [Command::Pause]);
        vec![
            Row {
                name: "t_load",
                press: |app| app.t_load(KEY_PATH.into(), true, ReplayGain::default()),
                engine_sent: |c| matches!(c, [Command::Load { play: true, .. }]),
                engine_reply: Some(Playing),
                mpv_sent: opened.clone(),
                mpv_reply: started(),
                state: Playing,
            },
            Row {
                name: "t_play while Playing",
                press: play,
                engine_sent: engine_play,
                engine_reply: None,
                mpv_sent: vec![MpvCall::Seek(Duration::ZERO)],
                mpv_reply: Some(VideoEvent::Seeked(Duration::ZERO)),
                state: Playing,
            },
            Row {
                name: "t_pause",
                press: pause,
                engine_sent: engine_pause,
                engine_reply: Some(Paused),
                mpv_sent: vec![MpvCall::Pause],
                mpv_reply: Some(VideoEvent::Paused(true)),
                state: Paused,
            },
            Row {
                name: "t_pause while Paused",
                press: pause,
                engine_sent: engine_pause,
                engine_reply: None,
                mpv_sent: vec![],
                mpv_reply: None,
                state: Paused,
            },
            Row {
                name: "t_play while Paused",
                press: play,
                engine_sent: engine_play,
                engine_reply: Some(Playing),
                mpv_sent: vec![MpvCall::Play],
                mpv_reply: Some(VideoEvent::Paused(false)),
                state: Playing,
            },
            Row {
                name: "t_seek",
                press: |app| app.t_seek(Duration::from_secs(3)),
                engine_sent: |c| matches!(c, [Command::Seek(t)] if *t == Duration::from_secs(3)),
                engine_reply: None,
                mpv_sent: vec![MpvCall::Seek(Duration::from_secs(3))],
                mpv_reply: None,
                state: Playing,
            },
            Row {
                name: "t_stop",
                press: |app| app.t_stop(),
                engine_sent: |c| matches!(c, [Command::Stop]),
                engine_reply: Some(Stopped),
                mpv_sent: vec![MpvCall::Stop],
                mpv_reply: None,
                state: Stopped,
            },
            Row {
                name: "t_seek while Stopped",
                press: |app| app.t_seek(Duration::from_secs(1)),
                engine_sent: |c| matches!(c, [Command::Seek(t)] if *t == Duration::from_secs(1)),
                engine_reply: None,
                mpv_sent: vec![],
                mpv_reply: None,
                state: Stopped,
            },
            Row {
                name: "t_play while Stopped",
                press: play,
                engine_sent: engine_play,
                engine_reply: Some(Playing),
                // Stop closed the window, so this is a new player.
                mpv_sent: opened,
                mpv_reply: started(),
                state: Playing,
            },
            Row {
                name: "t_resume",
                press: |app| {
                    app.t_resume(
                        KEY_PATH.into(),
                        Duration::from_secs(7),
                        ReplayGain::default(),
                    )
                },
                engine_sent: |c| matches!(c, [Command::Resume { at, .. }] if *at == Duration::from_secs(7)),
                engine_reply: Some(Paused),
                mpv_sent: vec![speed, mpv_load(false, 7)],
                mpv_reply: started(),
                state: Paused,
            },
        ]
    }

    #[test]
    fn winamp_rules_on_both_players() {
        for backend in [Backend::Engine, Backend::Video] {
            let video = backend == Backend::Video;
            let (mut app, ports) = App::for_test(Config::default(), None);
            app.video_probe.insert(KEY_PATH.into(), video);
            let (tx, rx) = crossbeam_channel::unbounded();
            app.audio.events = rx;
            sent(&ports);
            ports.video.take_calls();
            while ports.mpris.try_recv().is_ok() {}

            for (i, row) in winamp_rows(&app.cfg).into_iter().enumerate() {
                let at = format!(
                    "row `{}` on {}",
                    row.name,
                    if video { "mpv" } else { "engine" }
                );
                let before = app.state;
                (row.press)(&mut app);

                let got = sent(&ports);
                let engine_ok = match (video, i) {
                    (false, _) => (row.engine_sent)(&got),
                    // The hand-over silences the engine; after it the engine hears nothing.
                    (true, 0) => matches!(got[..], [Command::Stop, Command::PrefetchNext(None)]),
                    (true, _) => got.is_empty(),
                };
                assert!(engine_ok, "{at}: engine commands {got:?}");
                let want = if video { row.mpv_sent } else { vec![] };
                assert_eq!(ports.video.take_calls(), want, "{at}: mpv calls");

                if video {
                    // A started track drops the engine's successor; nothing else reaches it.
                    let started = matches!(row.mpv_reply, Some(VideoEvent::Started(_)));
                    if let Some(ev) = row.mpv_reply {
                        ports.video.emit(ev);
                        app.handle_video_events();
                    }
                    let got = sent(&ports);
                    let reply_ok = match got[..] {
                        [Command::PrefetchNext(None)] => started,
                        [] => !started,
                        _ => false,
                    };
                    assert!(reply_ok, "{at}: engine commands on the reply {got:?}");
                } else {
                    // Only the engine's reply changes the state.
                    assert_eq!(app.state, before, "{at}: state before the reply");
                    if let Some(state) = row.engine_reply {
                        tx.send(Event::StateChanged(state)).unwrap();
                        app.handle_audio_events();
                        let got = sent(&ports);
                        assert!(got.is_empty(), "{at}: engine commands on the reply {got:?}");
                    }
                }
                assert_eq!(app.state, row.state, "{at}: state");
            }
            assert_eq!(app.backend, backend);
        }
    }

    fn video_file(name: &str) -> PathBuf {
        PathBuf::from("/nonexistent/khz-open").join(name)
    }

    /// An app whose playing list holds the probed videos `names`, with repeat all.
    fn open_app(names: &[&str]) -> (App, crate::app::TestPorts) {
        let cfg = Config {
            repeat: crate::playlist::Repeat::All,
            ..Config::default()
        };
        let (mut app, ports) = App::for_test(cfg, None);
        let mut list = Playlist::new("A");
        list.add(names.iter().map(|n| Track::from_path(video_file(n))));
        for n in names {
            app.video_probe.insert(video_file(n), true);
        }
        app.playlists = vec![list];
        app.active = 0;
        app.playing_list = 0;
        (app, ports)
    }

    fn since(app: &App) -> Instant {
        app.video_cur.as_ref().expect("a video").since
    }

    fn tick(app: &mut App, from: Instant, ms: u64) {
        app.tick_video_open(from + Duration::from_millis(ms));
    }

    fn loads(ports: &crate::app::TestPorts) -> Vec<MpvCall> {
        let mut calls = ports.video.take_calls();
        calls.retain(|c| matches!(c, MpvCall::Load { .. }));
        calls
    }

    fn toasts(app: &App) -> Vec<&str> {
        app.ui.toasts.iter().map(|t| t.0.as_str()).collect()
    }

    /// How many of the app's ports were dropped.
    fn closed_ports(ports: &crate::app::TestPorts) -> Arc<AtomicUsize> {
        let closed = Arc::new(AtomicUsize::new(0));
        let count = closed.clone();
        ports.video.observe(move |call| {
            if call.is_none() {
                count.fetch_add(1, Ordering::Relaxed);
            }
        });
        closed
    }

    #[test]
    fn a_video_that_does_not_open_stops() {
        const MSG: &str = "0.mkv: no answer, its disk or network mount may be down";
        let pick: fn(&mut App) = |app| app.play_index(0, 0);
        let resume: fn(&mut App) = |app| {
            app.playlists[0].set_current(0);
            let at = Duration::from_secs(7);
            app.t_resume(video_file("0.mkv"), at, ReplayGain::default());
        };
        for (row, start) in [("pick", pick), ("resume", resume)] {
            let (mut app, ports) = open_app(&["0.mkv", "1.mkv", "2.mkv"]);
            let closed = closed_ports(&ports);
            start(&mut app);
            assert_eq!(loads(&ports).len(), 1, "{row}");
            sent(&ports);
            let from = since(&app);
            app.tick_opening(from + Duration::from_secs(1));
            assert!(app.opening_track().is_some(), "{row}");

            tick(&mut app, from, 9_900);
            assert!(toasts(&app).is_empty(), "{row}: {:?}", toasts(&app));
            assert_eq!(closed.load(Ordering::Relaxed), 0, "{row}");

            tick(&mut app, from, 10_000);
            assert_eq!(toasts(&app), [MSG], "{row}");
            assert_eq!(app.state, PlayerState::Stopped, "{row}");
            assert_eq!(closed.load(Ordering::Relaxed), 1, "{row}");
            assert!(app.failed.contains(&video_file("0.mkv")), "{row}");
            assert!(app.opening_track().is_none(), "{row}");
            assert_eq!(loads(&ports), [], "{row}");
            let got = sent(&ports);
            assert!(got.is_empty(), "{row}: {got:?}");

            ports.video.emit(VideoEvent::Started(video_file("0.mkv")));
            app.handle_video_events();
            app.apply_video_events(vec![VideoEvent::Started(video_file("0.mkv"))]);
            assert_eq!(app.state, PlayerState::Stopped, "{row}");
            assert!(app.now.is_none(), "{row}");

            app.play_index(0, 0);
            assert_eq!(loads(&ports).len(), 1, "{row}");
            assert!(app.video.is_some(), "{row}");
        }

        let started: fn(&mut App, &crate::app::TestPorts) = |app, ports| {
            ports.video.emit(VideoEvent::Started(video_file("0.mkv")));
            app.handle_video_events();
        };
        let ended: fn(&mut App, &crate::app::TestPorts) = |app, ports| {
            ports.video.emit(VideoEvent::Ended {
                path: video_file("0.mkv"),
                error: Some("bad".into()),
            });
            app.handle_video_events();
        };
        let closed: fn(&mut App, &crate::app::TestPorts) = |app, ports| {
            ports.video.emit(VideoEvent::WindowClosed);
            app.handle_video_events();
        };
        let stop: fn(&mut App, &crate::app::TestPorts) = |app, _| app.t_stop();
        for (row, answer) in [
            ("started", started),
            ("ended", ended),
            ("closed", closed),
            ("stop", stop),
        ] {
            let (mut app, ports) = open_app(&["0.mkv"]);
            // Paused, so that an error does not skip on to a new load.
            resume(&mut app);
            let from = since(&app);
            tick(&mut app, from, 9_000);
            answer(&mut app, &ports);
            tick(&mut app, from, 20_000);
            assert!(!toasts(&app).contains(&MSG), "{row}");
            if row == "stop" {
                started(&mut app, &ports);
                assert_eq!(app.state, PlayerState::Stopped);
                assert!(app.now.is_none());
            }
        }
    }

    /// An end or error queued between a frame's poll and a Stop belongs to nothing: no report
    /// and no next row.
    #[test]
    fn an_end_after_stop_is_ignored() {
        for error in [None, Some("bad".to_string())] {
            let (mut app, ports) = open_app(&["a.mkv", "b.mkv"]);
            app.play_index(0, 0);
            ports.video.emit(VideoEvent::Started(video_file("a.mkv")));
            app.handle_video_events();
            app.t_stop();
            ports.video.take_calls();
            ports.video.emit(VideoEvent::Ended {
                path: video_file("a.mkv"),
                error: error.clone(),
            });
            app.handle_video_events();
            assert_eq!(loads(&ports), [], "{error:?}");
            assert!(toasts(&app).is_empty(), "{error:?}: {:?}", toasts(&app));
            assert_eq!(app.playlists[0].current, Some(0), "{error:?}");
            assert_eq!(app.state, PlayerState::Stopped, "{error:?}");
        }
    }

    /// mpv keeps its window without a file, so the player is closed when nothing follows.
    #[test]
    fn the_window_closes_when_no_video_follows() {
        let end = |app: &mut App, ports: &crate::app::TestPorts, name: &str, started, error| {
            if started {
                ports.video.emit(VideoEvent::Started(video_file(name)));
            }
            ports.video.emit(VideoEvent::Ended {
                path: video_file(name),
                error,
            });
            app.handle_video_events();
        };

        let bad = || Some("bad".to_string());
        for (row, started, error) in [
            ("end", true, None),
            ("error while it plays", true, bad()),
            ("never opened", false, bad()),
        ] {
            let (mut app, ports) = open_app(&["a.mkv", "b.mkv"]);
            app.cfg.repeat = crate::playlist::Repeat::Off;
            let closed = closed_ports(&ports);
            app.play_index(0, 0);
            end(&mut app, &ports, "a.mkv", started, error.clone());
            assert_eq!(loads(&ports).len(), 2, "{row}");
            assert_eq!(closed.load(Ordering::SeqCst), 0, "{row}: between videos");
            end(&mut app, &ports, "b.mkv", started, error);
            assert_eq!(closed.load(Ordering::SeqCst), 1, "{row}: after the last");
            assert!(app.video.is_none(), "{row}");
            assert_eq!(app.state, PlayerState::Stopped, "{row}");
        }

        // The next row may be a video too: the window waits for its probe.
        let (mut app, ports) = open_app(&["a.mkv", "b.mkv"]);
        app.video_probe.remove(&video_file("b.mkv"));
        app.play_index(0, 0);
        end(&mut app, &ports, "a.mkv", true, None);
        assert!(app.pick_parked());
        assert!(app.video.is_some());
        app.t_stop();
        assert!(app.video.is_none());

        // Stop, then Play: the same video in a new window.
        let (mut app, ports) = open_app(&["a.mkv"]);
        app.play_index(0, 0);
        ports.video.emit(VideoEvent::Started(video_file("a.mkv")));
        app.handle_video_events();
        app.t_stop();
        assert!(app.video.is_none());
        assert_eq!(app.state, PlayerState::Stopped);
        ports.video.take_calls();
        app.t_play();
        assert_eq!(loads(&ports).len(), 1);
        ports.video.emit(VideoEvent::Started(video_file("a.mkv")));
        app.handle_video_events();
        assert_eq!(app.state, PlayerState::Playing);
    }

    /// An end of a video that mpv never opened is a failed load.
    #[test]
    fn a_video_that_ends_unopened_is_a_failed_load() {
        let (mut app, ports) = open_app(&["a.mkv", "b.mkv"]);
        app.cfg.repeat = crate::playlist::Repeat::One;
        app.play_index(0, 0);
        loads(&ports);
        ports.video.emit(VideoEvent::Ended {
            path: video_file("a.mkv"),
            error: None,
        });
        app.handle_video_events();
        assert_eq!(loads(&ports), []);
        assert_eq!(toasts(&app), ["a.mkv: The file cannot be played"]);
        assert!(app.failed.contains(&video_file("a.mkv")));
        assert_eq!(app.state, PlayerState::Stopped);

        app.play_index(0, 0);
        loads(&ports);
        ports.video.emit(VideoEvent::Started(video_file("a.mkv")));
        ports.video.emit(VideoEvent::Ended {
            path: video_file("a.mkv"),
            error: None,
        });
        app.handle_video_events();
        assert_eq!(loads(&ports).len(), 1, "an opened video repeats");
    }

    #[test]
    fn a_video_behind_a_stuck_one_gets_a_new_player() {
        let load = |play, start| MpvCall::Load {
            path: video_file("b.mkv"),
            play,
            start,
        };
        let resumed = Duration::from_secs(7);
        for (row, press, play) in [
            ("as picked", None, true),
            ("paused", Some(App::t_pause as fn(&mut App)), false),
            ("paused, played", None, true),
            ("resumed", None, true),
        ] {
            let (mut app, ports) = open_app(&["a.mkv", "b.mkv"]);
            let closed = closed_ports(&ports);
            app.play_index(0, 0);
            let start = if row == "resumed" {
                app.playlists[0].set_current(1);
                app.t_resume(video_file("b.mkv"), resumed, ReplayGain::default());
                app.t_play();
                resumed
            } else {
                app.play_index(0, 1);
                Duration::ZERO
            };
            ports.video.take_calls();
            let from = since(&app);
            app.tick_opening(from + Duration::from_millis(300));
            if let Some(press) = press {
                press(&mut app);
                assert_eq!(ports.video.take_calls(), [MpvCall::Pause], "{row}");
            }
            if row == "paused, played" {
                app.t_pause();
                app.t_play();
                assert_eq!(
                    ports.video.take_calls(),
                    [MpvCall::Pause, MpvCall::Play],
                    "{row}"
                );
            }
            tick(&mut app, from, 900);
            assert_eq!(closed.load(Ordering::Relaxed), 0, "{row}");
            assert_eq!(loads(&ports), [], "{row}");

            tick(&mut app, from, 1_000);
            assert_eq!(closed.load(Ordering::Relaxed), 1, "{row}");
            assert_eq!(loads(&ports), [load(play, start)], "{row}");
            let opening = app.opening_track().map(|t| t.path.clone());
            assert_eq!(opening, Some(video_file("b.mkv")), "{row}");

            let again = since(&app);
            tick(&mut app, again, 2_000);
            assert_eq!(closed.load(Ordering::Relaxed), 1, "{row}");
            assert_eq!(loads(&ports), [], "{row}");

            ports.video.emit(VideoEvent::Started(video_file("b.mkv")));
            app.handle_video_events();
            let want = if play {
                PlayerState::Playing
            } else {
                PlayerState::Paused
            };
            assert_eq!(app.state, want, "{row}");
        }

        // mpv still holds the first video, open or not. Until it begins the second one, the
        // first may be what keeps it: its mount can die while it plays.
        for (a_open, b_begun) in [(true, false), (true, true), (false, true)] {
            let row = format!("a open: {a_open}, b begun: {b_begun}");
            let (mut app, ports) = open_app(&["a.mkv", "b.mkv"]);
            let closed = closed_ports(&ports);
            app.play_index(0, 0);
            if a_open {
                ports.video.emit(VideoEvent::Started(video_file("a.mkv")));
                app.handle_video_events();
            }
            app.play_index(0, 1);
            if b_begun {
                ports.video.begin();
            }
            ports.video.take_calls();
            let from = since(&app);
            tick(&mut app, from, 1_000);
            if !b_begun {
                assert_eq!(closed.load(Ordering::Relaxed), 1, "{row}");
                assert_eq!(loads(&ports), [load(true, Duration::ZERO)], "{row}");
                continue;
            }
            // Slow, but mpv has begun it: only the deadline applies.
            tick(&mut app, from, 9_900);
            assert_eq!(closed.load(Ordering::Relaxed), 0, "{row}");
            assert_eq!(loads(&ports), [], "{row}");
            assert!(toasts(&app).is_empty(), "{row}: {:?}", toasts(&app));
            tick(&mut app, from, 10_000);
            assert_eq!(
                toasts(&app),
                ["b.mkv: no answer, its disk or network mount may be down"],
                "{row}"
            );
        }

        // A pick that waits for its probe: the old video is neither restarted nor reported.
        let (mut app, ports) = open_app(&["a.mkv", "b.mkv"]);
        let closed = closed_ports(&ports);
        app.play_index(0, 0);
        app.play_index(0, 1);
        app.video_probe.remove(&video_file("a.mkv"));
        app.play_index(0, 0);
        assert!(app.pick_parked());
        let from = since(&app);
        tick(&mut app, from, 1_000);
        tick(&mut app, from, 10_000);
        assert_eq!(closed.load(Ordering::Relaxed), 0);
        assert!(toasts(&app).is_empty(), "{:?}", toasts(&app));
    }

    #[test]
    fn a_restart_counts_the_core_it_drops() {
        const MSG: &str = "b.mkv: not opened, 4 videos still wait for a disk or network mount \
                           that does not answer";
        for stuck in [2, 3] {
            let (mut app, ports) = open_app(&["a.mkv", "b.mkv"]);
            app.closer.wait = Duration::from_millis(20);
            // Every close waits until `gate` is dropped.
            let (gate, wait) = crossbeam_channel::bounded::<()>(0);
            let closer = app.closer.clone();
            let stick = move || {
                let wait = wait.clone();
                closer.close(move || {
                    let _ = wait.recv();
                });
            };
            (0..stuck).for_each(|_| stick());
            ports.video.observe(move |call| {
                if call.is_none() {
                    stick();
                }
            });
            app.play_index(0, 0);
            app.play_index(0, 1);
            ports.video.take_calls();
            let from = since(&app);
            tick(&mut app, from, 1_000);
            if stuck == 2 {
                assert_eq!(loads(&ports).len(), 1, "{stuck} stuck");
                assert!(toasts(&app).is_empty(), "{:?}", toasts(&app));
            } else {
                assert_eq!(loads(&ports), [], "{stuck} stuck");
                assert_eq!(toasts(&app), [MSG]);
                assert_eq!(app.state, PlayerState::Stopped);
                assert!(app.video.is_none());
                assert!(app.video_cur.as_ref().is_some_and(|c| c.answered));
            }
            drop(gate);
        }
    }

    #[test]
    fn a_stuck_video_leaves_music_playing() {
        type Enter = fn(&mut App, &dyn Fn());
        type Ignored = fn(&VideoEvent) -> bool;
        /// The two videos and the music file of the playing list.
        const A: usize = 0;
        const B: usize = 1;
        const MUSIC: usize = 2;

        let opening: Enter = |app, _| {
            app.play_index(0, A);
            let from = since(app);
            tick(app, from, 9_900);
        };
        let given_up: Enter = |app, _| {
            app.play_index(0, A);
            let from = since(app);
            tick(app, from, 10_000);
        };
        let stopped: Enter = |app, _| {
            app.play_index(0, A);
            app.t_stop();
        };
        let behind: Enter = |app, _| {
            app.play_index(0, A);
            app.play_index(0, B);
            assert!(app.video.as_ref().is_some_and(|v| v.held_up()));
        };
        // Four stuck cores are the limit.
        let refused: Enter = |app, stick| {
            (0..4).for_each(|_| stick());
            app.play_index(0, A);
            assert!(app.video.is_none());
        };

        let late = || {
            [
                VideoEvent::Started(video_file("a.mkv")),
                VideoEvent::Ended {
                    path: video_file("a.mkv"),
                    error: Some("late".into()),
                },
                VideoEvent::Ended {
                    path: video_file("a.mkv"),
                    error: None,
                },
                VideoEvent::Started(video_file("b.mkv")),
                VideoEvent::Ended {
                    path: video_file("b.mkv"),
                    error: Some("late".into()),
                },
                VideoEvent::Ended {
                    path: video_file("b.mkv"),
                    error: None,
                },
            ]
        };
        // Which late answers must do nothing while the app is still in the state: none while
        // mpv still opens the video.
        let rows: [(&str, Enter, usize, Ignored); 5] = [
            ("opening", opening, 0, |_| false),
            ("given up", given_up, 1, |_| true),
            ("stopped", stopped, 0, |_| true),
            ("behind", behind, 0, |_| false),
            ("refused", refused, 1, |_| true),
        ];

        for (row, enter, messages, ignored_in_state) in rows {
            for pick_music in [true, false] {
                let row = format!("{row}, music picked: {pick_music}");
                let (mut app, ports) = open_app(&["a.mkv", "b.mkv", "c.mp3"]);
                app.cfg.repeat = crate::playlist::Repeat::Off;
                app.video_probe.insert(video_file("c.mp3"), false);
                app.closer.wait = Duration::from_millis(50);
                let (tx, rx) = crossbeam_channel::unbounded();
                app.audio.events = rx;
                // Every core is stuck, as with a dead mount: a close returns when `gate` is
                // dropped. The limit of its own lets a `close` without one fail the test.
                let (gate, wait) = crossbeam_channel::bounded::<()>(0);
                let closer = app.closer.clone();
                let stick = move || {
                    let wait = wait.clone();
                    closer.close(move || {
                        let _ = wait.recv_timeout(Duration::from_secs(10));
                    });
                };
                let on_drop = stick.clone();
                ports.video.observe(move |call| {
                    if call.is_none() {
                        on_drop();
                    }
                });

                enter(&mut app, &stick);
                assert_eq!(toasts(&app).len(), messages, "{row}");

                // Nothing may follow a late answer: no load, message, state or command.
                let answer_late = |app: &mut App, wanted: &dyn Fn(&VideoEvent) -> bool| {
                    ports.video.take_calls();
                    sent(&ports);
                    let (state, messages) = (app.state, toasts(app).len());
                    for ev in late().into_iter().filter(|ev| wanted(ev)) {
                        let row = format!("{row}, late {ev:?}");
                        ports.video.emit(ev);
                        app.handle_video_events();
                        app.tick_video_open(Instant::now() + Duration::from_secs(20));
                        assert_eq!(loads(&ports), [], "{row}");
                        assert_eq!(toasts(app).len(), messages, "{row}");
                        assert_eq!(app.state, state, "{row}");
                        let got = sent(&ports);
                        assert!(got.is_empty(), "{row}: {got:?}");
                    }
                };

                if pick_music {
                    sent(&ports);
                    let started = Instant::now();
                    app.play_index(0, MUSIC);
                    let took = started.elapsed();
                    drop(gate);
                    let got = sent(&ports);
                    let token = got.iter().find_map(|c| match c {
                        Command::Load {
                            path,
                            play: true,
                            token,
                            ..
                        } if *path == video_file("c.mp3") => Some(*token),
                        _ => None,
                    });
                    assert!(took < Duration::from_secs(1), "{row}: pick took {took:?}");
                    let token = token.unwrap_or_else(|| panic!("{row}: {got:?}"));

                    let info = crate::audio::decoder::TrackInfo {
                        path: video_file("c.mp3"),
                        sample_rate: Some(48_000),
                        channels: Some(2),
                        duration: None,
                        kbps: None,
                        codec: String::new(),
                    };
                    tx.send(Event::Loaded { info, token }).unwrap();
                    for state in [PlayerState::Playing, PlayerState::Paused] {
                        tx.send(Event::StateChanged(state)).unwrap();
                        app.handle_audio_events();
                        assert_eq!(app.state, state, "{row}");
                    }
                    let now = app.now.as_ref().map(|n| n.path.clone());
                    assert_eq!(now, Some(video_file("c.mp3")), "{row}");
                    assert_eq!(toasts(&app).len(), messages, "{row}");

                    answer_late(&mut app, &|_| true);
                } else {
                    answer_late(&mut app, &ignored_in_state);
                    let started = Instant::now();
                    drop(app);
                    let took = started.elapsed();
                    drop(gate);
                    assert!(took < Duration::from_secs(3), "{row}: quit took {took:?}");
                }
            }
        }
    }
}
