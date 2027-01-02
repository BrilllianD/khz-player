use super::*;
use crate::audio::{RG_ALBUM, RG_OFF, RG_TRACK, SPEED_STEP, SpeedMode, snap_speed};
use crate::config::ReplayGainMode;
use crate::playlist::Repeat;

/// Next row after the current track ended on its own, honouring stop-after-current.
/// None while the sleep timer is pausing: an auto-advance `Load` with `play` queued
/// behind the sleep Pause would read as the user resuming.
pub(super) fn advance_after_end(
    stop_after: &mut bool,
    pl: &mut Playlist,
    repeat: Repeat,
    shuffle: bool,
    sleep: Sleep,
) -> Option<usize> {
    pl.mark_played();
    if matches!(sleep, Sleep::Pausing { .. }) || std::mem::take(stop_after) {
        None
    } else {
        pl.next(repeat, shuffle, true)
    }
}

/// Start of the notice of a speed mode switch.
const SPEED_MODE_NOTICE: &str = "Speed mode: ";

pub const SLEEP_FADE: Duration = Duration::from_secs(10);
const SLEEP_RESTORE_DELAY: Duration = Duration::from_millis(200);
const SLEEP_PAUSE_RETRY: Duration = Duration::from_secs(2);

/// Sleep timer state; advanced once per frame by `sleep_step`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sleep {
    #[default]
    Off,
    Armed {
        deadline: Instant,
    },
    Fading {
        since: Instant,
    },
    /// `paused_seen`: the player was seen not playing since the pause, so a later
    /// `playing` is the user resuming, not a missed Pause.
    Pausing {
        since: Instant,
        paused_seen: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum SleepStep {
    Idle,
    Gain(f32),
    Pause,
    /// Still playing after the pause window: the engine missed the Pause.
    Repause,
    Restore,
}

fn sleep_step(s: Sleep, now: Instant, playing: bool) -> (Sleep, SleepStep) {
    match s {
        Sleep::Off => (Sleep::Off, SleepStep::Idle),
        Sleep::Armed { deadline } => {
            if now < deadline {
                (s, SleepStep::Idle)
            } else if playing {
                (Sleep::Fading { since: now }, SleepStep::Gain(1.0))
            } else {
                (Sleep::Off, SleepStep::Restore)
            }
        }
        Sleep::Fading { since } => {
            let e = now.saturating_duration_since(since);
            if !playing {
                (
                    Sleep::Pausing {
                        since: now,
                        paused_seen: true,
                    },
                    SleepStep::Idle,
                )
            } else if e >= SLEEP_FADE {
                (
                    Sleep::Pausing {
                        since: now,
                        paused_seen: false,
                    },
                    SleepStep::Pause,
                )
            } else {
                (s, SleepStep::Gain(fade_gain(e)))
            }
        }
        Sleep::Pausing { since, paused_seen } => {
            let e = now.saturating_duration_since(since);
            if !playing {
                if e >= SLEEP_RESTORE_DELAY {
                    (Sleep::Off, SleepStep::Restore)
                } else {
                    (
                        Sleep::Pausing {
                            since,
                            paused_seen: true,
                        },
                        SleepStep::Idle,
                    )
                }
            } else if paused_seen {
                // Paused, then playing again: the user resumed during the window.
                (Sleep::Off, SleepStep::Restore)
            } else if e >= SLEEP_PAUSE_RETRY {
                // Still playing, never seen paused: the engine missed the Pause (a
                // queued auto-advance `Load` with `play` can override it).
                (
                    Sleep::Pausing {
                        since: now,
                        paused_seen: false,
                    },
                    SleepStep::Repause,
                )
            } else {
                (s, SleepStep::Idle)
            }
        }
    }
}

/// Quadratic fade-out: 1.0 at the start, 0.0 after `SLEEP_FADE`.
fn fade_gain(elapsed: Duration) -> f32 {
    let t = (elapsed.as_secs_f32() / SLEEP_FADE.as_secs_f32()).clamp(0.0, 1.0);
    (1.0 - t) * (1.0 - t)
}

fn armed_label(stop_after: bool, sleep: Sleep, now: Instant) -> Option<String> {
    let mut parts = Vec::new();
    if stop_after {
        parts.push("STOP AFTER".to_string());
    }
    match sleep {
        Sleep::Off => {}
        Sleep::Armed { deadline } => {
            let left = deadline.saturating_duration_since(now);
            let secs = left.as_secs() + u64::from(left.subsec_nanos() > 0);
            if left >= Duration::from_secs(60) {
                parts.push(format!("SLEEP {}m", secs.div_ceil(60)));
            } else {
                parts.push(format!("SLEEP {secs}s"));
            }
        }
        Sleep::Fading { .. } | Sleep::Pausing { .. } => parts.push("SLEEP".to_string()),
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" "))
    }
}

impl App {
    /// A start the user asked for: during the sleep pause window, a later `playing`
    /// is the user resuming, not a missed Pause.
    pub(super) fn sleep_user_start(&mut self) {
        if let Sleep::Pausing { paused_seen, .. } = &mut self.sleep {
            *paused_seen = true;
        }
    }

    pub fn play_index(&mut self, list: usize, index: usize) {
        self.sleep_user_start();
        // A pick begins a new session, unless the caller says otherwise afterwards.
        self.listening.continues = false;
        self.load_failures = 0;
        let Some(pl) = self.playlists.get(list) else {
            return;
        };
        if index >= pl.len() {
            return;
        }
        let leaves = list != self.playing_list || pl.current != Some(index);
        if leaves && self.state == PlayerState::Playing {
            self.mark_row_played();
        }
        let pl = &mut self.playlists[list];
        pl.pick(index);
        let path = pl.tracks[index].path.clone();
        let gain = pl.tracks[index].gain();
        self.playing_list = list;
        self.t_load(path, true, gain);
    }

    /// Counts the playing row as played in its shuffle round. A pick over an
    /// opening marks neither row: the state can still be that of the old track.
    pub(super) fn mark_row_played(&mut self) {
        if self.opening.is_some() {
            return;
        }
        let Some(now) = &self.now else {
            return;
        };
        if let Some(pl) = self.playlists.get_mut(self.playing_list)
            && pl.current_track().is_some_and(|t| t.path == now.path)
        {
            pl.mark_played();
        }
    }

    pub(super) fn playing(&mut self) -> &mut Playlist {
        if self.playing_list >= self.playlists.len() {
            self.playing_list = self.active.min(self.playlists.len() - 1);
        }
        &mut self.playlists[self.playing_list]
    }

    /// Play order the next/prev and prefetch decisions read.
    pub(super) fn play_order(&self) -> (Repeat, bool) {
        (self.cfg.repeat, self.cfg.shuffle)
    }

    pub fn next(&mut self) {
        let (repeat, shuffle) = self.play_order();
        if let Some(i) = self.playing().next(repeat, shuffle, false) {
            self.play_index(self.playing_list, i);
        }
    }

    pub fn prev(&mut self) {
        // Winamp: restart the track if more than a few seconds in.
        // While a file opens, the position is not that of the picked track.
        if self.opening.is_none()
            && self.state == PlayerState::Playing
            && self.position() > Duration::from_secs(5)
        {
            self.t_seek(Duration::ZERO);
            return;
        }
        let (repeat, shuffle) = self.play_order();
        if let Some(i) = self.playing().prev(repeat, shuffle) {
            self.play_index(self.playing_list, i);
        }
    }

