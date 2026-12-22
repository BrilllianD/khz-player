use super::*;
use crate::audio::{Command, LoadToken, SpeedMode};
use crate::library::ReplayGain;

/// Which backend plays the current track.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Backend {
    #[default]
    Engine,
    Video,
}

/// `Video` only when the file has a video track, video is enabled and libmpv works.
pub fn backend_for(has_video: bool, video_enabled: bool, video_available: bool) -> Backend {
    if has_video && video_enabled && video_available {
        Backend::Video
    } else {
        Backend::Engine
    }
}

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

/// App side of the engine's load tokens (contract C1). A token is issued per
/// `t_load`/`t_resume` and per announced successor; the engine echoes it in its
/// events, and an event whose token is no longer current is stale.
pub(super) struct LoadTokens {
    next_token: LoadToken,
    cur_token: LoadToken,
    /// Successors announced since the current track became current. The engine
    /// can advance to one while the app announces the next, so any listed
    /// token is a genuine `Advanced`.
    announced: Vec<(PathBuf, LoadToken)>,
}

impl LoadTokens {
    pub(super) fn new() -> Self {
        Self {
            next_token: 1,
            cur_token: 0,
            announced: Vec::new(),
        }
    }

    fn fresh(&mut self) -> LoadToken {
        let t = self.next_token;
        self.next_token += 1;
        t
    }

    /// A new explicit load: fresh current token, announcements retired.
    pub(super) fn begin(&mut self) -> LoadToken {
        self.cur_token = self.fresh();
        self.announced.clear();
        self.cur_token
    }

    /// Token for a successor announced to the engine; the same path keeps its token.
    pub(super) fn announce(&mut self, path: &Path) -> LoadToken {
        if let Some((_, t)) = self.announced.iter().find(|(p, _)| p == path) {
            return *t;
        }
        let t = self.fresh();
        self.announced.push((path.to_path_buf(), t));
        t
    }

