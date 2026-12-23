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

/// Answer of one video probe job.
#[derive(Debug)]
pub(super) struct Probed(pub(super) bool);

impl crate::job::Terminal for Probed {
    fn is_terminal(&self) -> bool {
        true
    }
}

/// What a running probe was started for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Purpose {
    /// The parked load, resume or reenable.
    Current,
    /// The gapless successor.
    Prefetch,
}

/// A request parked until the probe of its path answers.
#[derive(Debug)]
pub(super) enum Deferred {
    Load {
        path: PathBuf,
        play: bool,
        gain: ReplayGain,
    },
    Resume {
        path: PathBuf,
        at: Duration,
        gain: ReplayGain,
    },
    Reenable {
        path: PathBuf,
    },
}

impl Deferred {
    fn path(&self) -> &Path {
        match self {
            Self::Load { path, .. } | Self::Resume { path, .. } | Self::Reenable { path } => path,
        }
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
        // The answer of a parked request's probe no longer matters: dispatch it now. It is
        // newer than any track mpv holds, so there is nothing to hand over.
        match self.deferred.take() {
            Some(Deferred::Load { path, play, gain }) => return self.t_load(path, play, gain),
            Some(Deferred::Resume { path, at, gain }) => return self.t_resume(path, at, gain),
            Some(Deferred::Reenable { .. }) | None => {}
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
        let Some(as_video) = self.plays_as_video(&path) else {
            // A parked load already routes with the new setting.
            if self.deferred.is_none() {
                self.deferred = Some(Deferred::Reenable { path });
                self.start_probes();
            }
            return;
        };
        match reopen(self.state, as_video, self.position()) {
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

    /// Whether `path` plays in the mpv window; `None` while it is not probed yet. The caller
    /// parks its request and calls `start_probes`. Never creates the player.
    pub(super) fn plays_as_video(&mut self, path: &Path) -> Option<bool> {
        if !self.cfg.video.enabled || self.video_error.is_some() {
            return Some(false);
        }
        let &has_video = self.video_probe.get(path)?;
        let backend = backend_for(
            has_video,
            self.cfg.video.enabled,
            self.video_error.is_none(),
        );
        Some(backend == Backend::Video)
    }

    /// Starts the probes that the parked request and the gapless successor wait for, at most
    /// one in flight per purpose. A blocking probe cannot be cancelled, so a newer path waits
    /// until the running one returns; the superseded answer still fills the cache.
    pub(super) fn start_probes(&mut self) {
        let wanted = [
            (
                Purpose::Current,
                self.deferred.as_ref().map(|d| d.path().to_path_buf()),
            ),
            (Purpose::Prefetch, self.prefetch_wait.clone()),
        ];
        for (purpose, path) in wanted {
            let Some(path) = path else { continue };
            if self
                .probes
                .iter()
                .any(|(q, p, _)| *q == purpose || *p == path)
            {
                continue;
            }
            let p = path.clone();
            let job = crate::job::spawn("khz-probe", self.ctx.clone(), move |sink, _| {
                sink.send(Probed(tags::has_video(&p)));
            });
            self.probes.push((purpose, path, job));
        }
    }

    /// Collects the finished probes. A lost one answers "no video", as a probe error does.
    pub(super) fn handle_probe_events(&mut self) {
        let mut answers = Vec::new();
        self.probes.retain_mut(|(_, path, job)| {
            for ev in job.poll() {
                let has_video = match ev {
                    Poll::Event(Probed(v)) => v,
                    Poll::Lost => false,
                };
                answers.push((path.clone(), has_video));
            }
            !job.is_finished()
        });
        if answers.is_empty() {
            return;
        }
        for (path, has_video) in answers {
            self.on_probed(path, has_video);
        }
        self.start_probes();
    }

    /// Caches the answer and replays whatever waited for it.
    pub(super) fn on_probed(&mut self, path: PathBuf, has_video: bool) {
        self.video_probe.insert(path.clone(), has_video);
        if self.deferred.as_ref().is_some_and(|d| d.path() == path) {
            match self.deferred.take() {
                Some(Deferred::Load { path, play, gain }) => self.t_load(path, play, gain),
                Some(Deferred::Resume { path, at, gain }) => self.t_resume(path, at, gain),
                Some(Deferred::Reenable { .. }) => self.reenable_video(),
                None => {}
            }
        }
        if self.prefetch_wait.as_deref() == Some(path.as_path()) {
            self.prefetch_wait = None;
            self.refresh_prefetch();
        }
    }

    /// Picks the backend for `path`, creating the player when needed; `None` while probing.
    fn route(&mut self, path: &Path) -> Option<Backend> {
        Some(if self.plays_as_video(path)? && self.ensure_video() {
            Backend::Video
        } else {
            Backend::Engine
        })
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
        if let Some(Deferred::Load { play, .. }) = &mut self.deferred {
            *play = true;
        }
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
                } else if !matches!(self.deferred, Some(Deferred::Load { .. })) {
                    // A reload here would replace the newer track that waits for its probe.
                    let (path, gain) = (cur.path.clone(), cur.gain);
                    self.t_load(path, true, gain);
                }
            }
        }
    }