    pub fn play(&mut self) {
        self.sleep_user_start();
        if self.opening.is_some() {
            self.t_play();
        } else if self.state == PlayerState::Stopped && self.now.is_none() {
            // A pick stopped while it opened is the current row: load that one again.
            let stopped_pick = self.playlists.get(self.playing_list).and_then(|p| {
                let same = p.current_track()?.path == self.now_track.as_ref()?.path;
                p.current.filter(|_| same)
            });
            if let Some(i) = stopped_pick {
                self.play_index(self.playing_list, i);
                return;
            }
            // Nothing loaded: start the target row, else the current, else the first track.
            let pl = &self.playlists[self.active];
            if pl.is_empty() {
                return;
            }
            let idx = pl.target_row().or(pl.current).unwrap_or(0);
            self.play_index(self.active, idx);
        } else {
            self.t_play();
        }
    }

    /// Re-announces the following track to the engine for gapless playback.
    pub fn refresh_prefetch(&mut self) {
        if self.now.is_none() {
            return;
        }
        // The engine still plays the old track: a successor of the parked pick would let it
        // advance past that pick. Its `Loaded` event refreshes again.
        if self.pick_parked() {
            self.t_prefetch(None);
            return;
        }
        if !self.cfg.gapless || self.stop_after {
            self.t_prefetch(None);
            return;
        }
        if self.backend == transport::Backend::Video {
            self.t_prefetch(None);
            return;
        }
        let (repeat, shuffle) = self.play_order();
        let pl = self.playing();
        let next = pl
            .peek_next(repeat, shuffle, true)
            .and_then(|i| pl.tracks.get(i))
            .map(|t| (t.path.clone(), t.gain()));
        self.prefetch_wait = None;
        let Some((path, gain)) = next else {
            self.t_prefetch(None);
            return;
        };
        match self.plays_as_video(&path) {
            Some(false) => self.t_prefetch(Some((path, gain))),
            Some(true) => self.t_prefetch(None),
            None => {
                self.prefetch_wait = Some(path);
                self.start_probes();
                self.t_prefetch(None);
            }
        }
    }

    pub fn toggle_stop_after(&mut self) {
        self.stop_after = !self.stop_after;
        let on = if self.stop_after { "on" } else { "off" };
        self.notice(format!("Stop after current: {on}"));
        self.refresh_prefetch();
    }

    pub fn toggle_sleep(&mut self) {
        if self.sleep == Sleep::Off {
            let mins = self.cfg.sleep_minutes;
            let deadline = Instant::now() + Duration::from_secs(u64::from(mins) * 60);
            self.sleep = Sleep::Armed { deadline };
            self.notice(format!("Sleep timer: {mins} min"));
        } else {
            self.sleep = Sleep::Off;
            self.set_sleep_gain(1.0);
            self.notice("Sleep timer off");
        }
    }

    pub fn sleep_running(&self) -> bool {
        self.sleep != Sleep::Off
    }

    pub fn armed_label(&self) -> Option<String> {
        armed_label(self.stop_after, self.sleep, Instant::now())
    }

    /// The one path for the fade gain, so the engine and mpv cannot differ.
    fn set_sleep_gain(&mut self, g: f32) {
        self.sleep_gain = g;
        let v = self.cfg.volume;
        self.for_each_player(|p| p.set_sleep_gain(v, g));
    }

    pub(super) fn handle_sleep(&mut self, now: Instant) {
        let (next, step) = sleep_step(
            self.sleep,
            now,
            self.state == PlayerState::Playing || self.opening.is_some(),
        );
        self.sleep = next;
        match step {
            SleepStep::Idle => {}
            SleepStep::Gain(g) => self.set_sleep_gain(g),
            SleepStep::Pause => {
                self.set_sleep_gain(0.0);
                self.t_pause();
                self.notice("Sleep timer: paused");
            }
            SleepStep::Repause => {
                self.set_sleep_gain(0.0);
                self.t_pause();
            }
            SleepStep::Restore => self.set_sleep_gain(1.0),
        }
        match self.sleep {
            Sleep::Off => {}
            Sleep::Armed { deadline } => {
                let wait = deadline
                    .saturating_duration_since(now)
                    .min(Duration::from_secs(1));
                self.ctx.request_repaint_after(wait);
            }
            Sleep::Fading { .. } | Sleep::Pausing { .. } => {
                self.ctx.request_repaint_after(Duration::from_millis(33));
            }
        }
    }

    pub fn set_volume(&mut self, v: f32) {
        let Some(v) = volume_input(v) else { return };
        self.cfg.volume = v;
        let sleep_gain = self.sleep_gain;
        self.for_each_player(|p| p.set_volume(v, sleep_gain));
        self.mpris.send(MprisUpdate::Volume(v as f64));
        self.mark_cfg();
    }

    /// A volume step by a key or the wheel, which the player shows as a number.
    pub fn nudge_volume(&mut self, d: f32) {
        self.ui.volume_key_at = Some(Instant::now());
        self.set_volume(self.cfg.volume + d);
    }

    pub fn set_balance(&mut self, b: f32) {
        let Some(b) = balance_input(b) else { return };
        self.cfg.balance = b;
        self.audio.set_balance(b);
        self.mark_cfg();
    }

    /// Speed the engine has published, which trails `cfg.speed` until the engine
    /// rebases its clock; the UI waits on the difference.
    pub fn speed(&self) -> f32 {
        self.audio.speed()
    }

    /// Applies a speed action (keys, settings, indicator, MPRIS in Slice 3).
    pub fn speed_action(&mut self, a: Action) {
        if let Some(v) = speed_for(self.cfg.speed, a) {
            self.apply_speed(v);
        }
    }

    /// `v` is on the grid. Equal to `cfg.speed`: nothing. Otherwise
    /// `update_cfg(|c| c.speed = v)`, the players (engine, then mpv), then the MPRIS
    /// anchor and rate. The engine keeps the prefetched successor.
    fn apply_speed(&mut self, v: f32) {
        if v == self.cfg.speed {
            return;
        }
        // The time up to now ran at the old speed.
        self.tick_play();
        self.update_cfg(|c| c.speed = v);
        let m = self.cfg.speed_mode;
        self.for_each_player(|p| p.set_speed(v, m));
        // The engine re-anchor emits no Seeked, so clients get a fresh anchor with the
        // new rate. Send it before `Rate`: a client that reads Position in reaction
        // to the rate change must not see the old anchor.
        self.mpris
            .send(MprisUpdate::Position(self.mpris_position()));
        self.mpris.send(MprisUpdate::Rate(mpris::rate_of(v)));
        // Give the engine a fresh window to publish the new speed.
        self.ui.speed_wait_since = Some(Instant::now());
    }

    /// Stores the speed mode; equal to `cfg.speed_mode`: nothing. Otherwise
    /// `update_cfg`, the players (engine, then mpv) and a fresh MPRIS anchor, in that
    /// order.
    pub fn set_speed_mode(&mut self, m: SpeedMode) {
        if m == self.cfg.speed_mode {
            return;
        }
        self.update_cfg(|c| c.speed_mode = m);
        let s = self.cfg.speed;
        self.for_each_player(|p| p.set_speed_mode(s, m));
        // Like a speed change, the engine re-anchors without emitting Seeked.
        self.mpris
            .send(MprisUpdate::Position(self.mpris_position()));
    }