    /// Whether an engine event concerns the current track. An accepted
    /// `Advanced` makes its token current.
    pub(super) fn accept(&mut self, ev: &Event) -> bool {
        match ev {
            Event::Loaded { token, .. }
            | Event::TrackEnded { token }
            | Event::Seeked { token, .. }
            | Event::LoadFailed { token, .. } => *token == self.cur_token,
            Event::Advanced { token, .. } => {
                if self.announced.iter().any(|(_, t)| t == token) {
                    self.cur_token = *token;
                    self.announced.clear();
                    true
                } else {
                    false
                }
            }
            Event::StateChanged(_) | Event::Error { .. } => true,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Handover {
    Resume { play: bool },
    Load,
}

/// How a track moves from mpv to the engine when video is switched off.
fn handover(state: PlayerState, loaded: bool) -> Handover {
    match (loaded, state) {
        (true, PlayerState::Playing) => Handover::Resume { play: true },
        (true, PlayerState::Paused) => Handover::Resume { play: false },
        _ => Handover::Load,
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Reopen {
    /// Leave the engine playing the track.
    Stay,
    /// Hand to mpv: `play` false keeps it paused; `at` is the engine position.
    Resume { at: Duration, play: bool },
    /// Hand to mpv stopped at 0 (engine was stopped).
    Load,
}

/// How a track moves from the engine to mpv when video is switched on.
fn reopen(state: PlayerState, as_video: bool, at: Duration) -> Reopen {
    match (as_video, state) {
        (false, _) => Reopen::Stay,
        (true, PlayerState::Playing) => Reopen::Resume { at, play: true },
        (true, PlayerState::Paused) => Reopen::Resume { at, play: false },
        (true, PlayerState::Stopped) => Reopen::Load,
    }
}

impl App {
    /// Raises the mpv window while a video track is current.
    pub fn show_video(&self) {
        if self.backend == Backend::Video
            && let Some(v) = &self.video
        {
            v.raise();
        }
    }

    /// Settings toggle for video playback. On while the engine owns the track: the current
    /// video track moves to mpv at the same position and state. Off while mpv owns it: the
    /// engine takes the same track over at the same position and state.
    pub fn set_video_enabled(&mut self, on: bool) {
        if self.cfg.video.enabled == on {
            return;
        }
        self.cfg.video.enabled = on;
        self.mark_cfg();
        if on {
            self.reenable_video();
            return;
        }
        if self.backend != Backend::Video {
            return;
        }
        let Some(cur) = &self.video_cur else {
            self.leave_video();
            return;
        };
        let (path, gain, loaded) = (cur.path.clone(), cur.gain, cur.loaded);
        let at = self.position();
        match handover(self.state, loaded) {
            Handover::Resume { play } => {
                self.t_resume(path, at, gain);
                if play {
                    self.t_play();
                }
            }
            Handover::Load => self.t_load(path, false, gain),
        }
    }

    /// Hands the engine's current video track to mpv at the engine position, keeping the
    /// playing or paused state. A stopped track loads into mpv stopped at 0.
    fn reenable_video(&mut self) {
        if self.backend != Backend::Engine {
            return;
        }
        let Some((path, gain)) = self
            .now_track
            .as_ref()
            .map(|t| (t.path.clone(), t.replay_gain))
        else {
            return;
        };
        match reopen(self.state, self.plays_as_video(&path), self.position()) {
            Reopen::Stay => {}
            Reopen::Resume { at, play } => {
                if !self.ensure_video() {
                    return;
                }
                self.tokens.begin();
                let initial = if play {
                    PlayerState::Playing
                } else {
                    PlayerState::Paused
                };
                self.load_video(path, play, at, gain, initial);
            }
            Reopen::Load => {
                if !self.ensure_video() {
                    return;
                }
                self.tokens.begin();
                self.load_video(path, false, Duration::ZERO, gain, PlayerState::Stopped);
            }
        }
    }

    /// True when `path` plays in the mpv window. Never creates the player.
    pub(super) fn plays_as_video(&self, path: &Path) -> bool {
        let usable = self.cfg.video.enabled && self.video_error.is_none();
        backend_for(
            usable && tags::has_video(path),
            self.cfg.video.enabled,
            self.video_error.is_none(),
        ) == Backend::Video
    }

    /// Picks the backend for `path`, creating the player when needed.
    fn route(&mut self, path: &Path) -> Backend {
        if self.plays_as_video(path) && self.ensure_video() {
            Backend::Video
        } else {
            Backend::Engine
        }
    }

    fn ensure_video(&mut self) -> bool {
        if self.video.is_some() {
            return true;
        }
        match VideoPlayer::new(self.ctx.clone()) {
            Ok(v) => {
                v.set_volume(self.cfg.volume, self.sleep_gain);
                v.set_device(self.cfg.output_device.as_deref());
                self.video = Some(v);
                true
            }
            Err(e) => {
                self.toast(format!(
                    "Video playback unavailable ({e:#}), playing video files as audio"
                ));
                self.video_error = Some(format!("{e:#}"));
                false
            }
        }
    }

    /// Drops the player (closing its window) and hands over to the engine.
    fn leave_video(&mut self) {
        self.video = None;
        self.video_cur = None;
        self.backend = Backend::Engine;
        // The engine was stopped by load_video and may emit no StateChanged
        // (a failed load), so do not keep the video's state.
        self.set_state(PlayerState::Stopped);
    }

    /// Switches to mpv for a new track and loads it.
    fn load_video(
        &mut self,
        path: PathBuf,
        play: bool,
        at: Duration,
        gain: ReplayGain,
        initial: PlayerState,
    ) {
        if self.backend == Backend::Engine {
            self.audio.send(Command::Stop);
            self.audio.send(Command::PrefetchNext(None));
        }
        self.backend = Backend::Video;
        if let Some(v) = &self.video {
            v.set_speed(self.cfg.speed, self.cfg.speed_mode == SpeedMode::Tempo);
            v.load(&path, play, at);
        }
        self.video_cur = Some(VideoCur {
            path,
            gain,
            loaded: true,
            play,
            initial,
        });
    }

    pub fn backend(&self) -> Backend {
        self.backend
    }

    pub fn video_error(&self) -> Option<&str> {
        self.video_error.as_deref()
    }

    /// Track info for a video track, from the library or tags.
    pub(super) fn video_track_info(&self, path: &Path) -> TrackInfo {
        let t = self.track_for(path);
        TrackInfo {
            path: path.to_path_buf(),
            sample_rate: t.sample_rate.unwrap_or(0),
            channels: t.channels.map_or(2, usize::from),
            duration: t.duration(),
            kbps: None,
            codec: "video".into(),
        }
    }

    /// Resume playback of the loaded track.
    pub fn t_play(&mut self) {
        if self.backend != Backend::Video {
            self.audio.send(Command::Play);
            return;
        }
        let Some(cur) = &self.video_cur else { return };
        match self.state {
            PlayerState::Playing => {
                if let Some(v) = &self.video {
                    v.seek(Duration::ZERO);
                }
            }
            PlayerState::Paused => {
                if let Some(v) = &self.video {
                    v.play();
                }
            }
            PlayerState::Stopped => {
                if cur.loaded {
                    if let Some(v) = &self.video {
                        v.play();
                    }
                } else {
                    let (path, gain) = (cur.path.clone(), cur.gain);
                    self.t_load(path, true, gain);
                }
            }
        }
    }

    /// Pause playback.
    pub fn t_pause(&mut self) {
        if self.backend != Backend::Video {
            self.audio.send(Command::Pause);
        } else if self.state == PlayerState::Playing
            && let Some(v) = &self.video
        {
            v.pause();
        }
    }

    /// Stop playback and unload the track.
    pub fn t_stop(&mut self) {
        if self.backend != Backend::Video {
            self.audio.send(Command::Stop);
            return;
        }
        let Some(cur) = &mut self.video_cur else {
            return;
        };
        cur.loaded = false;
        if let Some(v) = &self.video {
            v.stop();
        }
        // mpv sends no event for a stop.
        self.set_state(PlayerState::Stopped);
    }

    /// Seek to an absolute position.
    pub fn t_seek(&mut self, to: Duration) {
        if self.backend != Backend::Video {
            self.audio.send(Command::Seek(to));
        } else if self.video_cur.as_ref().is_some_and(|c| c.loaded)
            && let Some(v) = &self.video
        {
            v.seek(to);
        }
    }

    /// Seek relative to the current position, in milliseconds.
    pub fn t_seek_rel(&mut self, ms: i64) {
        if self.backend != Backend::Video {
            self.audio.send(Command::SeekRelMs(ms));
        } else if self.video_cur.as_ref().is_some_and(|c| c.loaded)
            && let Some(v) = &self.video
        {
            v.seek_rel(ms);
        }
    }

    /// Load a track, playing it at once when `play` is set.
    pub fn t_load(&mut self, path: PathBuf, play: bool, gain: ReplayGain) {
        let token = self.tokens.begin();
        match self.route(&path) {
            Backend::Engine => {
                if self.backend == Backend::Video {
                    self.leave_video();
                }
                self.audio.send(Command::Load {
                    path,
                    play,
                    gain,
                    token,
                });
            }
            Backend::Video => {
                let initial = if play {
                    PlayerState::Playing
                } else {
                    PlayerState::Stopped
                };
                self.load_video(path, play, Duration::ZERO, gain, initial);
            }
        }
    }

    /// Load a track paused at position `at`.
    pub fn t_resume(&mut self, path: PathBuf, at: Duration, gain: ReplayGain) {
        let token = self.tokens.begin();
        match self.route(&path) {
            Backend::Engine => {
                if self.backend == Backend::Video {
                    self.leave_video();
                }
                self.audio.send(Command::Resume {
                    path,
                    at,
                    gain,
                    token,
                });
            }
            Backend::Video => self.load_video(path, false, at, gain, PlayerState::Paused),
        }
    }

    /// Tell the engine which track to prefetch for gapless playback (engine only).
    pub fn t_prefetch(&mut self, next: Option<(PathBuf, ReplayGain)>) {
        let next = next.map(|(p, g)| {
            let token = self.tokens.announce(&p);
            (p, g, token)
        });
        self.audio.send(Command::PrefetchNext(next));
    }

    /// Current playback position.
    pub fn position(&self) -> Duration {
        match (&self.video, self.backend) {
            (Some(v), Backend::Video) => v.position(),
            _ => self.audio.position(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handover_rules() {
        use PlayerState::*;
        assert_eq!(handover(Playing, true), Handover::Resume { play: true });
        assert_eq!(handover(Paused, true), Handover::Resume { play: false });
        assert_eq!(handover(Stopped, true), Handover::Load);
        assert_eq!(handover(Playing, false), Handover::Load);
        assert_eq!(handover(Paused, false), Handover::Load);
        assert_eq!(handover(Stopped, false), Handover::Load);
    }

    #[test]
    fn reopen_rules() {
        use PlayerState::*;
        let at = Duration::from_millis(83_250);
        assert_eq!(reopen(Playing, true, at), Reopen::Resume { at, play: true });
        assert_eq!(reopen(Paused, true, at), Reopen::Resume { at, play: false });
        assert_eq!(reopen(Stopped, true, at), Reopen::Load);
        assert_eq!(reopen(Playing, false, at), Reopen::Stay);
        assert_eq!(reopen(Paused, false, at), Reopen::Stay);
        assert_eq!(reopen(Stopped, false, at), Reopen::Stay);
    }

    fn row_list(paths: &[&str], current: usize) -> crate::playlist::Playlist {
        let mut pl = crate::playlist::Playlist::new("t");
        pl.add(
            paths
                .iter()
                .map(|p| crate::library::Track::from_path(PathBuf::from(p))),
        );
        pl.set_current(current);
        pl
    }

    fn ended(token: LoadToken) -> Event {
        Event::TrackEnded { token }
    }

    fn adv(p: &str, token: LoadToken) -> Event {
        let info = crate::audio::decoder::TrackInfo {
            path: p.into(),
            sample_rate: 0,
            channels: 2,
            duration: None,
            kbps: None,
            codec: String::new(),
        };
        Event::Advanced { info, token }
    }

    /// The `on_track_end` path: a stale event must not advance or eat `stop_after`.
    fn feed_end(
        tokens: &mut LoadTokens,
        ev: &Event,
        stop_after: &mut bool,
        pl: &mut crate::playlist::Playlist,
    ) {
        if tokens.accept(ev) {
            super::super::playback::advance_after_end(
                stop_after,
                pl,
                crate::playlist::Repeat::Off,
                false,
                super::super::playback::Sleep::Off,
            );
        }
    }

    #[test]
    fn stale_track_end_keeps_picked_row() {
        let rows = ["/m/0", "/m/1", "/m/2", "/m/3", "/m/4", "/m/5", "/m/6"];
        // Second round: row 5 holds row 2's path.
        let dup = ["/m/0", "/m/1", "/m/2", "/m/3", "/m/4", "/m/2", "/m/6"];
        for list in [rows, dup] {
            let mut tokens = LoadTokens::new();
            let mut pl = row_list(&list, 2);
            let t1 = tokens.begin();
            pl.set_current(5);
            tokens.begin();
            let mut stop_after = true;
            feed_end(&mut tokens, &ended(t1), &mut stop_after, &mut pl);
            assert_eq!(pl.current, Some(5));
            assert!(stop_after);
        }
    }

    #[test]
    fn stale_advanced_and_load_failed_dropped() {
        let mut tokens = LoadTokens::new();
        let t1 = tokens.begin();
        let t2 = tokens.announce(Path::new("/m/b"));
        let t3 = tokens.begin();
        let failed = Event::LoadFailed {
            path: "/m/x".into(),
            msg: String::new(),
            play: true,
            token: t1,
        };
        let seeked = Event::Seeked {
            pos: Duration::ZERO,
            token: t1,
        };
        assert!(!tokens.accept(&adv("/m/b", t2)));
        assert!(!tokens.accept(&failed));
        assert!(!tokens.accept(&seeked));
        assert!(!tokens.accept(&Event::Loaded {
            info: loaded_info(),
            token: t1
        }));
        assert!(tokens.accept(&Event::Loaded {
            info: loaded_info(),
            token: t3
        }));
    }

    fn loaded_info() -> crate::audio::decoder::TrackInfo {
        match adv("/m/a", 0) {
            Event::Advanced { info, .. } => info,
            _ => unreachable!(),
        }
    }

    #[test]
    fn advanced_follows_announced_successor() {
        let mut tokens = LoadTokens::new();
        let cur = tokens.begin();
        let (b, c) = (Path::new("/m/b"), Path::new("/m/c"));
        let tb = tokens.announce(b);
        assert_eq!(tokens.announce(b), tb);
        let tc = tokens.announce(c);
        assert_ne!(tb, tc);
        assert_eq!(tokens.announce(b), tb);
        assert!(tokens.accept(&adv("/m/b", tb)));
        assert!(tokens.accept(&ended(tb)));
        assert!(!tokens.accept(&ended(cur)));
        assert!(!tokens.accept(&adv("/m/c", tc)));
        assert!(tokens.announced.is_empty());
    }

    #[test]
    fn video_only_when_all_three() {
        for bits in 0..8u8 {
            let (a, b, c) = (bits & 1 != 0, bits & 2 != 0, bits & 4 != 0);
            let want = if a && b && c {
                Backend::Video
            } else {
                Backend::Engine
            };
            assert_eq!(backend_for(a, b, c), want, "{a} {b} {c}");
        }
    }

    #[test]
    fn stop_on_engine_sends_stop_only() {
        let mut cfg = crate::config::Config::default();
        cfg.video.enabled = false;
        let (mut app, ports) = App::for_test(cfg, None);
        assert_eq!(app.backend, Backend::Engine);
        assert!(app.video_cur.is_none());
        app.state = PlayerState::Playing;

        app.t_stop();
        let got: Vec<Command> = ports.commands.try_iter().collect();
        assert!(matches!(got[..], [Command::Stop]), "{got:?}");
        assert!(ports.mpris.try_recv().is_err());
        // The engine's `StateChanged` sets the state.
        assert_eq!(app.state, PlayerState::Playing);
    }
}
