//! The two players behind one interface. An adapter borrows what it drives and is built per
//! call by `App::player`.

use super::*;
use crate::audio::{Command, LoadToken, SpeedMode};
use crate::library::ReplayGain;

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
    fn open(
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
        });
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
        if state == PlayerState::Playing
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

#[cfg(test)]
mod tests {
    use super::transport::Backend;
    use super::*;
    use crate::video::MpvCall;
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
                mpv_sent: vec![
                    MpvCall::SetVolume {
                        volume: cfg.volume,
                        sleep_gain: 1.0,
                    },
                    MpvCall::SetDevice(None),
                    speed.clone(),
                    mpv_load(true, 0),
                ],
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
                mpv_sent: vec![speed.clone(), mpv_load(true, 0)],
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
}