    /// Switches to the other speed mode and names it in a notice, because at 1x the two
    /// sound the same. A notice of an earlier switch is removed.
    pub fn toggle_speed_mode(&mut self) {
        let (mode, text) = match self.cfg.speed_mode {
            SpeedMode::Varispeed => (SpeedMode::Tempo, "tempo (keeps pitch)"),
            SpeedMode::Tempo => (SpeedMode::Varispeed, "varispeed (pitch follows)"),
        };
        self.set_speed_mode(mode);
        self.ui
            .toasts
            .retain(|(msg, _, _)| !msg.starts_with(SPEED_MODE_NOTICE));
        self.notice(format!("{SPEED_MODE_NOTICE}{text}"));
    }

    pub fn set_shuffle(&mut self, on: bool) {
        if on && !self.cfg.shuffle {
            for pl in &mut self.playlists {
                pl.invalidate_shuffle();
            }
        }
        self.cfg.shuffle = on;
        self.mpris.send(MprisUpdate::Shuffle(on));
        self.mark_cfg();
        self.publish_replay_gain();
        self.refresh_prefetch();
    }

    /// Hands the ReplayGain settings to the engine; Auto depends on shuffle.
    pub fn publish_replay_gain(&self) {
        let rg = &self.cfg.replaygain;
        self.audio.set_replay_gain(
            rg_mode_code(rg.mode, self.cfg.shuffle),
            rg.preamp_db,
            rg.untagged_db,
        );
    }

    pub fn set_repeat(&mut self, r: crate::playlist::Repeat) {
        self.cfg.repeat = r;
        self.mpris.send(MprisUpdate::Repeat(r));
        self.mark_cfg();
        self.refresh_prefetch();
    }

    pub fn duration(&self) -> Option<Duration> {
        self.now
            .as_ref()
            .and_then(|n| n.duration)
            .or_else(|| self.now_track.as_ref().and_then(|t| t.duration()))
    }
}

/// Engine mode code for the configured mode; Auto plays albums in order
/// and single tracks when shuffled.
fn rg_mode_code(mode: ReplayGainMode, shuffle: bool) -> u8 {
    match mode {
        ReplayGainMode::Off => RG_OFF,
        ReplayGainMode::Track => RG_TRACK,
        ReplayGainMode::Album => RG_ALBUM,
        ReplayGainMode::Auto if shuffle => RG_TRACK,
        ReplayGainMode::Auto => RG_ALBUM,
    }
}

/// The speed `a` asks for from `cur`, on the grid; `None` when `a` is no speed action.
pub(crate) fn speed_for(cur: f32, a: Action) -> Option<f32> {
    match a {
        Action::SpeedDelta(n) => Some(snap_speed(cur + f32::from(n) * SPEED_STEP)),
        Action::SpeedReset => Some(1.0),
        Action::SetSpeed(x) => Some(snap_speed(x)),
        _ => None,
    }
}

/// Volume to apply, or `None` for a non-finite input (MPRIS may send NaN).
fn volume_input(v: f32) -> Option<f32> {
    v.is_finite().then_some(v.clamp(0.0, 1.0))
}