    /// Pause playback.
    pub fn t_pause(&mut self) {
        if let Some(Deferred::Load { play, .. }) = &mut self.deferred {
            *play = false;
        }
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
        self.deferred = None;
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
        let Some(backend) = self.route(&path) else {
            self.deferred = Some(Deferred::Load { path, play, gain });
            self.start_probes();
            return;
        };
        self.deferred = None;
        match backend {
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
        let Some(backend) = self.route(&path) else {
            self.deferred = Some(Deferred::Resume { path, at, gain });
            self.start_probes();
            return;
        };
        self.deferred = None;
        match backend {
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

    fn probe_path(name: &str) -> PathBuf {
        PathBuf::from("/nonexistent/khz-probe").join(name)
    }

    fn video_app() -> (App, crate::app::TestPorts) {
        App::for_test(crate::config::Config::default(), None)
    }

    fn load(app: &mut App, name: &str) {
        app.t_load(probe_path(name), true, ReplayGain::default());
    }

    fn sent(ports: &crate::app::TestPorts) -> Vec<Command> {
        ports.commands.try_iter().collect()
    }

    fn assert_one_load(got: &[Command], name: &str) {
        let want = probe_path(name);
        assert!(
            matches!(got, [Command::Load { path, play: true, .. }] if *path == want),
            "{got:?}"
        );
    }

    #[test]
    fn miss_defers_load_until_probed() {
        let (mut app, ports) = video_app();
        let a = probe_path("a.mkv");
        load(&mut app, "a.mkv");
        let got = sent(&ports);
        assert!(got.is_empty(), "{got:?}");
        assert!(matches!(&app.deferred, Some(Deferred::Load { path, .. }) if *path == a));
        assert!(app.probes.iter().any(|(_, p, _)| *p == a));

        app.on_probed(a.clone(), false);
        assert_one_load(&sent(&ports), "a.mkv");
        assert!(app.deferred.is_none());
        assert_eq!(app.video_probe.get(&a), Some(&false));

        let r = probe_path("r.mkv");
        let at = Duration::from_secs(7);
        app.t_resume(r.clone(), at, ReplayGain::default());
        let got = sent(&ports);
        assert!(got.is_empty(), "{got:?}");
        app.on_probed(r.clone(), false);
        let got = sent(&ports);
        assert!(
            matches!(&got[..], [Command::Resume { path, at: t, .. }] if *path == r && *t == at),
            "{got:?}"
        );
        assert!(app.deferred.is_none());
    }

    #[test]
    fn hit_routes_without_probe() {
        let (mut app, ports) = video_app();
        app.video_probe.insert(probe_path("b.flac"), false);
        load(&mut app, "b.flac");
        assert_one_load(&sent(&ports), "b.flac");
        assert!(app.probes.is_empty());
    }

    #[test]
    fn disabled_video_never_probes() {
        let mut cfg = crate::config::Config::default();
        cfg.video.enabled = false;
        let (mut off, off_ports) = App::for_test(cfg, None);
        let (mut broken, broken_ports) = video_app();
        broken.video_error = Some("test".into());
        for (app, ports) in [(&mut off, off_ports), (&mut broken, broken_ports)] {
            load(app, "a.mkv");
            assert_one_load(&sent(&ports), "a.mkv");
            assert!(app.probes.is_empty());
        }
    }

    #[test]
    fn stop_and_toggle_drop_deferred() {
        let (mut app, ports) = video_app();
        let (a, c) = (probe_path("a.mkv"), probe_path("c.mkv"));
        load(&mut app, "a.mkv");
        app.t_stop();
        sent(&ports);
        app.on_probed(a.clone(), false);
        let got = sent(&ports);
        assert!(got.is_empty(), "{got:?}");

        let (mut app, ports) = video_app();
        load(&mut app, "a.mkv");
        load(&mut app, "c.mkv");
        app.on_probed(a.clone(), false);
        let got = sent(&ports);
        assert!(got.is_empty(), "{got:?}");
        app.on_probed(c, false);
        assert_one_load(&sent(&ports), "c.mkv");

        app.deferred = Some(Deferred::Reenable { path: a });
        app.set_video_enabled(false);
        assert!(app.deferred.is_none());
    }

    #[test]
    fn probe_job_fills_cache() {
        let (mut app, ports) = video_app();
        let real = probe_path("real.mkv");
        load(&mut app, "real.mkv");
        for _ in 0..400 {
            app.handle_probe_events();
            if app.video_probe.contains_key(&real) {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(app.video_probe.get(&real), Some(&false));
        assert!(app.probes.is_empty());
        assert_one_load(&sent(&ports), "real.mkv");
    }

    /// Video on, gapless, the engine on `cur.flac` with `next` the following row.
    fn prefetch_app(next: &str) -> (App, crate::app::TestPorts) {
        let (mut app, ports) = video_app();
        let cur = probe_path("cur.flac");
        let mut pl = crate::playlist::Playlist::new("t");
        pl.tracks.extend(
            [cur.clone(), probe_path(next)]
                .into_iter()
                .map(crate::library::Track::from_path),
        );
        pl.set_current(0);
        app.playlists = vec![pl];
        app.active = 0;
        app.playing_list = 0;
        app.now = Some(crate::audio::decoder::TrackInfo {
            path: cur,
            sample_rate: 48_000,
            channels: 2,
            duration: None,
            kbps: None,
            codec: String::new(),
        });
        assert_eq!(app.backend, Backend::Engine);
        assert!(app.cfg.video.enabled && app.cfg.gapless);
        (app, ports)
    }

    fn assert_no_successor(got: &[Command]) {
        assert!(matches!(got, [Command::PrefetchNext(None)]), "{got:?}");
    }

    fn assert_successor(got: &[Command], name: &str) {
        let want = probe_path(name);
        assert!(
            matches!(got, [Command::PrefetchNext(Some((p, _, _)))] if *p == want),
            "{got:?}"
        );
    }

    /// A known video never reaches the engine, known audio does, and an unprobed file
    /// reaches nothing until its answer.
    #[test]
    fn routing_on_probe_hit_and_miss() {
        for (next, cached) in [
            ("v.mkv", Some(true)),
            ("a.flac", Some(false)),
            ("u.mkv", None),
        ] {
            let (mut app, ports) = prefetch_app(next);
            let path = probe_path(next);
            if let Some(has_video) = cached {
                app.video_probe.insert(path.clone(), has_video);
            }
            app.refresh_prefetch();
            let got = sent(&ports);
            match cached {
                Some(true) => {
                    assert_no_successor(&got);
                    assert_eq!(app.plays_as_video(&path), Some(true));
                }
                Some(false) => assert_successor(&got, next),
                None => {
                    assert_no_successor(&got);
                    assert_eq!(app.prefetch_wait.as_ref(), Some(&path));

                    app.on_probed(path.clone(), true);
                    let got = sent(&ports);
                    assert!(
                        !got.iter()
                            .any(|c| matches!(c, Command::PrefetchNext(Some(_)))),
                        "{got:?}"
                    );

                    let (mut app, ports) = prefetch_app(next);
                    app.refresh_prefetch();
                    assert_no_successor(&sent(&ports));
                    app.on_probed(path, false);
                    assert_successor(&sent(&ports), next);
                }
            }
        }

        // A known video with mpv unavailable falls back to audio in the engine. With mpv
        // available only the answer is checked: `t_load` would open its window.
        let (mut app, ports) = video_app();
        let v = probe_path("v.mkv");
        app.video_probe.insert(v.clone(), true);
        assert_eq!(app.plays_as_video(&v), Some(true));
        app.video_error = Some("test".into());
        load(&mut app, "v.mkv");
        assert_one_load(&sent(&ports), "v.mkv");

        let (mut app, ports) = video_app();
        load(&mut app, "u.mkv");
        let got = sent(&ports);
        assert!(got.is_empty(), "{got:?}");
        app.on_probed(probe_path("u.mkv"), false);
        assert_one_load(&sent(&ports), "u.mkv");
    }

    fn probed_paths(app: &App) -> Vec<PathBuf> {
        app.probes.iter().map(|(_, p, _)| p.clone()).collect()
    }

    fn poll_probes_until_cached(app: &mut App, path: &Path) {
        for _ in 0..400 {
            app.handle_probe_events();
            if app.video_probe.contains_key(path) {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("no answer for {path:?}");
    }

    #[test]
    fn parked_request_announces_no_successor() {
        for resume in [false, true] {
            let (mut app, ports) = prefetch_app("a.flac");
            app.video_probe.insert(probe_path("a.flac"), false);
            if resume {
                app.t_resume(probe_path("z.mkv"), Duration::ZERO, ReplayGain::default());
            } else {
                load(&mut app, "z.mkv");
            }
            sent(&ports);
            app.refresh_prefetch();
            assert_no_successor(&sent(&ports));
        }
    }

    #[test]
    fn pause_and_play_reach_the_parked_load() {
        for (presses, want) in [("pause", false), ("pause play", true)] {
            let (mut app, ports) = video_app();
            load(&mut app, "a.mkv");
            for press in presses.split(' ') {
                match press {
                    "pause" => app.t_pause(),
                    _ => app.t_play(),
                }
            }
            sent(&ports);
            app.on_probed(probe_path("a.mkv"), false);
            let got = sent(&ports);
            assert!(
                matches!(&got[..], [Command::Load { play, .. }] if *play == want),
                "{presses}: {got:?}"
            );
        }
    }

    /// mpv's finished track stays current while the next pick is probed: Play must not
    /// reload it over that pick.
    #[test]
    fn play_keeps_the_parked_load_over_a_finished_video() {
        let (mut app, _ports) = video_app();
        load(&mut app, "new.mkv");
        app.backend = Backend::Video;
        app.state = PlayerState::Stopped;
        app.video_cur = Some(VideoCur {
            path: probe_path("old.mkv"),
            gain: ReplayGain::default(),
            loaded: false,
            play: true,
            initial: PlayerState::Playing,
        });
        app.t_play();
        let new = probe_path("new.mkv");
        assert!(matches!(&app.deferred, Some(Deferred::Load { path, .. }) if *path == new));
    }

    #[test]
    fn disabling_video_dispatches_the_parked_request() {
        let z = probe_path("z.mkv");
        // The last row has mpv holding an older track: no handover of it may follow.
        for (resume, on_video) in [(false, false), (true, false), (false, true)] {
            let (mut app, ports) = video_app();
            if resume {
                app.t_resume(z.clone(), Duration::from_secs(7), ReplayGain::default());
            } else {
                load(&mut app, "z.mkv");
            }
            if on_video {
                app.backend = Backend::Video;
                app.video_cur = Some(VideoCur {
                    path: probe_path("old.mkv"),
                    gain: ReplayGain::default(),
                    loaded: true,
                    play: true,
                    initial: PlayerState::Playing,
                });
            }
            sent(&ports);
            app.set_video_enabled(false);
            let got: Vec<Command> = sent(&ports)
                .into_iter()
                .filter(|c| matches!(c, Command::Load { .. } | Command::Resume { .. }))
                .collect();
            match &got[..] {
                [Command::Load { path, .. }] if !resume => assert_eq!(*path, z),
                [Command::Resume { path, .. }] if resume => assert_eq!(*path, z),
                _ => panic!("{resume} {on_video}: {got:?}"),
            }
            assert!(app.deferred.is_none());
            assert_eq!(app.backend, Backend::Engine);

            app.on_probed(z.clone(), false);
            let got = sent(&ports);
            assert!(got.is_empty(), "{got:?}");
        }
    }

    #[test]
    fn rapid_misses_probe_one_at_a_time() {
        let (mut app, ports) = video_app();
        let (a, b, c) = (
            probe_path("a.mkv"),
            probe_path("b.mkv"),
            probe_path("c.mkv"),
        );
        load(&mut app, "a.mkv");
        load(&mut app, "b.mkv");
        load(&mut app, "c.mkv");
        assert_eq!(probed_paths(&app), std::slice::from_ref(&a));

        poll_probes_until_cached(&mut app, &a);
        assert_eq!(probed_paths(&app), std::slice::from_ref(&c));
        let got = sent(&ports);
        assert!(got.is_empty(), "{got:?}");

        poll_probes_until_cached(&mut app, &c);
        assert_one_load(&sent(&ports), "c.mkv");
        assert!(app.probes.is_empty());
        assert!(!app.video_probe.contains_key(&b));
    }

    /// The gapless successor has its own slot: a running probe for it does not hold back
    /// the current request.
    #[test]
    fn prefetch_and_current_probe_side_by_side() {
        let (mut app, _ports) = prefetch_app("next.mkv");
        app.refresh_prefetch();
        load(&mut app, "pick.mkv");
        assert_eq!(
            probed_paths(&app),
            [probe_path("next.mkv"), probe_path("pick.mkv")]
        );
    }
}
