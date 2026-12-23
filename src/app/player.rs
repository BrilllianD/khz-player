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
        let (a, gain) = (PathBuf::from("/m/a.mp3"), ReplayGain::default());
        let at = Duration::from_secs(7);

        p.load(a.clone(), true, gain, 3);
        let got = sent(&ports);
        assert!(
            matches!(&got[..], [Command::Load { path, play: true, token: 3, .. }] if *path == a),
            "{got:?}"
        );
        p.resume(a.clone(), at, gain, true, 4);
        let got = sent(&ports);
        assert!(
            matches!(
                &got[..],
                [Command::Resume { path, at: t, token: 4, .. }, Command::Play]
                    if *path == a && *t == at
            ),
            "{got:?}"
        );
        p.resume(a.clone(), at, gain, false, 5);
        let got = sent(&ports);
        assert!(matches!(got[..], [Command::Resume { .. }]), "{got:?}");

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
}