/// Balance to apply (0.04 dead zone snaps to centre), or `None` for non-finite input.
fn balance_input(b: f32) -> Option<f32> {
    if !b.is_finite() {
        None
    } else if b.abs() < 0.04 {
        Some(0.0)
    } else {
        Some(b.clamp(-1.0, 1.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::{Command, SPEED_MAX, SPEED_MIN};
    use crate::library::Track;

    fn pl3(current: usize) -> Playlist {
        let mut p = Playlist::new("t");
        p.add((0..3).map(|i| Track::from_path(PathBuf::from(format!("/m/{i}.mp3")))));
        p.set_current(current);
        p
    }

    #[test]
    fn sleep_fade_and_volume_keep_one_gain() {
        let (mut app, ports) = App::for_test(Config::default(), None);
        app.set_state(PlayerState::Playing);
        let t0 = Instant::now();
        app.sleep = Sleep::Armed { deadline: t0 };
        app.handle_sleep(t0);
        app.handle_sleep(t0 + Duration::from_secs(5));
        assert_eq!(app.sleep_gain, 0.25);
        assert_eq!(ports.shared.sleep_gain.load(), 0.25);

        app.set_volume(0.6);
        assert_eq!(app.sleep_gain, 0.25);
        assert_eq!(ports.shared.sleep_gain.load(), 0.25);

        app.toggle_sleep();
        assert_eq!(app.sleep_gain, 1.0);
        assert_eq!(ports.shared.sleep_gain.load(), 1.0);
    }

    fn drain_mpris(ports: &crate::app::TestPorts) -> Vec<MprisUpdate> {
        std::iter::from_fn(|| ports.mpris.try_recv().ok()).collect()
    }

    /// The engine commands sent so far, without the prefetch refresh.
    fn sent_but_prefetch(ports: &crate::app::TestPorts) -> Vec<Command> {
        let mut commands = sent(ports);
        commands.retain(|c| !matches!(c, Command::PrefetchNext(_)));
        commands
    }

    #[test]
    fn speed_change_reaches_engine_then_mpris() {
        let (mut app, ports) = engine_app();
        ports
            .shared
            .consumed
            .store(3 * 48_000, std::sync::atomic::Ordering::Release);

        app.speed_action(Action::SetSpeed(1.5));
        let commands = sent_but_prefetch(&ports);
        assert!(
            matches!(commands[..], [Command::SetSpeed(s)] if s == 1.5),
            "{commands:?}"
        );
        let got = drain_mpris(&ports);
        assert!(
            matches!(
                got[..],
                [MprisUpdate::Position(p), MprisUpdate::Rate(r)]
                    if p == Duration::from_secs(3) && r == 1.5
            ),
            "{got:?}"
        );
        assert_eq!(app.cfg.speed, 1.5);
        assert!(app.ui.speed_wait_since.is_some());
        assert!(app.cfg_changed.is_some());

        app.speed_action(Action::SetSpeed(1.5));
        assert!(ports.commands.try_recv().is_err());
        assert!(drain_mpris(&ports).is_empty());
    }

    #[test]
    fn speed_paths_do_not_reannounce_the_successor() {
        let (mut app, ports) = engine_app();
        let mut pl = list_of(3);
        pl.set_current(0);
        app.playlists = vec![pl];
        app.active = 0;
        app.playing_list = 0;
        app.now = Some(crate::audio::decoder::TrackInfo {
            path: "/m/0.mp3".into(),
            sample_rate: Some(48_000),
            channels: Some(2),
            duration: None,
            kbps: None,
            codec: String::new(),
        });
        assert!(app.cfg.gapless);

        app.speed_action(Action::SetSpeed(1.5));
        app.set_speed_mode(SpeedMode::Tempo);
        let commands = sent(&ports);
        assert!(
            matches!(
                commands[..],
                [
                    Command::SetSpeed(_),
                    Command::SetSpeedMode(SpeedMode::Tempo)
                ]
            ),
            "{commands:?}"
        );

        // The same setup does announce a successor when asked to.
        app.refresh_prefetch();
        let commands = sent(&ports);
        assert!(
            matches!(commands[..], [Command::PrefetchNext(Some(_))]),
            "{commands:?}"
        );
    }

    #[test]
    fn speed_mode_reaches_engine_and_anchor() {
        let (mut app, ports) = engine_app();
        assert_eq!(app.cfg.speed_mode, SpeedMode::Varispeed);

        app.set_speed_mode(SpeedMode::Tempo);
        let commands = sent_but_prefetch(&ports);
        assert!(
            matches!(commands[..], [Command::SetSpeedMode(SpeedMode::Tempo)]),
            "{commands:?}"
        );
        let got = drain_mpris(&ports);
        assert!(matches!(got[..], [MprisUpdate::Position(_)]), "{got:?}");
        assert_eq!(app.cfg.speed_mode, SpeedMode::Tempo);

        app.set_speed_mode(SpeedMode::Tempo);
        assert!(ports.commands.try_recv().is_err());
        assert!(drain_mpris(&ports).is_empty());
    }

    #[test]
    fn toggle_speed_mode_says_the_new_mode() {
        let (mut app, ports) = engine_app();
        let ctx = egui::Context::default();
        assert_eq!(app.cfg.speed, 1.0);
        assert_eq!(app.state, PlayerState::Stopped);
        let toasts = |app: &App| -> Vec<(String, Severity)> {
            app.ui
                .toasts
                .iter()
                .map(|(msg, _, severity)| (msg.clone(), *severity))
                .collect()
        };

        app.dispatch(&ctx, Action::ToggleSpeedMode);
        assert_eq!(app.cfg.speed_mode, SpeedMode::Tempo);
        let commands = sent_but_prefetch(&ports);
        assert!(
            matches!(commands[..], [Command::SetSpeedMode(SpeedMode::Tempo)]),
            "{commands:?}"
        );
        assert!(app.cfg_changed.is_some());
        assert_eq!(
            toasts(&app),
            [("Speed mode: tempo (keeps pitch)".into(), Severity::Notice)]
        );

        app.dispatch(&ctx, Action::ToggleSpeedMode);
        assert_eq!(app.cfg.speed_mode, SpeedMode::Varispeed);
        assert_eq!(
            toasts(&app),
            [(
                "Speed mode: varispeed (pitch follows)".into(),
                Severity::Notice
            )]
        );

        app.ui.toasts.clear();
        app.set_speed_mode(SpeedMode::Tempo);
        assert!(app.ui.toasts.is_empty(), "Settings changes it silently");
    }

    /// Two lists of six rows, shuffle on; row 2 of the first is restored as current.
    fn shuffle_app() -> (App, crate::app::TestPorts) {
        let mut cfg = Config {
            shuffle: true,
            repeat: Repeat::Off,
            ..Default::default()
        };
        cfg.video.enabled = false;
        let (mut app, ports) = App::for_test(cfg, None);
        let list = |name: &str| {
            let mut p = Playlist::new(name);
            p.add((0..6).map(|i| Track::from_path(PathBuf::from(format!("/{name}/{i}.mp3")))));
            p.current = Some(2);
            p
        };
        app.playlists = vec![list("a"), list("b")];
        app.active = 0;
        app.playing_list = 0;
        app.playlists[0].peek_next(Repeat::Off, true, true);
        (app, ports)
    }

    /// The engine reports the current row of the playing list as started.
    fn started(app: &mut App, state: PlayerState) {
        let path = app.playing().current_track().unwrap().path.clone();
        app.on_track_started(
            crate::audio::decoder::TrackInfo {
                path,
                sample_rate: Some(48_000),
                channels: Some(2),
                duration: Some(Duration::from_secs(60)),
                kbps: None,
                codec: String::new(),
            },
            false,
        );
        app.set_state(state);
    }

    /// The rows of the first list that ends of tracks still reach.
    fn ends(app: &mut App) -> Vec<usize> {
        let mut rows = Vec::new();
        for _ in 0..12 {
            let before = app.playlists[0].current;
            app.set_state(PlayerState::Stopped);
            app.on_track_end();
            let now = app.playlists[0].current;
            if now == before {
                break;
            }
            rows.extend(now);
        }
        rows.sort();
        rows
    }

    #[test]
    fn a_pick_leaves_a_row_only_loaded_or_stopped_in_the_round() {
        use PlayerState::{Paused, Playing, Stopped};
        for (label, state, want) in [
            ("stopped", Some(Stopped), &[0, 1, 2, 3, 5][..]),
            ("paused", Some(Paused), &[0, 1, 2, 3, 5]),
            ("playing", Some(Playing), &[0, 1, 3, 5]),
            ("opening", None, &[0, 1, 2, 3, 5]),
        ] {
            for _ in 0..50 {
                let (mut app, _ports) = shuffle_app();
                match state {
                    Some(state) => started(&mut app, state),
                    // The state can still be that of a track before it.
                    None => app.set_state(Playing),
                }
                app.play_index(0, 4);
                assert_eq!(ends(&mut app), want, "{label}");
            }
        }
    }

    #[test]
    fn a_pick_over_an_opening_marks_neither_row() {
        for _ in 0..50 {
            let (mut app, _ports) = shuffle_app();
            started(&mut app, PlayerState::Playing);
            // Row 2 is left while playing, row 3 while it opens.
            app.play_index(0, 3);
            app.play_index(0, 4);
            assert_eq!(ends(&mut app), [0, 1, 3, 5]);
        }
    }

    #[test]
    fn a_pick_over_an_opening_of_the_same_file_does_not_mark_its_row() {
        for _ in 0..50 {
            let (mut app, _ports) = shuffle_app();
            let same = app.playlists[0].tracks[2].path.clone();
            app.playlists[0].tracks[3].path = same.clone();
            app.playlists[0].tracks[4].path = same;
            started(&mut app, PlayerState::Playing);
            // Rows 2, 3 and 4 hold one file: row 2 plays, row 3 opens, row 4 is picked at once.
            app.play_index(0, 3);
            app.play_index(0, 4);
            assert_eq!(ends(&mut app), [0, 1, 3, 5]);
        }
    }

    #[test]
    fn a_track_ended_by_stop_after_is_not_heard_again_after_a_pick() {
        for _ in 0..50 {
            let (mut app, _ports) = shuffle_app();
            started(&mut app, PlayerState::Playing);
            app.stop_after = true;
            app.set_state(PlayerState::Stopped);
            app.on_track_end();
            app.play_index(0, 4);
            assert_eq!(ends(&mut app), [0, 1, 3, 5]);
        }
    }

    #[test]
    fn a_pick_in_another_list_marks_only_a_playing_row() {
        for (state, want) in [
            (PlayerState::Playing, &[0, 1, 3, 5][..]),
            (PlayerState::Paused, &[0, 1, 2, 3, 5]),
        ] {
            for _ in 0..50 {
                let (mut app, _ports) = shuffle_app();
                started(&mut app, state);
                // The same row number in the other list.
                app.play_index(1, 2);
                app.play_index(0, 4);
                assert_eq!(ends(&mut app), want, "{state:?}");
            }
        }
    }

    #[test]
    fn advance_after_end_rules() {
        let mut stop = false;
        let mut p = pl3(0);
        assert_eq!(
            advance_after_end(&mut stop, &mut p, Repeat::Off, false, Sleep::Off),
            Some(1)
        );

        let mut stop = true;
        let mut p = pl3(0);
        assert_eq!(
            advance_after_end(&mut stop, &mut p, Repeat::Off, false, Sleep::Off),
            None
        );
        assert!(!stop);
        assert_eq!(p.current, Some(0));

        let mut stop = false;
        let mut p = pl3(2);
        assert_eq!(
            advance_after_end(&mut stop, &mut p, Repeat::Off, false, Sleep::Off),
            None
        );
        let mut p = pl3(2);
        assert_eq!(
            advance_after_end(&mut stop, &mut p, Repeat::All, false, Sleep::Off),
            Some(0)
        );
        let mut p = pl3(2);
        assert_eq!(
            advance_after_end(&mut stop, &mut p, Repeat::One, false, Sleep::Off),
            Some(2)
        );

        let mut p = pl3(0);
        p.enqueue(2);
        assert_eq!(
            advance_after_end(&mut stop, &mut p, Repeat::Off, false, Sleep::Off),
            Some(2)
        );

        // The sleep timer is pausing: no auto-advance, stop-after kept.
        let pausing = Sleep::Pausing {
            since: Instant::now(),
            paused_seen: false,
        };
        let mut stop = true;
        let mut p = pl3(0);
        assert_eq!(
            advance_after_end(&mut stop, &mut p, Repeat::All, false, pausing),
            None
        );
        assert!(stop);
        assert_eq!(p.current, Some(0));
    }

    #[test]
    fn rg_mode_code_maps_modes_and_auto_follows_shuffle() {
        assert_eq!(rg_mode_code(ReplayGainMode::Off, true), RG_OFF);
        assert_eq!(rg_mode_code(ReplayGainMode::Track, false), RG_TRACK);
        assert_eq!(rg_mode_code(ReplayGainMode::Album, true), RG_ALBUM);
        assert_eq!(rg_mode_code(ReplayGainMode::Auto, true), RG_TRACK);
        assert_eq!(rg_mode_code(ReplayGainMode::Auto, false), RG_ALBUM);
    }

    #[test]
    fn volume_and_balance_inputs_drop_non_finite() {
        // The MPRIS `Volume(NaN)` path: `f64::NAN as f32` reaches `set_volume`.
        assert_eq!(volume_input(f64::NAN as f32), None);
        assert_eq!(volume_input(f32::INFINITY), None);
        assert_eq!(volume_input(1.5), Some(1.0));
        assert_eq!(volume_input(0.3), Some(0.3));
        assert_eq!(balance_input(f32::NAN), None);
        assert_eq!(balance_input(0.03), Some(0.0));
        assert_eq!(balance_input(-7.0), Some(-1.0));
        assert_eq!(balance_input(0.5), Some(0.5));
    }

    #[test]
    fn speed_keys_walk_the_grid() {
        let mut cur = 1.0;
        for step in 1..=25 {
            cur = speed_for(cur, Action::SpeedDelta(1)).unwrap();
            assert_eq!(snap_speed(cur), cur, "step {step} left the grid");
            assert!(cur <= SPEED_MAX, "step {step} passed the maximum");
            if step == 20 {
                assert_eq!(cur, 2.0, "20 steps up reach the maximum");
            }
            if step == 25 {
                assert_eq!(cur, 2.0, "the maximum holds after 25 steps");
            }
        }

        let mut cur = 1.0;
        for step in 1..=15 {
            cur = speed_for(cur, Action::SpeedDelta(-1)).unwrap();
            assert_eq!(snap_speed(cur), cur, "step {step} left the grid");
            assert!(cur >= SPEED_MIN, "step {step} passed the minimum");
            if step == 10 {
                assert_eq!(cur, 0.5, "10 steps down reach the minimum");
            }
            if step == 15 {
                assert_eq!(cur, 0.5, "the minimum holds after 15 steps");
            }
        }

        assert_eq!(speed_for(1.7, Action::SpeedReset), Some(1.0));
        assert_eq!(speed_for(1.0, Action::SetSpeed(1.27)), Some(1.25));
        assert_eq!(speed_for(1.0, Action::SetSpeed(f32::NAN)), Some(1.0));
        assert_eq!(speed_for(1.0, Action::Stop), None);
    }

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[test]
    fn sleep_armed_waits_then_fades() {
        let t0 = Instant::now();
        let s = Sleep::Armed {
            deadline: t0 + secs(60),
        };
        assert_eq!(sleep_step(s, t0, true), (s, SleepStep::Idle));
        let at = t0 + secs(60);
        assert_eq!(
            sleep_step(s, at, true),
            (Sleep::Fading { since: at }, SleepStep::Gain(1.0))
        );
        assert_eq!(
            sleep_step(Sleep::Off, t0, true),
            (Sleep::Off, SleepStep::Idle)
        );
    }

    #[test]
    fn sleep_deadline_while_not_playing_ends() {
        let t0 = Instant::now();
        let s = Sleep::Armed { deadline: t0 };
        assert_eq!(sleep_step(s, t0, false), (Sleep::Off, SleepStep::Restore));
    }

    #[test]
    fn sleep_fade_reaches_pause_after_ten_seconds() {
        let t0 = Instant::now();
        let s = Sleep::Fading { since: t0 };
        let (n, step) = sleep_step(s, t0 + secs(5), true);
        assert_eq!(n, s);
        assert_eq!(step, SleepStep::Gain(0.25));
        let at = t0 + SLEEP_FADE;
        assert_eq!(
            sleep_step(s, at, true),
            (
                Sleep::Pausing {
                    since: at,
                    paused_seen: false
                },
                SleepStep::Pause
            )
        );
    }

    #[test]
    fn sleep_fade_interrupted_by_pause_restores_after_delay() {
        let t0 = Instant::now();
        let t1 = t0 + secs(3);
        assert_eq!(
            sleep_step(Sleep::Fading { since: t0 }, t1, false),
            (
                Sleep::Pausing {
                    since: t1,
                    paused_seen: true
                },
                SleepStep::Idle
            )
        );
        let p = Sleep::Pausing {
            since: t1,
            paused_seen: true,
        };
        assert_eq!(
            sleep_step(p, t1 + Duration::from_millis(100), false),
            (p, SleepStep::Idle)
        );
        assert_eq!(
            sleep_step(p, t1 + SLEEP_RESTORE_DELAY, false),
            (Sleep::Off, SleepStep::Restore)
        );
    }

    #[test]
    fn sleep_restore_waits_for_state_and_delay() {
        let t0 = Instant::now();
        let p = Sleep::Pausing {
            since: t0,
            paused_seen: false,
        };
        assert_eq!(
            sleep_step(p, t0 + Duration::from_millis(100), true),
            (p, SleepStep::Idle)
        );
        assert_eq!(
            sleep_step(p, t0 + Duration::from_millis(200), false),
            (Sleep::Off, SleepStep::Restore)
        );
        assert_eq!(
            sleep_step(p, t0 + secs(2), true),
            (
                Sleep::Pausing {
                    since: t0 + secs(2),
                    paused_seen: false
                },
                SleepStep::Repause
            )
        );
        let late = Sleep::Pausing {
            since: t0,
            paused_seen: false,
        };
        assert_eq!(
            sleep_step(late, t0 + secs(3), false),
            (Sleep::Off, SleepStep::Restore)
        );
    }

    #[test]
    fn sleep_user_play_after_seen_pause_restores_at_once() {
        let t0 = Instant::now();
        let p = Sleep::Pausing {
            since: t0,
            paused_seen: false,
        };
        let (seen, step) = sleep_step(p, t0 + Duration::from_millis(50), false);
        assert_eq!(step, SleepStep::Idle);
        assert_eq!(
            seen,
            Sleep::Pausing {
                since: t0,
                paused_seen: true
            }
        );
        assert_eq!(
            sleep_step(seen, t0 + Duration::from_millis(100), true),
            (Sleep::Off, SleepStep::Restore)
        );
        // Never seen paused: a late playing still means a missed Pause.
        assert_eq!(
            sleep_step(p, t0 + secs(2), true),
            (
                Sleep::Pausing {
                    since: t0 + secs(2),
                    paused_seen: false
                },
                SleepStep::Repause
            )
        );
    }

    #[test]
    fn fade_gain_curve() {
        assert_eq!(fade_gain(secs(0)), 1.0);
        assert_eq!(fade_gain(secs(5)), 0.25);
        assert_eq!(fade_gain(secs(10)), 0.0);
        assert_eq!(fade_gain(secs(20)), 0.0);
    }

    #[test]
    fn armed_label_formats() {
        let t0 = Instant::now();
        assert_eq!(armed_label(false, Sleep::Off, t0), None);
        assert_eq!(
            armed_label(true, Sleep::Off, t0).as_deref(),
            Some("STOP AFTER")
        );
        let a = Sleep::Armed {
            deadline: t0 + secs(30 * 60),
        };
        assert_eq!(
            armed_label(false, a, t0 + secs(1)).as_deref(),
            Some("SLEEP 30m")
        );
        let a = Sleep::Armed {
            deadline: t0 + Duration::from_millis(44_200),
        };
        assert_eq!(armed_label(false, a, t0).as_deref(), Some("SLEEP 45s"));
        let at = |d: Duration| Sleep::Armed { deadline: t0 + d };
        assert_eq!(
            armed_label(false, at(secs(29 * 60 + 30)), t0).as_deref(),
            Some("SLEEP 30m")
        );
        assert_eq!(
            armed_label(false, at(Duration::from_millis(59_400)), t0).as_deref(),
            Some("SLEEP 60s")
        );
        assert_eq!(
            armed_label(true, Sleep::Fading { since: t0 }, t0).as_deref(),
            Some("STOP AFTER SLEEP")
        );
    }

    fn engine_app() -> (App, crate::app::TestPorts) {
        let mut cfg = Config::default();
        cfg.video.enabled = false;
        App::for_test(cfg, None)
    }

    fn list_of(n: usize) -> Playlist {
        let mut pl = Playlist::new("A");
        pl.add((0..n).map(|i| Track::from_path(PathBuf::from(format!("/m/{i}.mp3")))));
        pl
    }

    fn sent(ports: &crate::app::TestPorts) -> Vec<Command> {
        ports.commands.try_iter().collect()
    }

    fn start(app: &mut App, row: usize) {
        app.on_track_started(
            TrackInfo {
                path: PathBuf::from(format!("/m/{row}.mp3")),
                sample_rate: Some(48_000),
                channels: Some(2),
                duration: None,
                kbps: None,
                codec: String::new(),
            },
            false,
        );
        app.set_state(PlayerState::Playing);
    }

    fn fading_app(t0: Instant) -> (App, crate::app::TestPorts) {
        let (mut app, ports) = engine_app();
        app.playlists = vec![list_of(3)];
        app.play_index(0, 0);
        start(&mut app, 0);
        app.sleep = Sleep::Armed { deadline: t0 };
        app.handle_sleep(t0);
        app.handle_sleep(t0 + Duration::from_secs(5));
        assert_eq!(app.sleep_gain, 0.25);
        let _ = sent(&ports);
        (app, ports)
    }

    fn toasts(app: &App) -> Vec<(String, Severity)> {
        app.ui
            .toasts
            .iter()
            .map(|(msg, _, severity)| (msg.clone(), *severity))
            .collect()
    }

    #[test]
    fn sleep_fade_goes_on_when_the_track_ends() {
        let t0 = Instant::now();
        let (mut app, ports) = fading_app(t0);
        app.set_state(PlayerState::Stopped);
        app.on_track_end();
        let commands = sent_but_prefetch(&ports);
        assert!(
            matches!(&commands[..], [Command::Load { path, play: true, .. }]
                if path == &PathBuf::from("/m/1.mp3")),
            "{commands:?}"
        );

        app.handle_sleep(t0 + Duration::from_secs(6));
        assert!(matches!(app.sleep, Sleep::Fading { .. }), "{:?}", app.sleep);
        assert!(app.sleep_gain < 0.2, "{}", app.sleep_gain);
        start(&mut app, 1);
        assert!(app.sleep_gain < 0.2, "{}", app.sleep_gain);
        assert!(ports.shared.sleep_gain.load() < 0.2);
        app.handle_sleep(t0 + Duration::from_secs(9));
        assert!(app.sleep_gain < 0.02, "{}", app.sleep_gain);
        assert!(ports.shared.sleep_gain.load() < 0.02);

        app.handle_sleep(t0 + Duration::from_secs(10));
        let commands = sent_but_prefetch(&ports);
        assert!(matches!(commands[..], [Command::Pause]), "{commands:?}");
        assert_eq!(
            toasts(&app),
            [("Sleep timer: paused".to_string(), Severity::Notice)]
        );
        app.handle_sleep(t0 + Duration::from_millis(10_500));
        assert_eq!(app.sleep_gain, 0.0);
        assert_eq!(ports.shared.sleep_gain.load(), 0.0);

        app.set_state(PlayerState::Paused);
        app.handle_sleep(t0 + Duration::from_millis(10_600));
        assert_eq!((app.sleep, app.sleep_gain), (Sleep::Off, 1.0));
    }

    #[test]
    fn sleep_pauses_a_file_that_still_opens() {
        let t0 = Instant::now();
        let (mut app, ports) = fading_app(t0);
        app.set_state(PlayerState::Stopped);
        app.on_track_end();
        let commands = sent_but_prefetch(&ports);
        assert!(
            matches!(&commands[..], [Command::Load { .. }]),
            "{commands:?}"
        );

        app.handle_sleep(t0 + Duration::from_secs(10));
        let commands = sent_but_prefetch(&ports);
        assert!(matches!(&commands[..], [Command::Pause]), "{commands:?}");
        app.handle_sleep(t0 + Duration::from_secs(11));
        assert_eq!(app.sleep_gain, 0.0);
        assert_eq!(ports.shared.sleep_gain.load(), 0.0);
    }

    #[test]
    fn a_start_by_the_user_ends_the_sleep_pause() {
        let t0 = Instant::now();
        let full = (Sleep::Off, 1.0);
        // The track ends in the fade: row 1 is opening when 10 s sends `Pause`.
        let preamble = || {
            let (mut app, ports) = fading_app(t0);
            app.set_state(PlayerState::Stopped);
            app.on_track_end();
            let _ = sent_but_prefetch(&ports);
            app.handle_sleep(t0 + Duration::from_secs(10));
            let commands = sent_but_prefetch(&ports);
            assert!(matches!(commands[..], [Command::Pause]), "{commands:?}");
            (app, ports)
        };

        // a. A start by the user during the pause window restores the timer.
        for action in ["play", "next", "play_index"] {
            let (mut app, ports) = preamble();
            match action {
                "play" => app.play(),
                "next" => app.next(),
                _ => app.play_index(0, 2),
            }
            app.handle_sleep(t0 + Duration::from_millis(11_050));
            assert_eq!((app.sleep, app.sleep_gain), full, "{action}");
            let _ = sent_but_prefetch(&ports);
            app.handle_sleep(t0 + Duration::from_millis(12_500));
            app.handle_sleep(t0 + Duration::from_secs(14));
            let commands = sent_but_prefetch(&ports);
            assert!(
                !commands.iter().any(|c| matches!(c, Command::Pause)),
                "{action}: {commands:?}"
            );
        }

        // b. A failed file the player skips by itself is not a start by the user:
        // the replacement opens at gain 0.0 and the timer pauses it again.
        let (mut app, ports) = preamble();
        app.on_load_failed(Path::new("/m/1.mp3"), "bad".into(), true);
        let commands = sent_but_prefetch(&ports);
        assert!(
            matches!(&commands[..], [Command::Load { path, play: true, .. }]
                if path == &PathBuf::from("/m/2.mp3")),
            "{commands:?}"
        );
        assert_eq!(app.sleep_gain, 0.0);
        assert_eq!(ports.shared.sleep_gain.load(), 0.0);
        app.handle_sleep(t0 + Duration::from_millis(12_500));
        let commands = sent_but_prefetch(&ports);
        assert!(matches!(&commands[..], [Command::Pause]), "{commands:?}");

        // c. A track that ends before the pause is seen: the next one does not start.
        let (mut app, ports) = preamble();
        start(&mut app, 1);
        let _ = sent_but_prefetch(&ports);
        app.on_track_end();
        let commands = sent_but_prefetch(&ports);
        assert!(commands.is_empty(), "{commands:?}");
    }

    #[test]
    fn sleep_ends_when_nothing_follows() {
        let t0 = Instant::now();
        let (mut app, _ports) = fading_app(t0);
        app.play_index(0, 2);
        start(&mut app, 2);
        app.set_state(PlayerState::Stopped);
        app.on_track_end();
        app.handle_sleep(t0 + Duration::from_secs(6));
        app.handle_sleep(t0 + Duration::from_millis(6_200));
        assert_eq!((app.sleep, app.sleep_gain), (Sleep::Off, 1.0));
        assert!(app.ui.toasts.is_empty(), "{:?}", app.ui.toasts);

        // The deadline falls while a file opens: the fade starts.
        let (mut app, _ports) = engine_app();
        app.playlists = vec![list_of(3)];
        app.play_index(0, 0);
        app.sleep = Sleep::Armed { deadline: t0 };
        app.handle_sleep(t0);
        assert!(matches!(app.sleep, Sleep::Fading { .. }), "{:?}", app.sleep);
    }

    #[test]
    fn key_check_the_user_acts_during_the_fade() {
        let t0 = Instant::now();
        let full = (Sleep::Off, 1.0);
        let gain_is = |got: f32, want: f32| (got - want).abs() <= 0.001;
        let info = |row: usize| TrackInfo {
            path: PathBuf::from(format!("/m/{row}.mp3")),
            sample_rate: Some(48_000),
            channels: Some(2),
            duration: None,
            kbps: None,
            codec: String::new(),
        };

        for gapless in [false, true] {
            for block in ["track ends", "pause and resume", "next", "stop after"] {
                let (mut app, ports) = fading_app(t0);
                let stop_after = block == "stop after";
                app.cfg.gapless = gapless;
                app.stop_after = stop_after;
                app.refresh_prefetch();
                let commands = sent(&ports);
                if gapless && !stop_after {
                    assert!(
                        matches!(commands[..], [Command::PrefetchNext(Some(_))]),
                        "{gapless} {block}: {commands:?}"
                    );
                } else {
                    assert!(
                        matches!(commands[..], [Command::PrefetchNext(None)]),
                        "{gapless} {block}: {commands:?}"
                    );
                }

                match block {
                    "track ends" => {
                        if gapless {
                            app.on_track_started(info(1), true);
                        } else {
                            app.set_state(PlayerState::Stopped);
                            app.on_track_end();
                            let commands = sent_but_prefetch(&ports);
                            assert!(
                                matches!(&commands[..], [Command::Load { path, play: true, .. }]
                                    if path == &PathBuf::from("/m/1.mp3")),
                                "{commands:?}"
                            );
                            app.handle_sleep(t0 + Duration::from_millis(5_500));
                            start(&mut app, 1);
                        }
                        assert_eq!(app.playlists[0].current, Some(1));
                        app.handle_sleep(t0 + secs(6));
                        assert!(gain_is(app.sleep_gain, 0.16), "{}", app.sleep_gain);
                        app.handle_sleep(t0 + secs(10));
                        let commands = sent_but_prefetch(&ports);
                        assert!(matches!(commands[..], [Command::Pause]), "{commands:?}");
                        app.set_state(PlayerState::Paused);
                        app.handle_sleep(t0 + Duration::from_millis(10_100));
                        assert_eq!(app.sleep_gain, 0.0);
                        app.t_play();
                        app.set_state(PlayerState::Playing);
                        app.handle_sleep(t0 + Duration::from_millis(10_150));
                        assert_eq!((app.sleep, app.sleep_gain), full);
                    }
                    "pause and resume" => {
                        app.t_pause();
                        app.set_state(PlayerState::Paused);
                        app.handle_sleep(t0 + secs(6));
                        app.handle_sleep(t0 + Duration::from_millis(6_200));
                        assert_eq!((app.sleep, app.sleep_gain), full);
                        app.t_play();
                        app.set_state(PlayerState::Playing);
                        app.handle_sleep(t0 + secs(20));
                        assert_eq!((app.sleep, app.sleep_gain), full);
                        let commands = sent_but_prefetch(&ports);
                        assert!(
                            matches!(commands[..], [Command::Pause, Command::Play]),
                            "{commands:?}"
                        );
                    }
                    "next" => {
                        app.next();
                        app.handle_sleep(t0 + secs(6));
                        start(&mut app, 1);
                        app.handle_sleep(t0 + secs(7));
                        assert!(gain_is(app.sleep_gain, 0.09), "{}", app.sleep_gain);
                        app.handle_sleep(t0 + secs(10));
                        let commands = sent_but_prefetch(&ports);
                        assert!(
                            matches!(
                                &commands[..],
                                [Command::Load { path, play: true, .. }, Command::Pause]
                                    if path == &PathBuf::from("/m/1.mp3")
                            ),
                            "{commands:?}"
                        );
                    }
                    "stop after" => {
                        app.set_state(PlayerState::Stopped);
                        app.on_track_end();
                        app.handle_sleep(t0 + secs(6));
                        app.handle_sleep(t0 + Duration::from_millis(6_200));
                        assert_eq!((app.sleep, app.sleep_gain), full);
                        assert!(!app.stop_after);
                        assert_eq!(app.playlists[0].current, Some(0));
                        let commands = sent_but_prefetch(&ports);
                        assert!(commands.is_empty(), "{commands:?}");
                    }
                    _ => unreachable!(),
                }
            }
        }
    }

    #[test]
    fn speed_is_what_the_engine_published() {
        let (mut app, ports) = engine_app();
        assert_eq!(app.speed(), 1.0);
        app.speed_action(Action::SetSpeed(1.5));
        assert_eq!(app.cfg.speed, 1.5);
        assert_eq!(app.speed(), 1.0, "the engine has not published yet");
        ports.shared.speed.store(1.25);
        assert_eq!(app.speed(), 1.25);
    }

    /// `prev` on row 1 of three, in `state`, `secs` seconds into the track.
    fn prev_at(state: PlayerState, secs: u64) -> (Vec<Command>, Option<usize>) {
        let (mut app, ports) = engine_app();
        let mut pl = list_of(3);
        pl.set_current(1);
        app.playlists = vec![pl];
        app.active = 0;
        app.playing_list = 0;
        app.state = state;
        ports
            .shared
            .consumed
            .store(secs * 48_000, std::sync::atomic::Ordering::Release);
        app.prev();
        (sent(&ports), app.playlists[0].current)
    }

    #[test]
    fn prev_restarts_after_five_seconds() {
        let (got, current) = prev_at(PlayerState::Playing, 6);
        assert!(
            matches!(got[..], [Command::Seek(d)] if d == Duration::ZERO),
            "{got:?}"
        );
        assert_eq!(current, Some(1));

        for (state, secs) in [(PlayerState::Playing, 5), (PlayerState::Paused, 6)] {
            let (got, current) = prev_at(state, secs);
            assert!(
                matches!(&got[..], [Command::Load { path, play: true, .. }]
                    if path == &PathBuf::from("/m/0.mp3")),
                "{state:?} {secs}s: {got:?}"
            );
            assert_eq!(current, Some(0), "{state:?} {secs}s");
        }
    }

    #[test]
    fn shuffle_on_starts_a_round() {
        fn round(app: &mut App) -> usize {
            let (repeat, shuffle) = (app.cfg.repeat, app.cfg.shuffle);
            let mut rows = 0;
            while app.playlists[0].next(repeat, shuffle, false).is_some() {
                rows += 1;
            }
            rows
        }

        let (mut app, _ports) = engine_app();
        app.playlists = vec![list_of(5)];
        app.play_index(0, 0);
        app.set_shuffle(true);
        assert_eq!(round(&mut app), 4);
        app.set_shuffle(false);
        app.play_index(0, 2);
        app.set_shuffle(true);
        assert_eq!(round(&mut app), 4);

        // Turning shuffle on again does not start another round.
        let (mut app, _ports) = engine_app();
        app.playlists = vec![list_of(5)];
        app.play_index(0, 0);
        app.set_shuffle(true);
        let (repeat, shuffle) = (app.cfg.repeat, app.cfg.shuffle);
        assert!(app.playlists[0].next(repeat, shuffle, false).is_some());
        app.set_shuffle(true);
        assert_eq!(round(&mut app), 3);

        // Turning shuffle on in the middle of a round starts a new one.
        let (mut app, _ports) = engine_app();
        app.playlists = vec![list_of(5)];
        app.play_index(0, 0);
        app.set_shuffle(true);
        let (repeat, shuffle) = (app.cfg.repeat, app.cfg.shuffle);
        assert!(app.playlists[0].next(repeat, shuffle, false).is_some());
        app.set_shuffle(false);
        app.play_index(0, 2);
        app.set_shuffle(true);
        assert_eq!(round(&mut app), 4);
    }

    #[test]
    fn play_from_stopped_starts_target_row() {
        // `play` with nothing loaded, on a list with the given current and cursor rows.
        let play = |current: usize, cursor: Option<usize>| {
            let (mut app, ports) = engine_app();
            let mut pl = list_of(3);
            pl.current = Some(current);
            pl.cursor = cursor;
            app.playlists = vec![pl];
            app.active = 0;
            app.state = PlayerState::Stopped;
            app.now = None;
            app.play();
            (sent(&ports), app.playlists[0].current)
        };
        for (current, cursor, want) in [(0, Some(2), 2), (1, None, 1)] {
            let (got, now_current) = play(current, cursor);
            assert!(
                matches!(&got[..], [Command::Load { path, play: true, .. }]
                    if path == &PathBuf::from(format!("/m/{want}.mp3"))),
                "{got:?}"
            );
            assert_eq!(now_current, Some(want));
        }

        // A loaded, paused track resumes instead of loading.
        let (mut app, ports) = engine_app();
        app.playlists = vec![list_of(3)];
        app.active = 0;
        app.state = PlayerState::Paused;
        app.now = Some(crate::audio::decoder::TrackInfo {
            path: "/m/0.mp3".into(),
            sample_rate: Some(48_000),
            channels: Some(2),
            duration: None,
            kbps: None,
            codec: String::new(),
        });
        app.play();
        let got = sent(&ports);
        assert!(matches!(got[..], [Command::Play]), "{got:?}");

        let (mut app, ports) = engine_app();
        app.playlists = vec![list_of(0)];
        app.active = 0;
        app.state = PlayerState::Stopped;
        app.now = None;
        app.play();
        let got = sent(&ports);
        assert!(got.is_empty(), "{got:?}");
    }

    #[test]
    fn starts_and_successors_take_the_gain_that_counts() {
        use crate::library::{Meta, ReplayGain, Track, db};

        let rg = |v: f32| ReplayGain {
            track_gain_db: Some(v),
            ..Default::default()
        };
        let none = ReplayGain::default();
        // (name, gain in the file, stamp of the measurement, gain that counts)
        let rows = [
            ("measured", none, Some((1, 2)), rg(-1.0)),
            ("tagged", rg(-5.0), Some((1, 2)), rg(-5.0)),
            ("stale", none, Some((0, 2)), none),
            ("neither", none, None, none),
        ];
        let path = |name: &str| PathBuf::from(format!("/nonexistent/khz-gain/{name}.flac"));
        let mut conn = db::open_memory().unwrap();
        let mut list = Playlist::new("t");
        for (name, file, stamp, _) in rows {
            let t = Track {
                meta: Meta::Read { mtime: 1 },
                size: 2,
                replay_gain: file,
                ..Track::from_path(path(name))
            };
            db::upsert_one(&conn, &t).unwrap();
            if let Some(stamp) = stamp {
                let row = db::Loudness {
                    path: t.path.clone(),
                    stamp,
                    gain: rg(-1.0),
                };
                db::store_loudness(&conn, &[row]).unwrap();
            }
            list.tracks.push(Track::from_path(t.path));
        }
        db::save_playlist(&mut conn, &mut list, 0).unwrap();
        let mut cfg = crate::config::Config::default();
        cfg.video.enabled = false;
        cfg.repeat = crate::playlist::Repeat::All;
        let (mut app, ports) = App::for_test(cfg, Some(conn));

        for (i, (name, _, _, want)) in rows.into_iter().enumerate() {
            app.play_index(0, i);
            let got = sent(&ports);
            let loaded: Vec<ReplayGain> = got
                .iter()
                .filter_map(|c| match c {
                    Command::Load { gain, .. } => Some(*gain),
                    _ => None,
                })
                .collect();
            assert_eq!(loaded, [want], "{name}: load, {got:?}");

            let before = (i + rows.len() - 1) % rows.len();
            app.playlists[0].set_current(before);
            app.opening = None;
            app.now = Some(crate::audio::decoder::TrackInfo {
                path: path(rows[before].0),
                sample_rate: Some(48_000),
                channels: Some(2),
                duration: None,
                kbps: None,
                codec: String::new(),
            });
            app.refresh_prefetch();
            let got = sent(&ports);
            let [Command::PrefetchNext(Some((next, gain, _)))] = &got[..] else {
                panic!("{name}: {got:?}");
            };
            assert_eq!((next, *gain), (&path(name), want), "{name}: prefetch");
            app.now = None;
        }
    }
}
