use super::player::{EnginePlayer, MpvPlayer, Play, Player};
use super::*;
use crate::audio::{Command, LoadToken, SpeedMode};
use crate::library::ReplayGain;

pub(super) use super::player::VideoCur;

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

/// How long a request waits for a probe before it plays as audio.
pub(super) const PROBE_DEADLINE: Duration = Duration::from_secs(5);

/// How many unanswered probes are kept before unknown files are no longer probed.
pub(super) const MAX_HUNG: usize = 4;

/// Unanswered probe threads in all: running, superseded and hung.
const MAX_PROBES: usize = MAX_HUNG + 1;

/// How many stuck mpv cores are kept before no new one is created.
const MAX_STUCK_VIDEOS: usize = 4;

/// Why a video that needs a new mpv is not opened.
fn video_refusal() -> String {
    format!(
        "not opened, {MAX_STUCK_VIDEOS} videos still wait for a disk or network mount that does \
         not answer"
    )
}

/// Moves the answer of `job`, when there is one, into `answers`; `false` once it is finished.
fn poll_probe(path: &Path, job: &mut Job<Probed>, answers: &mut Vec<(PathBuf, bool)>) -> bool {
    for ev in job.poll() {
        let has_video = match ev {
            Poll::Event(Probed(v)) => v,
            Poll::Lost => false,
        };
        answers.push((path.to_path_buf(), has_video));
    }
    !job.is_finished()
}

/// Answer of one video probe job.
#[derive(Debug)]
pub(super) struct Probed(pub(super) bool);

impl crate::job::Terminal for Probed {
    fn is_terminal(&self) -> bool {
        true
    }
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
        play: bool,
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
        let successor_waits = self.prefetch_wait.take().is_some();
        match self.deferred.take() {
            Some(Deferred::Load { path, play, gain }) => return self.t_load(path, play, gain),
            Some(Deferred::Resume {
                path,
                at,
                gain,
                play,
            }) => return self.resume(path, at, gain, play),
            Some(Deferred::Reenable { .. }) | None => {}
        }
        // Routing no longer depends on the successor's probe: announce it now.
        if successor_waits {
            self.refresh_prefetch();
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
                self.listening.continues = true;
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
        // The shown track is the previous one; a new load token would lose the pick.
        if self.opening.is_some() && !self.pick_parked() {
            return;
        }
        let Some((path, gain)) = self.now_track.as_ref().map(|t| (t.path.clone(), t.gain())) else {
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
        let how = reopen(self.state, as_video, self.position());
        // The sound goes on: nothing new was picked.
        if how != Reopen::Stay && self.video_is_full() {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            self.toast(format!("{name}: {}", video_refusal()));
            return;
        }
        match how {
            Reopen::Stay => {}
            Reopen::Resume { at, play } => {
                if !self.ensure_video() {
                    return;
                }
                let token = self.tokens.begin();
                self.resume_on(Backend::Video, path, at, gain, play, token);
                self.listening.continues = true;
            }
            Reopen::Load => {
                if !self.ensure_video() {
                    return;
                }
                let token = self.tokens.begin();
                self.load_on(Backend::Video, path, false, gain, token);
            }
        }
    }

    /// Whether `path`, when the cache has no answer for it, plays as audio without a probe:
    /// its probe is unanswered, or `MAX_HUNG` probes are and none is running for it. A probe
    /// still within its deadline is waited for.
    fn plays_unprobed(&self, path: &Path) -> bool {
        self.hung.iter().any(|(p, _)| p == path)
            || (self.hung.len() >= MAX_HUNG && !self.probes.iter().any(|(p, ..)| p == path))
    }

    /// Whether `path` plays in the mpv window; `None` while it is not probed yet. The caller
    /// parks its request and calls `start_probes`. A path that `plays_unprobed` is audio.
    /// Never creates the player.
    pub(super) fn plays_as_video(&mut self, path: &Path) -> Option<bool> {
        if !self.cfg.video.enabled || self.video_error.is_some() {
            return Some(false);
        }
        let Some(&has_video) = self.video_probe.get(path) else {
            return self.plays_unprobed(path).then_some(false);
        };
        let backend = backend_for(
            has_video,
            self.cfg.video.enabled,
            self.video_error.is_none(),
        );
        Some(backend == Backend::Video)
    }

    /// Starts the probes that the parked request and the gapless successor wait for, one per
    /// path and at most `MAX_PROBES` unanswered in all. A blocking probe cannot be cancelled, so
    /// a superseded one keeps its place until it answers or expires (`expire_probes`); its
    /// answer still fills the cache.
    pub(super) fn start_probes(&mut self) {
        // The pick comes first: it gets the last free slot.
        let wanted = [
            self.deferred.as_ref().map(|d| d.path().to_path_buf()),
            self.prefetch_wait.clone(),
        ];
        for path in wanted.into_iter().flatten() {
            if self.probes.iter().any(|(p, ..)| *p == path) {
                continue;
            }
            if self.probes.len() + self.hung.len() >= MAX_PROBES {
                break;
            }
            // Before the spawn: the job's own repaint request must not come first.
            self.ctx.request_repaint_after(self.probe_deadline);
            let job = self.spawn_probe(&path);
            self.probes.push((path, Instant::now(), job));
        }
    }

    /// Asks on a thread of its own whether `path` has video.
    fn spawn_probe(&mut self, path: &Path) -> Job<Probed> {
        #[cfg(test)]
        if let Some(fakes) = &mut self.fake_probes {
            let (tx, job) = crate::job::fake();
            fakes.push((path.to_path_buf(), tx));
            return job;
        }
        let path = path.to_path_buf();
        crate::job::spawn("khz-probe", self.ctx.clone(), move |sink, _| {
            sink.send(Probed(tags::has_video(&path)));
        })
    }

    /// Collects the finished probes, the expired ones in `hung` included. A lost one answers
    /// "no video", as a probe error does. A late answer only counts from the next start of
    /// its track; a late "has video" also has the successor chosen again.
    pub(super) fn handle_probe_events(&mut self) {
        let mut answers = Vec::new();
        self.probes
            .retain_mut(|(path, _, job)| poll_probe(path, job, &mut answers));
        let mut late = Vec::new();
        self.hung
            .retain_mut(|(path, job)| poll_probe(path, job, &mut late));
        let late_video = late.iter().any(|&(_, has_video)| has_video);
        answers.append(&mut late);
        // All cached first: one answer can choose a successor whose answer is next.
        self.video_probe.extend(answers.iter().cloned());
        let answered = !answers.is_empty();
        for (path, has_video) in answers {
            self.on_probed(path, has_video);
        }
        if late_video {
            self.refresh_prefetch();
        }
        if self.expire_probes() || answered {
            self.start_probes();
        }
    }

    /// Gives up on every probe older than `probe_deadline` and returns whether there was one.
    /// A blocked open cannot be cancelled, so its thread is leaked and its path is remembered
    /// in `hung`. A parked request that now `plays_unprobed` plays through the engine, and a
    /// successor that does is announced.
    fn expire_probes(&mut self) -> bool {
        let mut expired = false;
        for (path, started, job) in std::mem::take(&mut self.probes) {
            let left = self.probe_deadline.saturating_sub(started.elapsed());
            if left.is_zero() {
                self.hung.push((path, job));
                expired = true;
            } else {
                // egui may wake a little early, so ask again.
                self.ctx.request_repaint_after(left);
                self.probes.push((path, started, job));
            }
        }
        if !expired {
            return false;
        }
        if self
            .deferred
            .as_ref()
            .is_some_and(|d| self.plays_unprobed(d.path()))
        {
            self.replay_parked();
        }
        if self
            .prefetch_wait
            .as_deref()
            .is_some_and(|p| self.plays_unprobed(p))
        {
            self.prefetch_wait = None;
            // Choose again: stop-after-current or the list may have changed meanwhile.
            self.refresh_prefetch();
        }
        true
    }

    /// Dispatches the parked request again, now that its backend is known.
    fn replay_parked(&mut self) {
        match self.deferred.take() {
            Some(Deferred::Load { path, play, gain }) => self.t_load(path, play, gain),
            Some(Deferred::Resume {
                path,
                at,
                gain,
                play,
            }) => self.resume(path, at, gain, play),
            Some(Deferred::Reenable { .. }) => self.reenable_video(),
            None => {}
        }
    }

    /// Caches the answer and replays whatever waited for it.
    pub(super) fn on_probed(&mut self, path: PathBuf, has_video: bool) {
        self.video_probe.insert(path.clone(), has_video);
        if self.deferred.as_ref().is_some_and(|d| d.path() == path) {
            self.replay_parked();
        }
        if self.prefetch_wait.as_deref() == Some(path.as_path()) {
            self.prefetch_wait = None;
            self.refresh_prefetch();
        }
    }

    /// Whether a new mpv is needed and too many stuck ones exist to create it.
    pub(super) fn video_is_full(&self) -> bool {
        self.video.is_none() && self.closer.stuck() >= MAX_STUCK_VIDEOS
    }

    /// Stops at a video that gets no mpv: no skip and no sound-only playback.
    pub(super) fn refuse_video(&mut self, path: &Path) {
        // Drops a parked pick too.
        self.t_stop();
        // The engine reports its stop only later, and Play would revive its track until then.
        self.set_state(PlayerState::Stopped);
        // The record of an older video, given up before: turning video off would load it.
        if self.video_cur.as_ref().is_some_and(|c| c.path != path) {
            self.video_cur = None;
        }
        self.on_load_failed(path, video_refusal(), false);
    }

    /// Picks the backend for `path`, creating the player when needed; `None` while probing.
    fn route(&mut self, path: &Path) -> Option<Backend> {
        Some(if self.plays_as_video(path)? && self.ensure_video() {
            Backend::Video
        } else {
            Backend::Engine
        })
    }

    pub(super) fn ensure_video(&mut self) -> bool {
        if self.video.is_some() {
            return true;
        }
        match (self.open_video)(self.ctx.clone()) {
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
        // The engine was stopped by switch_to and may emit no StateChanged
        // (a failed load), so do not keep the video's state.
        self.set_state(PlayerState::Stopped);
    }

    /// Drops a player that holds no video, as mpv keeps its window, black, without a file. Not
    /// while a pick waits for its probe: it may be the next video for the same window.
    pub(super) fn close_idle_video(&mut self) {
        let loaded = self.video_cur.as_ref().is_some_and(|c| c.loaded);
        if self.backend == Backend::Video && !loaded && !self.pick_parked() {
            self.video = None;
        }
    }

    /// The player of `b`, borrowing what it drives.
    fn player(&mut self, b: Backend) -> Box<dyn Player + '_> {
        match b {
            Backend::Engine => Box::new(EnginePlayer(&self.audio)),
            Backend::Video => Box::new(self.mpv_player()),
        }
    }

    pub(super) fn mpv_player(&mut self) -> MpvPlayer<'_> {
        MpvPlayer {
            port: self.video.as_deref(),
            cur: &mut self.video_cur,
            speed: self.cfg.speed,
            tempo: self.cfg.speed_mode == SpeedMode::Tempo,
        }
    }

    /// `f` on the engine, then on mpv while it is open.
    pub(super) fn for_each_player(&mut self, mut f: impl FnMut(&mut dyn Player)) {
        f(self.player(Backend::Engine).as_mut());
        if self.video.is_some() {
            f(self.player(Backend::Video).as_mut());
        }
    }

    /// Hands the current track over to `b`, silencing the other backend.
    fn switch_to(&mut self, b: Backend) {
        match (self.backend, b) {
            (Backend::Engine, Backend::Video) => {
                self.audio.send(Command::Stop);
                self.audio.send(Command::PrefetchNext(None));
                self.backend = Backend::Video;
            }
            (Backend::Video, Backend::Engine) => self.leave_video(),
            (Backend::Engine, Backend::Engine) | (Backend::Video, Backend::Video) => {}
        }
    }

    fn load_on(
        &mut self,
        b: Backend,
        path: PathBuf,
        play: bool,
        gain: ReplayGain,
        token: LoadToken,
    ) {
        self.play_left();
        self.switch_to(b);
        self.player(b).load(path, play, gain, token);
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
            sample_rate: t.sample_rate.filter(|r| *r > 0),
            channels: t.channels.map(usize::from).filter(|c| *c > 0),
            duration: t.duration(),
            kbps: None,
            codec: "video".into(),
        }
    }

    /// Whether a picked track waits for its probe.
    pub(super) fn pick_parked(&self) -> bool {
        matches!(
            self.deferred,
            Some(Deferred::Load { .. } | Deferred::Resume { .. })
        )
    }

    /// Resume playback of the loaded track.
    pub fn t_play(&mut self) {
        if let Some(Deferred::Load { play, .. } | Deferred::Resume { play, .. }) =
            &mut self.deferred
        {
            *play = true;
        }
        // The backend still holds the previous track: Play must not revive or restart it.
        // The parked pick starts by itself after its probe.
        if self.pick_parked() {
            return;
        }
        let (backend, state) = (self.backend, self.state);
        if state == PlayerState::Stopped {
            // The engine may reopen its stopped track, which can take as long as a load.
            if backend == Backend::Engine
                && self.opening.is_none()
                && let Some(path) = self.now_track.as_ref().map(|t| t.path.clone())
            {
                self.begin_opening(&path, true);
            }
        }
        let done = self.player(backend).play(state);
        // Only from `Stopped`, so never over a pick that waits for its probe.
        if let Play::Reload { path, gain } = done {
            self.listening.continues = false;
            self.t_load(path, true, gain);
        }
    }

    /// Pause playback.
    pub fn t_pause(&mut self) {
        if let Some(Deferred::Load { play, .. } | Deferred::Resume { play, .. }) =
            &mut self.deferred
        {
            *play = false;
        }
        let (backend, state) = (self.backend, self.state);
        self.player(backend).pause(state);
    }

    /// Stop playback and unload the track.
    pub fn t_stop(&mut self) {
        // Before the clock goes back to 0.
        self.tick_play();
        self.listening.continues = false;
        self.deferred = None;
        self.stop_opening();
        let backend = self.backend;
        let entered = self.player(backend).stop();
        if let Some(state) = entered {
            self.set_state(state);
        }
        self.close_idle_video();
    }

    /// Seek to an absolute position.
    pub fn t_seek(&mut self, to: Duration) {
        self.tick_play();
        self.play_jumped(to);
        let backend = self.backend;
        self.player(backend).seek(to);
    }

    /// Seek relative to the current position, in milliseconds.
    pub fn t_seek_rel(&mut self, ms: i64) {
        self.tick_play();
        let by = Duration::from_millis(ms.unsigned_abs());
        let pos = self.position();
        self.play_jumped(if ms < 0 {
            pos.saturating_sub(by)
        } else {
            pos + by
        });
        let backend = self.backend;
        self.player(backend).seek_rel(ms);
    }

    /// Load a track, playing it at once when `play` is set.
    pub fn t_load(&mut self, path: PathBuf, play: bool, gain: ReplayGain) {
        self.begin_opening(&path, false);
        let token = self.tokens.begin();
        if self.plays_as_video(&path) == Some(true) && self.video_is_full() {
            return self.refuse_video(&path);
        }
        let Some(backend) = self.route(&path) else {
            self.deferred = Some(Deferred::Load { path, play, gain });
            self.start_probes();
            return;
        };
        self.deferred = None;
        self.load_on(backend, path, play, gain, token);
    }

    /// Load a track paused at position `at`.
    pub fn t_resume(&mut self, path: PathBuf, at: Duration, gain: ReplayGain) {
        self.resume(path, at, gain, false);
    }

    /// `t_resume`, then playing when `play` is set (Play pressed while the request was parked).
    fn resume(&mut self, path: PathBuf, at: Duration, gain: ReplayGain, play: bool) {
        self.begin_opening(&path, false);
        let token = self.tokens.begin();
        if self.plays_as_video(&path) == Some(true) && self.video_is_full() {
            return self.refuse_video(&path);
        }
        let Some(backend) = self.route(&path) else {
            self.deferred = Some(Deferred::Resume {
                path,
                at,
                gain,
                play,
            });
            self.start_probes();
            return;
        };
        self.deferred = None;
        self.resume_on(backend, path, at, gain, play, token);
    }

    fn resume_on(
        &mut self,
        b: Backend,
        path: PathBuf,
        at: Duration,
        gain: ReplayGain,
        play: bool,
        token: LoadToken,
    ) {
        self.play_left();
        self.switch_to(b);
        self.player(b).resume(path, at, gain, play, token);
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
    use crate::video::MpvCall;

    /// Leaves `n` closes of `app.closer` stuck; dropping a gate lets one return.
    fn stick(app: &App, n: usize) -> Vec<crossbeam_channel::Sender<()>> {
        (0..n)
            .map(|_| {
                let (gate, wait) = crossbeam_channel::bounded::<()>(0);
                app.closer.close(move || {
                    let _ = wait.recv();
                });
                gate
            })
            .collect()
    }

    fn wait_for_stuck(app: &App, want: usize) {
        let start = Instant::now();
        while app.closer.stuck() != want {
            assert!(start.elapsed() < Duration::from_secs(2), "stuck {want}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// The record of the given-up video must not outlive the refusal of another one: turning
    /// video off would load the dead file into the engine.
    #[test]
    fn a_refused_video_drops_the_record_of_the_older_one() {
        let (mut app, ports) = App::for_test(Config::default(), None);
        app.closer.wait = Duration::from_millis(20);
        let file = |n: &str| PathBuf::from("/nonexistent/khz-full").join(n);
        for name in ["a.mkv", "b.mkv"] {
            app.video_probe.insert(file(name), true);
        }
        app.t_load(file("a.mkv"), true, ReplayGain::default());
        // As after its deadline: mpv is gone and its record stays.
        app.video = None;
        app.set_state(PlayerState::Stopped);
        let _gates = stick(&app, MAX_STUCK_VIDEOS);
        app.t_load(file("b.mkv"), true, ReplayGain::default());
        sent(&ports);
        app.set_video_enabled(false);
        let got: Vec<Command> = sent(&ports)
            .into_iter()
            .filter(|c| matches!(c, Command::Load { .. } | Command::Resume { .. }))
            .collect();
        assert!(got.is_empty(), "{got:?}");
    }

    #[test]
    fn a_new_video_is_refused_while_four_are_stuck() {
        const MSG: &str = "v.mkv: not opened, 4 videos still wait for a disk or network mount \
                           that does not answer";
        let file = |n: &str| PathBuf::from("/nonexistent/khz-full").join(n);
        let setup = |stuck: usize| {
            let (mut app, ports) = App::for_test(Config::default(), None);
            app.closer.wait = Duration::from_millis(20);
            let gates = stick(&app, stuck);
            let mut list = crate::playlist::Playlist::new("t");
            for (name, video) in [
                ("a.mp3", false),
                ("v.mkv", true),
                ("b.mp3", false),
                ("w.mkv", true),
            ] {
                list.add([crate::library::Track::from_path(file(name))]);
                app.video_probe.insert(file(name), video);
            }
            app.playlists = vec![list];
            app.active = 0;
            app.playing_list = 0;
            (app, ports, gates)
        };
        let engine_loads = |ports: &crate::app::TestPorts| -> Vec<Command> {
            let mut got: Vec<_> = ports.commands.try_iter().collect();
            got.retain(|c| {
                matches!(
                    c,
                    Command::Load { .. } | Command::Resume { .. } | Command::Play
                )
            });
            got
        };
        let mpv_loads = |ports: &crate::app::TestPorts| -> Vec<PathBuf> {
            let calls = ports.video.take_calls().into_iter();
            calls
                .filter_map(|c| match c {
                    MpvCall::Load { path, .. } => Some(path),
                    _ => None,
                })
                .collect()
        };
        let toasts =
            |app: &App| -> Vec<String> { app.ui.toasts.iter().map(|t| t.0.clone()).collect() };

        for entry in ["pick", "resume", "parked", "track end"] {
            for stuck in [3, 4] {
                let row = format!("{entry}, {stuck} stuck");
                let (mut app, ports, mut gates) = setup(stuck);
                let (tx, rx) = crossbeam_channel::unbounded();
                app.audio.events = rx;
                // Music plays first.
                app.play_index(0, 0);
                let token = match &engine_loads(&ports)[..] {
                    [Command::Load { token, .. }] => *token,
                    got => panic!("{row}: {got:?}"),
                };
                let mut info = loaded_info();
                info.path = file("a.mp3");
                tx.send(Event::Loaded { info, token }).unwrap();
                tx.send(Event::StateChanged(PlayerState::Playing)).unwrap();
                app.handle_audio_events();
                engine_loads(&ports);

                match entry {
                    "pick" => app.play_index(0, 1),
                    "resume" => {
                        app.playlists[0].set_current(1);
                        let at = Duration::from_secs(7);
                        app.t_resume(file("v.mkv"), at, ReplayGain::default());
                    }
                    "parked" => {
                        app.video_probe.remove(&file("v.mkv"));
                        app.play_index(0, 1);
                        assert!(app.pick_parked(), "{row}");
                        app.on_probed(file("v.mkv"), true);
                    }
                    _ => {
                        tx.send(Event::TrackEnded { token }).unwrap();
                        app.handle_audio_events();
                    }
                }

                if stuck == 3 {
                    assert_eq!(mpv_loads(&ports), [file("v.mkv")], "{row}");
                    assert!(toasts(&app).is_empty(), "{row}: {:?}", toasts(&app));
                    continue;
                }
                assert_eq!(toasts(&app), [MSG], "{row}");
                assert_eq!(app.state, PlayerState::Stopped, "{row}");
                assert_eq!(ports.video.take_calls(), [], "{row}");
                let got = engine_loads(&ports);
                assert!(got.is_empty(), "{row}: {got:?}");
                assert_eq!(app.playlists[0].current, Some(1), "{row}");
                assert!(app.video_error.is_none(), "{row}");
                assert!(app.failed.contains(&file("v.mkv")), "{row}");
                assert!(app.opening_track().is_none() && !app.pick_parked(), "{row}");

                app.playlists[0].cursor = Some(2);
                app.play();
                let got = engine_loads(&ports);
                assert!(
                    matches!(&got[..], [Command::Load { path, .. }] if *path == file("b.mp3")),
                    "{row}: {got:?}"
                );

                gates.pop();
                wait_for_stuck(&app, 3);
                app.play_index(0, 1);
                assert_eq!(mpv_loads(&ports), [file("v.mkv")], "{row}");
                ports.video.emit(VideoEvent::Started(file("v.mkv")));
                app.handle_video_events();
                assert!(!app.failed.contains(&file("v.mkv")), "{row}");
            }
        }

        // An open mpv takes new videos: no new core is needed.
        let (mut app, ports, _gates) = setup(3);
        app.play_index(0, 1);
        let _more = stick(&app, 1);
        ports.video.take_calls();
        app.play_index(0, 3);
        assert_eq!(mpv_loads(&ports), [file("w.mkv")]);
        assert!(toasts(&app).is_empty(), "{:?}", toasts(&app));

        // "Video on" while the video plays as sound, or is stopped.
        for state in [PlayerState::Playing, PlayerState::Stopped] {
            for stuck in [3, 4] {
                let row = format!("video on, {state:?}, {stuck} stuck");
                let (mut app, ports, _gates) = setup(stuck);
                app.cfg.video.enabled = false;
                app.now_track = Some(crate::library::Track::from_path(file("v.mkv")));
                app.state = state;
                app.set_video_enabled(true);
                if stuck == 3 {
                    assert_eq!(mpv_loads(&ports), [file("v.mkv")], "{row}");
                    continue;
                }
                assert_eq!(toasts(&app), [MSG], "{row}");
                assert_eq!(app.state, state, "{row}");
                assert_eq!(ports.video.take_calls(), [], "{row}");
                let got: Vec<_> = ports.commands.try_iter().collect();
                assert!(got.is_empty(), "{row}: {got:?}");
            }
        }
    }

    #[cfg(not(feature = "video"))]
    #[test]
    fn key_check_without_the_feature_a_video_plays_as_sound() {
        const ERR: &str = "built without the video feature";
        const MSG: &str = "Video playback unavailable (built without the video feature), \
                           playing video files as audio";
        let file = |n: &str| PathBuf::from("/nonexistent/khz-nofeature").join(n);
        // The one file the engine got since the last call, with its start position.
        let engine_load = |ports: &crate::app::TestPorts, what: &str| {
            let mut got: Vec<_> = ports
                .commands
                .try_iter()
                .filter_map(|c| match c {
                    Command::Load { path, token, .. } => Some((path, None, token)),
                    Command::Resume {
                        path, at, token, ..
                    } => Some((path, Some(at), token)),
                    _ => None,
                })
                .collect();
            let newest = got
                .pop()
                .unwrap_or_else(|| panic!("{what}: no engine load"));
            assert!(got.is_empty(), "{what}: {got:?} before {newest:?}");
            newest
        };

        for way in ["pick", "resume", "parked", "track end", "video on"] {
            let (mut app, ports) = App::for_test(Config::default(), None);
            app.open_video = crate::app::video_opener(app.closer.clone());
            let (tx, rx) = crossbeam_channel::unbounded();
            app.audio.events = rx;
            let mut list = crate::playlist::Playlist::new("t");
            for (name, video) in [
                ("a.mp3", false),
                ("v.mkv", true),
                ("w.mkv", true),
                ("b.mp3", false),
            ] {
                list.add([crate::library::Track::from_path(file(name))]);
                app.video_probe.insert(file(name), video);
            }
            app.playlists = vec![list];
            app.active = 0;
            app.playing_list = 0;
            let loaded = |app: &mut App, path: PathBuf, token: LoadToken| {
                let mut info = loaded_info();
                info.path = path;
                tx.send(Event::Loaded { info, token }).unwrap();
                tx.send(Event::StateChanged(PlayerState::Playing)).unwrap();
                app.handle_audio_events();
            };
            let end = |app: &mut App, token: LoadToken| {
                tx.send(Event::TrackEnded { token }).unwrap();
                app.handle_audio_events();
            };

            match way {
                "pick" => app.play_index(0, 1),
                "resume" => {
                    app.playlists[0].set_current(1);
                    let at = Duration::from_secs(7);
                    app.t_resume(file("v.mkv"), at, ReplayGain::default());
                }
                "parked" => {
                    app.video_probe.remove(&file("v.mkv"));
                    app.play_index(0, 1);
                    assert!(app.pick_parked(), "{way}");
                    app.on_probed(file("v.mkv"), true);
                }
                "track end" => {
                    app.play_index(0, 0);
                    let (path, _, token) = engine_load(&ports, way);
                    assert_eq!(path, file("a.mp3"), "{way}");
                    loaded(&mut app, path, token);
                    end(&mut app, token);
                }
                _ => {
                    app.cfg.video.enabled = false;
                    app.play_index(0, 1);
                }
            }

            for name in ["v.mkv", "w.mkv", "b.mp3"] {
                let what = format!("{way}, {name}");
                let (path, at, token) = engine_load(&ports, way);
                assert_eq!(path, file(name), "{what}");
                let restored = way == "resume" && name == "v.mkv";
                assert_eq!(at, restored.then_some(Duration::from_secs(7)), "{what}");
                loaded(&mut app, path, token);
                assert_eq!(app.state, PlayerState::Playing, "{what}");
                if way == "video on" && name == "v.mkv" {
                    app.set_video_enabled(true);
                    // The sound goes on.
                    let sent: Vec<_> = ports.commands.try_iter().collect();
                    assert!(
                        !sent.iter().any(|c| matches!(
                            c,
                            Command::Load { .. } | Command::Resume { .. } | Command::Stop
                        )),
                        "{what}: {sent:?}"
                    );
                    assert_eq!(app.state, PlayerState::Playing, "{what}");
                    // The switch itself tried to open the player, not only the next video.
                    assert_eq!(app.ui.toasts.len(), 1, "{what}");
                    assert_eq!(app.video_error(), Some(ERR), "{what}");
                }
                if name != "b.mp3" {
                    end(&mut app, token);
                }
            }

            let toasts: Vec<_> = app.ui.toasts.iter().map(|t| t.0.as_str()).collect();
            assert_eq!(toasts, [MSG], "{way}");
            assert_eq!(app.video_error(), Some(ERR), "{way}");
            assert_eq!(app.backend(), Backend::Engine, "{way}");
            assert_eq!(ports.video.take_calls(), [], "{way}");
        }
    }

    #[test]
    fn video_switched_on_keeps_the_gain_that_counts() {
        let (mut app, _ports) = video_app();
        app.cfg.video.enabled = false;
        let path = probe_path("v.mkv");
        app.video_probe.insert(path.clone(), true);
        let measured = ReplayGain {
            track_gain_db: Some(-4.0),
            ..Default::default()
        };
        app.now_track = Some(crate::library::Track {
            measured,
            ..crate::library::Track::from_path(path)
        });
        app.state = PlayerState::Playing;
        app.set_video_enabled(true);
        assert_eq!(app.video_cur.as_ref().map(|c| c.gain), Some(measured));
    }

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
            sample_rate: None,
            channels: Some(2),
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

    #[test]
    fn a_video_without_values_names_no_rate_and_no_channels() {
        let (app, _ports) = video_app();
        let info = app.video_track_info(&probe_path("a.webm"));
        assert_eq!((info.sample_rate, info.channels), (None, None));
    }

    const LINE_SIZE: egui::Vec2 = egui::vec2(crate::ui::MAIN_W, crate::ui::MAIN_H);

    /// One frame of the window; every text it painted.
    fn paint(
        app: &mut App,
        ctx: &egui::Context,
        events: Vec<egui::Event>,
    ) -> Vec<(String, egui::Rect)> {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, LINE_SIZE)),
            events,
            ..Default::default()
        };
        let out = ctx.run_ui(input, |ui| crate::ui::show(app, ui));
        let found = crate::ui::painted_texts(&out);
        out.drop_without_applying_deltas();
        found
    }

    /// The painted info line: bitrate, rate and channels.
    fn info_line(app: &mut App, ctx: &egui::Context) -> [String; 3] {
        let found = paint(app, ctx, Vec::new());
        let (kbps, at) = found
            .iter()
            .find(|(t, _)| t.ends_with(" kbps"))
            .expect("the bitrate");
        // The title strip says "kHz" too: only the texts level with the bitrate.
        let level = |r: &egui::Rect| (r.center().y - at.center().y).abs() < 4.0;
        let on_line = |want: &dyn Fn(&str) -> bool| {
            let mut hits = found.iter().filter(|(t, r)| level(r) && want(t));
            let hit = hits.next().expect("a text of the line").0.clone();
            assert!(hits.next().is_none(), "{found:?}");
            hit
        };
        [
            kbps.trim().to_owned(),
            on_line(&|t| t.ends_with(" kHz")),
            on_line(&|t| matches!(t, "mono" | "stereo" | "--")),
        ]
    }

    /// Clicks the middle of the seek bar; the positions asked for.
    fn click_mid_bar(
        app: &mut App,
        ports: &crate::app::TestPorts,
        ctx: &egui::Context,
    ) -> Vec<f64> {
        let found = paint(app, ctx, Vec::new());
        let vol = found.iter().find(|(t, _)| t == "VOL").expect("VOL").1;
        let pos = egui::pos2(LINE_SIZE.x / 2.0, vol.center().y + 30.0);
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        ports.commands.try_iter().for_each(drop);
        paint(app, ctx, vec![egui::Event::PointerMoved(pos)]);
        paint(app, ctx, vec![button(true)]);
        paint(app, ctx, vec![button(false)]);
        paint(app, ctx, vec![egui::Event::PointerGone]);
        ports
            .commands
            .try_iter()
            .filter_map(|c| match c {
                Command::Seek(to) => Some(to.as_secs_f64()),
                _ => None,
            })
            .collect()
    }

    /// The line and the middle of the bar for generated files whose values ffmpeg was told.
    #[test]
    fn key_check_info_line_and_bar() {
        use crate::audio::decoder::{Decoder, fixtures::ffmpeg_fixture};
        use crate::library::tags;

        // (extension, encoder, rate, channels, shown rate, shown channels, shows a bitrate)
        type Row = (
            &'static str,
            &'static str,
            u32,
            u8,
            &'static str,
            &'static str,
            bool,
        );
        const TABLE: &[Row] = &[
            ("wav", "pcm_s16le", 44100, 2, "44", "stereo", true),
            ("wav", "pcm_s16le", 48000, 1, "48", "mono", true),
            ("aiff", "pcm_s16be", 44100, 2, "44", "stereo", true),
            ("aiff", "pcm_s16be", 48000, 1, "48", "mono", true),
            ("mp3", "libmp3lame", 44100, 2, "44", "stereo", true),
            ("mp3", "libmp3lame", 48000, 1, "48", "mono", true),
            ("flac", "flac", 44100, 2, "44", "stereo", true),
            ("flac", "flac", 48000, 1, "48", "mono", true),
            ("ogg", "libvorbis", 44100, 2, "44", "stereo", true),
            ("ogg", "libvorbis", 48000, 1, "48", "mono", true),
            // Opus has one rate.
            ("opus", "libopus", 48000, 2, "48", "stereo", true),
            ("opus", "libopus", 48000, 1, "48", "mono", true),
            // Neither the decoder nor the tag reader names a bitrate for Matroska.
            ("webm", "libopus", 48000, 2, "48", "stereo", false),
            ("webm", "libopus", 48000, 1, "48", "mono", false),
            ("m4a", "aac", 44100, 2, "44", "stereo", true),
            ("m4a", "aac", 48000, 1, "48", "mono", true),
            ("aac", "aac", 44100, 2, "44", "stereo", true),
            ("aac", "aac", 48000, 1, "48", "mono", true),
            ("m4a", "alac", 44100, 2, "44", "stereo", true),
            ("m4a", "alac", 48000, 1, "48", "mono", true),
            ("mka", "flac", 44100, 2, "44", "stereo", false),
            ("mka", "flac", 48000, 1, "48", "mono", false),
            ("flac", "flac", 8000, 2, "8", "stereo", true),
            ("flac", "flac", 22050, 2, "22", "stereo", true),
            ("flac", "flac", 96000, 2, "96", "stereo", true),
            ("flac", "flac", 192000, 2, "192", "stereo", true),
            ("flac", "flac", 48000, 6, "48", "stereo", true),
        ];

        let mut cfg = crate::config::Config::default();
        cfg.video.enabled = true;
        let (mut app, ports) = App::for_test(cfg, None);
        let ctx = egui::Context::default();
        app.theme.apply(&ctx);

        for &(ext, codec, rate, channels, khz, layout, has_kbps) in TABLE {
            let what = format!("{codec}.{ext}, {rate} Hz, {channels} ch");
            let source = format!("anoisesrc=r={rate}:d=6:a=0.3");
            let (r, c) = (rate.to_string(), channels.to_string());
            let args = [
                "-f", "lavfi", "-i", &source, "-ac", &c, "-ar", &r, "-c:a", codec,
            ];
            let name = format!("line-{codec}-{rate}-{channels}.{ext}");
            let Some(path) = ffmpeg_fixture(&args, &name) else {
                return;
            };
            let info = Decoder::open(&path).expect(&what).info;
            app.playlists[0].add([tags::read(&path)]);
            let last = app.playlists[0].tracks.len() - 1;
            app.playlists[0].set_current(last);
            app.on_track_started(info, false);
            app.state = PlayerState::Playing;

            let [kbps, shown_khz, shown_layout] = info_line(&mut app, &ctx);
            assert_eq!(
                (shown_khz, shown_layout.as_str()),
                (format!("{khz} kHz"), layout),
                "{what}"
            );
            if has_kbps {
                let real = std::fs::metadata(&path).unwrap().len() as f64 * 8.0 / 6.0 / 1000.0;
                let shown: f64 = kbps.trim_end_matches(" kbps").parse().expect(&what);
                assert!(
                    (shown - real).abs() <= real * 0.1,
                    "{what}: {shown} kbps, the file has {real:.0}"
                );
            } else {
                assert_eq!(kbps, "--- kbps", "{what}");
            }

            let asked = click_mid_bar(&mut app, &ports, &ctx);
            assert!(
                matches!(asked[..], [to] if (to - 3.0).abs() <= 0.05),
                "{what}: asked for {asked:?}"
            );
        }

        let video = |name: &str, vcodec: &str, acodec: &str| {
            let args = [
                "-f",
                "lavfi",
                "-i",
                "color=c=black:size=64x64:rate=10:d=1",
                "-f",
                "lavfi",
                "-i",
                "anoisesrc=r=44100:d=1:a=0.3",
                "-ac",
                "2",
                "-c:v",
                vcodec,
                "-c:a",
                acodec,
            ];
            ffmpeg_fixture(&args, name)
        };
        let (Some(mp4), Some(webm), Some(flac)) = (
            video("line-video.mp4", "libx264", "aac"),
            video("line-video.webm", "libvpx", "libopus"),
            ffmpeg_fixture(
                &[
                    "-f",
                    "lavfi",
                    "-i",
                    "anoisesrc=r=44100:d=1:a=0.3",
                    "-ac",
                    "2",
                ],
                "line-between.flac",
            ),
        ) else {
            return;
        };
        let first = app.playlists[0].tracks.len();
        for path in [&mp4, &webm, &flac] {
            app.playlists[0].add([tags::read(path)]);
        }
        app.video_probe.insert(mp4.clone(), true);
        app.video_probe.insert(webm.clone(), true);
        app.video_probe.insert(flac.clone(), false);
        // No sound track, so nothing to name.
        let args = [
            "-f",
            "lavfi",
            "-i",
            "color=c=black:size=64x64:rate=10:d=1",
            "-c:v",
            "libvpx",
        ];
        let Some(silent) = ffmpeg_fixture(&args, "line-video-silent.webm") else {
            return;
        };
        app.playlists[0].add([tags::read(&silent)]);
        app.video_probe.insert(silent.clone(), true);
        let start_video = |app: &mut App, row: usize, path: &Path| {
            app.play_index(0, row);
            ports.video.emit(VideoEvent::Started(path.to_path_buf()));
            app.handle_video_events();
            assert_eq!(app.now.as_ref().map(|n| n.path.as_path()), Some(path));
        };

        start_video(&mut app, first, &mp4);
        let [kbps, khz, layout] = info_line(&mut app, &ctx);
        assert_ne!(kbps, "--- kbps", "mp4 video");
        assert_eq!([khz.as_str(), &layout], ["44 kHz", "stereo"], "mp4 video");

        let unknown = ["--- kbps", "-- kHz", "--"];
        // The line hides a 0, so the track info is read as well: unknown is `None` there.
        let no_values = |app: &App, what: &str| {
            let now = app.now.as_ref().expect(what);
            assert_eq!((now.sample_rate, now.channels), (None, None), "{what}");
        };

        start_video(&mut app, first + 1, &webm);
        let [kbps, khz, layout] = info_line(&mut app, &ctx);
        assert_eq!(
            [kbps.as_str(), &khz, &layout],
            ["--- kbps", "48 kHz", "stereo"],
            "WebM video"
        );
        start_video(&mut app, first + 3, &silent);
        assert_eq!(info_line(&mut app, &ctx), unknown, "silent WebM video");
        no_values(&app, "silent WebM video");

        ports.commands.try_iter().for_each(drop);
        app.play_index(0, first + 2);
        let token = ports
            .commands
            .try_iter()
            .find_map(|c| match c {
                Command::Load { token, .. } => Some(token),
                _ => None,
            })
            .expect("the FLAC is loaded");
        let info = Decoder::open(&flac).expect("flac").info;
        app.feed_engine([Event::Loaded { info, token }]);
        let [_, khz, layout] = info_line(&mut app, &ctx);
        assert_eq!([khz.as_str(), &layout], ["44 kHz", "stereo"], "FLAC");

        start_video(&mut app, first + 3, &silent);
        assert_eq!(
            info_line(&mut app, &ctx),
            unknown,
            "silent WebM after the FLAC"
        );
        no_values(&app, "silent WebM after the FLAC");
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
        assert!(app.probes.iter().any(|(p, ..)| *p == a));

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
            sample_rate: Some(48_000),
            channels: Some(2),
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

    #[test]
    fn answers_of_one_frame_are_known_together() {
        for successor_first in [true, false] {
            let (mut app, ports) = prefetch_app("v.mkv");
            let _hung: Vec<_> = (0..MAX_HUNG)
                .map(|i| {
                    let (tx, job) = crate::job::fake::<Probed>();
                    app.hung.push((probe_path(&format!("h{i}.mkv")), job));
                    tx
                })
                .collect();
            let mut names = ["x.flac", "v.mkv"];
            if !successor_first {
                names.reverse();
            }
            for name in names {
                let tx = hang(&mut app, name);
                tx.send(Probed(name == "v.mkv")).unwrap();
            }
            app.prefetch_wait = Some(probe_path("x.flac"));
            app.handle_probe_events();
            assert_no_successor(&sent(&ports));
        }
    }

    /// The engine refuses a revoke once the successor is audible and sends
    /// `Advanced` for it: the app follows, unless the user has picked another track.
    #[test]
    fn late_advanced_after_a_revoke_is_followed() {
        let revoked = || {
            let (mut app, ports) = prefetch_app("b.flac");
            app.video_probe.insert(probe_path("b.flac"), false);
            app.refresh_prefetch();
            let got = sent(&ports);
            let [Command::PrefetchNext(Some((_, _, token)))] = &got[..] else {
                panic!("{got:?}");
            };
            let token = *token;
            app.toggle_stop_after();
            assert_no_successor(&sent(&ports));
            let b = probe_path("b.flac");
            (app, ports, adv(b.to_str().unwrap(), token))
        };

        let (mut app, ports, ev) = revoked();
        assert!(app.tokens.accept(&ev), "late Advanced rejected");
        let Event::Advanced { info, .. } = ev else {
            unreachable!()
        };
        app.on_track_started(info, true);
        assert_eq!(app.playlists[0].current, Some(1));
        assert_eq!(app.now.as_ref().unwrap().path, probe_path("b.flac"));
        assert!(app.stop_after);
        assert_no_successor(&sent(&ports));

        let (mut app, _ports, ev) = revoked();
        load(&mut app, "z.mkv");
        assert!(app.deferred.is_some(), "z.mkv not parked on its probe");
        assert!(!app.tokens.accept(&ev), "Advanced accepted over a new pick");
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
        app.probes.iter().map(|(p, ..)| p.clone()).collect()
    }

    fn poll_probes_until_cached(app: &mut App, path: &Path) {
        poll_until_cached(app, path, || {});
    }

    /// `poll_probes_until_cached`, with `before` run ahead of every poll.
    fn poll_until_cached(app: &mut App, path: &Path, mut before: impl FnMut()) {
        for _ in 0..400 {
            before();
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

    #[test]
    fn play_and_pause_reach_the_parked_resume() {
        let z = probe_path("z.mkv");
        for (presses, want) in [("play", true), ("play pause", false)] {
            // Replayed by the probe answer, and by switching video off.
            for video_off in [false, true] {
                let (mut app, ports) = video_app();
                app.t_resume(z.clone(), Duration::from_secs(7), ReplayGain::default());
                for press in presses.split(' ') {
                    match press {
                        "pause" => app.t_pause(),
                        _ => app.t_play(),
                    }
                }
                sent(&ports);
                if video_off {
                    app.set_video_enabled(false);
                } else {
                    app.on_probed(z.clone(), false);
                }
                let got: Vec<Command> = sent(&ports)
                    .into_iter()
                    .filter(|c| !matches!(c, Command::PrefetchNext(_)))
                    .collect();
                match &got[..] {
                    [Command::Resume { .. }, Command::Play] if want => {}
                    [Command::Resume { .. }] if !want => {}
                    _ => panic!("{presses} {video_off}: {got:?}"),
                }
            }
        }
    }

    /// The mpv arm of a resume, with no player: it records what mpv would be told.
    #[test]
    fn video_resume_keeps_the_play_flag() {
        for (play, want) in [(true, PlayerState::Playing), (false, PlayerState::Paused)] {
            let (mut app, _ports) = video_app();
            let token = app.tokens.begin();
            app.resume_on(
                Backend::Video,
                probe_path("z.mkv"),
                Duration::from_secs(7),
                ReplayGain::default(),
                play,
                token,
            );
            assert!(app.video.is_none());
            let cur = app.video_cur.as_ref().unwrap();
            assert_eq!((cur.play, cur.initial), (play, want));
        }
    }

    /// mpv's finished track stays current while the next pick is probed: Play must not
    /// reload it over that pick.
    #[test]
    fn play_keeps_the_parked_request_over_a_finished_video() {
        for resume in [false, true] {
            play_over_a_finished_video(resume);
        }
    }

    fn play_over_a_finished_video(resume: bool) {
        let (mut app, _ports) = video_app();
        if resume {
            app.t_resume(probe_path("new.mkv"), Duration::ZERO, ReplayGain::default());
        } else {
            load(&mut app, "new.mkv");
        }
        app.backend = Backend::Video;
        app.state = PlayerState::Stopped;
        app.video_cur = Some(VideoCur {
            path: probe_path("old.mkv"),
            gain: ReplayGain::default(),
            loaded: false,
            play: true,
            initial: PlayerState::Playing,
            filled_ms: None,
            since: Instant::now(),
            at: Duration::ZERO,
            answered: true,
        });
        app.t_play();
        let new = probe_path("new.mkv");
        assert!(
            matches!(&app.deferred, Some(d) if *d.path() == new),
            "resume {resume}: {:?}",
            app.deferred
        );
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
                    filled_ms: None,
                    since: Instant::now(),
                    at: Duration::ZERO,
                    answered: true,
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
    fn quick_picks_probe_side_by_side() {
        let (mut app, ports) = video_app();
        let (a, b, c) = (
            probe_path("a.mkv"),
            probe_path("b.mkv"),
            probe_path("c.mkv"),
        );
        load(&mut app, "a.mkv");
        load(&mut app, "b.mkv");
        load(&mut app, "c.mkv");
        assert_eq!(probed_paths(&app), [a.clone(), b.clone(), c.clone()]);

        poll_probes_until_cached(&mut app, &c);
        assert_one_load(&sent(&ports), "c.mkv");

        poll_probes_until_cached(&mut app, &a);
        poll_probes_until_cached(&mut app, &b);
        let got = sent(&ports);
        assert!(got.is_empty(), "{got:?}");
        assert!(app.probes.is_empty());
    }

    /// A running probe of the gapless successor does not hold back the current request.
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

    /// A probe that never answers. The sender keeps it alive.
    fn hang(app: &mut App, name: &str) -> crossbeam_channel::Sender<Probed> {
        let (tx, job) = crate::job::fake::<Probed>();
        app.probes.push((probe_path(name), Instant::now(), job));
        tx
    }

    #[test]
    fn hung_probe_plays_the_parked_request_as_audio() {
        let hung = probe_path("hung.mkv");
        for resume in [false, true] {
            let (mut app, ports) = video_app();
            let _tx = hang(&mut app, "hung.mkv");
            if resume {
                app.t_resume(hung.clone(), Duration::from_secs(7), ReplayGain::default());
            } else {
                load(&mut app, "hung.mkv");
            }
            app.handle_probe_events();
            let got = sent(&ports);
            assert!(got.is_empty(), "{got:?}");
            assert!(app.deferred.is_some());

            app.probe_deadline = Duration::ZERO;
            app.handle_probe_events();
            let got = sent(&ports);
            match &got[..] {
                [
                    Command::Load {
                        path, play: true, ..
                    },
                ] if !resume => assert_eq!(*path, hung),
                [Command::Resume { path, .. }] if resume => assert_eq!(*path, hung),
                _ => panic!("{resume}: {got:?}"),
            }
            assert!(app.deferred.is_none());
            assert!(app.probes.is_empty());
            assert!(!app.video_probe.contains_key(&hung));
        }
    }

    /// A pick or a resume starts when its own probe answers, whatever another one does.
    #[test]
    fn a_pick_does_not_wait_for_another_probe() {
        for picked in [true, false] {
            for resume in [false, true] {
                for local_answers in [true, false] {
                    a_local_track_beside_a_hung_probe(picked, resume, local_answers);
                }
            }
        }
    }

    /// `hung.mkv` is a pick (`picked`) or the gapless successor. Without `local_answers` the
    /// probe of the local track is still unanswered when that of `hung.mkv` returns.
    fn a_local_track_beside_a_hung_probe(picked: bool, resume: bool, local_answers: bool) {
        let row = format!("picked {picked}, resume {resume}, local answers {local_answers}");
        let (mut app, ports) = if picked {
            video_app()
        } else {
            prefetch_app("hung.mkv")
        };
        let (hung, local) = (probe_path("hung.mkv"), probe_path("local.flac"));
        let tx = hang(&mut app, "hung.mkv");
        if picked {
            load(&mut app, "hung.mkv");
        } else {
            app.refresh_prefetch();
        }
        sent(&ports);
        let _local = (!local_answers).then(|| hang(&mut app, "local.flac"));
        if resume {
            app.t_resume(local.clone(), Duration::from_secs(7), ReplayGain::default());
        } else {
            load(&mut app, "local.flac");
        }
        assert_eq!(probed_paths(&app), [hung.clone(), local.clone()], "{row}");

        if local_answers {
            poll_probes_until_cached(&mut app, &local);
            assert_one_start(&requests(&ports), resume, "local.flac");
            assert_eq!(probed_paths(&app), std::slice::from_ref(&hung), "{row}");
            assert!(app.hung.is_empty(), "{row}");
        }

        ports.video.take_calls();
        // A request that is replayed takes a new token, even when it parks again.
        let token = app.tokens.cur_token;
        tx.send(Probed(true)).unwrap();
        app.handle_probe_events();
        assert_eq!(app.video_probe.get(&hung), Some(&true), "{row}");
        assert_eq!(app.tokens.cur_token, token, "{row}: replayed");
        let got = sent(&ports);
        if local_answers {
            assert!(
                !got.iter().any(|c| matches!(
                    c,
                    Command::Load { .. } | Command::Resume { .. } | Command::Stop
                )),
                "{row}: {got:?}"
            );
        } else {
            // A successor that answers has itself chosen again, which names none under a
            // parked pick.
            assert!(
                got.iter()
                    .all(|c| !picked && matches!(c, Command::PrefetchNext(None))),
                "{row}: {got:?}"
            );
            assert!(app.pick_parked(), "{row}");
        }
        let calls = ports.video.take_calls();
        assert!(
            !calls.iter().any(|c| matches!(c, MpvCall::Load { .. })),
            "{row}: {calls:?}"
        );
    }

    #[test]
    fn a_pick_at_the_limit_waits_for_a_slot() {
        fn at_the_limit() -> (
            App,
            crate::app::TestPorts,
            Vec<crossbeam_channel::Sender<Probed>>,
        ) {
            let (mut app, ports) = video_app();
            let senders = (0..MAX_PROBES)
                .map(|i| hang(&mut app, &format!("h{i}.mkv")))
                .collect();
            load(&mut app, "c.mkv");
            let got = sent(&ports);
            assert!(got.is_empty(), "{got:?}");
            let want: Vec<_> = (0..MAX_PROBES)
                .map(|i| probe_path(&format!("h{i}.mkv")))
                .collect();
            assert_eq!(probed_paths(&app), want);
            (app, ports, senders)
        }
        let c = probe_path("c.mkv");

        // An answer frees a slot; the pick gets it, ahead of a waiting successor.
        for successor in [false, true] {
            let (mut app, ports, senders) = at_the_limit();
            if successor {
                app.prefetch_wait = Some(probe_path("s.mkv"));
            }
            senders[2].send(Probed(false)).unwrap();
            app.handle_probe_events();
            let probed = probed_paths(&app);
            assert!(probed.contains(&c), "{successor}: {probed:?}");
            assert!(!probed.contains(&probe_path("s.mkv")), "{probed:?}");
            assert_eq!(app.probes.len() + app.hung.len(), MAX_PROBES);
            if !successor {
                poll_probes_until_cached(&mut app, &c);
                assert_one_load(&sent(&ports), "c.mkv");
            }
        }

        // An expired probe still counts: the pick waits, and at `MAX_HUNG` plays as audio.
        for old in [MAX_HUNG - 1, MAX_HUNG] {
            let (mut app, ports, _senders) = at_the_limit();
            for probe in &mut app.probes[..old] {
                probe.1 = Instant::now().checked_sub(PROBE_DEADLINE).unwrap();
            }
            app.handle_probe_events();
            assert_eq!(app.hung.len(), old);
            assert_eq!(app.probes.len() + app.hung.len(), MAX_PROBES);
            assert!(!probed_paths(&app).contains(&c), "{old}");
            let got = sent(&ports);
            if old < MAX_HUNG {
                assert!(got.is_empty(), "{got:?}");
                assert!(app.pick_parked());
            } else {
                assert_one_load(&got, "c.mkv");
                assert_eq!(probed_paths(&app), [probe_path("h4.mkv")]);
            }
        }
    }

    /// Without a repaint after the deadline an idle window never expires a probe.
    #[test]
    fn probes_ask_for_a_repaint_at_the_deadline() {
        for successor in [false, true] {
            for started_here in [true, false] {
                let (mut app, _ports) = if successor {
                    prefetch_app("a.mkv")
                } else {
                    video_app()
                };
                let delays = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
                let seen = delays.clone();
                app.ctx.set_request_repaint_callback(move |info| {
                    seen.lock().unwrap().push(info.delay);
                });
                let _tx = (!started_here).then(|| hang(&mut app, "a.mkv"));
                if successor {
                    app.refresh_prefetch();
                } else {
                    // Parked as `t_load` parks it, without the opening's earlier repaint,
                    // which hides this one; its frame runs `expire_probes`, which asks again.
                    app.deferred = Some(Deferred::Load {
                        path: probe_path("a.mkv"),
                        play: true,
                        gain: ReplayGain::default(),
                    });
                    app.start_probes();
                }
                if !started_here {
                    app.handle_probe_events();
                }
                let delays = delays.lock().unwrap();
                assert!(
                    delays
                        .iter()
                        .any(|d| *d > Duration::from_secs(4) && *d <= PROBE_DEADLINE),
                    "successor {successor}, started here {started_here}: {delays:?}"
                );
            }
        }
    }

    /// Lets every running probe pass its deadline.
    fn expire(app: &mut App) {
        app.probe_deadline = Duration::ZERO;
        app.handle_probe_events();
        app.probe_deadline = PROBE_DEADLINE;
    }

    fn hung_paths(app: &App) -> Vec<PathBuf> {
        app.hung.iter().map(|(p, _)| p.clone()).collect()
    }

    #[test]
    fn a_hung_successor_does_not_hold_the_next() {
        for expired in [true, false] {
            let (mut app, _ports) = prefetch_app("hung.mkv");
            let hung = probe_path("hung.mkv");
            let _tx = hang(&mut app, "hung.mkv");
            app.refresh_prefetch();
            if expired {
                expire(&mut app);
                assert!(app.probes.is_empty());
                assert_eq!(hung_paths(&app), std::slice::from_ref(&hung));
                assert!(!app.video_probe.contains_key(&hung));
            }

            let next = probe_path("next.flac");
            app.playlists[0].tracks[1] = crate::library::Track::from_path(next.clone());
            app.refresh_prefetch();
            let mut want = vec![next];
            if !expired {
                want.insert(0, hung);
            }
            assert_eq!(probed_paths(&app), want, "expired {expired}");
        }
    }

    #[test]
    fn unanswered_path_is_not_probed_again() {
        let (mut app, ports) = video_app();
        let _tx = hang(&mut app, "hung.mkv");
        load(&mut app, "hung.mkv");
        expire(&mut app);
        sent(&ports);

        load(&mut app, "hung.mkv");
        assert_one_load(&sent(&ports), "hung.mkv");
        let hung = probe_path("hung.mkv");
        app.t_resume(hung.clone(), Duration::from_secs(7), ReplayGain::default());
        let got = sent(&ports);
        assert!(
            matches!(&got[..], [Command::Resume { path, .. }] if *path == hung),
            "{got:?}"
        );
        assert!(app.probes.is_empty());
    }

    #[test]
    fn hung_probes_are_bounded() {
        let (mut app, ports) = video_app();
        let _senders: Vec<_> = (1..MAX_HUNG)
            .map(|i| {
                let (tx, job) = crate::job::fake::<Probed>();
                app.hung.push((probe_path(&format!("h{i}.mkv")), job));
                tx
            })
            .collect();
        let _tx = hang(&mut app, "slow.mkv");
        let _other = hang(&mut app, "other.mkv");
        load(&mut app, "c.mkv");
        app.probes[0].1 = Instant::now().checked_sub(PROBE_DEADLINE).unwrap();
        app.handle_probe_events();
        assert_one_load(&sent(&ports), "c.mkv");
        assert_eq!(probed_paths(&app), [probe_path("other.mkv")]);
        assert_eq!(app.hung.len(), MAX_HUNG);

        let video = probe_path("video.mkv");
        app.video_probe.insert(video.clone(), true);
        assert_eq!(app.plays_as_video(&video), Some(true));
        assert_eq!(app.plays_as_video(&probe_path("new.mkv")), Some(false));
    }

    /// One hung probe short of `MAX_HUNG`, a probe of `slow.mkv` past its deadline and a
    /// running probe of `name`: the next expiry reaches the limit while `name` is
    /// still being probed. Returns the senders, the one of `name` first.
    fn one_short_of_the_limit(app: &mut App, name: &str) -> Vec<crossbeam_channel::Sender<Probed>> {
        let mut senders = vec![hang(app, name)];
        senders.push(hang(app, "slow.mkv"));
        app.probes[1].1 = Instant::now().checked_sub(PROBE_DEADLINE).unwrap();
        for i in 1..MAX_HUNG {
            let (tx, job) = crate::job::fake::<Probed>();
            app.hung.push((probe_path(&format!("h{i}.mkv")), job));
            senders.push(tx);
        }
        senders
    }

    #[test]
    fn a_successor_still_probed_at_the_limit_waits_for_its_probe() {
        for answers in [true, false] {
            let (mut app, ports) = prefetch_app("u.mkv");
            let senders = one_short_of_the_limit(&mut app, "u.mkv");
            app.refresh_prefetch();
            sent(&ports);
            app.handle_probe_events();
            assert_eq!(app.hung.len(), MAX_HUNG);
            let got = sent(&ports);
            assert!(got.is_empty(), "{got:?}");
            assert_eq!(app.prefetch_wait, Some(probe_path("u.mkv")));

            if answers {
                senders[0].send(Probed(true)).unwrap();
                app.handle_probe_events();
                assert_no_successor(&sent(&ports));
            } else {
                expire(&mut app);
                assert_successor(&sent(&ports), "u.mkv");
            }
            assert!(app.prefetch_wait.is_none());
        }
    }

    #[test]
    fn a_load_still_probed_at_the_limit_stays_parked() {
        let (mut app, ports) = video_app();
        let senders = one_short_of_the_limit(&mut app, "c.mkv");
        load(&mut app, "c.mkv");
        app.handle_probe_events();
        assert_eq!(app.hung.len(), MAX_HUNG);
        let got = sent(&ports);
        assert!(got.is_empty(), "{got:?}");
        assert!(app.deferred.is_some());

        senders[0].send(Probed(false)).unwrap();
        app.handle_probe_events();
        assert_one_load(&sent(&ports), "c.mkv");
    }

    #[test]
    fn expired_successor_is_announced() {
        for stop_after in [false, true] {
            let (mut app, ports) = prefetch_app("hung.mkv");
            let _tx = hang(&mut app, "hung.mkv");
            app.refresh_prefetch();
            sent(&ports);
            app.stop_after = stop_after;
            expire(&mut app);
            let got = sent(&ports);
            if stop_after {
                assert_no_successor(&got);
            } else {
                assert_successor(&got, "hung.mkv");
            }
            assert!(app.prefetch_wait.is_none());
        }
    }

    #[test]
    fn expired_current_path_is_announced_for_repeat_one() {
        let (mut app, ports) = prefetch_app("b.flac");
        app.cfg.repeat = crate::playlist::Repeat::One;
        app.deferred = Some(Deferred::Reenable {
            path: probe_path("cur.flac"),
        });
        let _tx = hang(&mut app, "cur.flac");
        app.refresh_prefetch();
        sent(&ports);
        expire(&mut app);
        assert_successor(&sent(&ports), "cur.flac");
        assert!(app.deferred.is_none());
    }

    /// The successor `hung.mkv`, announced as audio after its probe expired, then answered.
    fn answer_late(has_video: bool) -> (App, Vec<Command>) {
        let (mut app, ports) = prefetch_app("hung.mkv");
        let tx = hang(&mut app, "hung.mkv");
        app.refresh_prefetch();
        expire(&mut app);
        sent(&ports);
        tx.send(Probed(has_video)).unwrap();
        app.handle_probe_events();
        assert!(app.hung.is_empty());
        assert_eq!(
            app.video_probe.get(&probe_path("hung.mkv")),
            Some(&has_video)
        );
        let got = sent(&ports);
        (app, got)
    }

    #[test]
    fn late_video_answer_revokes_the_announced_successor() {
        let (_app, got) = answer_late(true);
        assert_no_successor(&got);
    }

    #[test]
    fn late_audio_answer_changes_nothing_audible() {
        let (_app, got) = answer_late(false);
        assert!(got.is_empty(), "{got:?}");
    }

    #[test]
    fn late_video_answer_leaves_the_playing_track() {
        let (mut app, ports) = prefetch_app("b.flac");
        app.video_probe.insert(probe_path("b.flac"), false);
        let cur = probe_path("cur.flac");
        let (tx, job) = crate::job::fake::<Probed>();
        app.hung.push((cur.clone(), job));
        tx.send(Probed(true)).unwrap();
        app.handle_probe_events();
        let got = sent(&ports);
        assert!(
            !got.iter().any(|c| matches!(
                c,
                Command::Load { .. } | Command::Resume { .. } | Command::Stop
            )),
            "{got:?}"
        );
        assert_eq!(app.backend, Backend::Engine);
        assert_eq!(app.plays_as_video(&cur), Some(true));
    }

    #[test]
    fn hung_files_never_stop_gapless() {
        let (mut app, ports) = prefetch_app("h0.mkv");
        let mut senders = Vec::new();
        for i in 0..8 {
            let name = format!("h{i}.mkv");
            app.playlists[0].tracks[1] = crate::library::Track::from_path(probe_path(&name));
            if app.hung.len() < MAX_HUNG {
                senders.push(hang(&mut app, &name));
            }
            app.refresh_prefetch();
            expire(&mut app);
            let got = sent(&ports);
            assert_successor(&got[got.len().saturating_sub(1)..], &name);
            assert!(app.probes.is_empty(), "{name}: {:?}", probed_paths(&app));
            assert!(app.hung.len() <= MAX_HUNG, "{name}: {:?}", hung_paths(&app));
        }

        senders[0].send(Probed(false)).unwrap();
        app.handle_probe_events();
        sent(&ports);
        let good = probe_path("good.flac");
        app.playlists[0].tracks[1] = crate::library::Track::from_path(good.clone());
        app.refresh_prefetch();
        assert_eq!(app.prefetch_wait.as_ref(), Some(&good));
        assert_no_successor(&sent(&ports));
        poll_probes_until_cached(&mut app, &good);
        assert_successor(&sent(&ports), "good.flac");
    }

    /// A named pipe with no writer blocks the probe thread in `open`, as a hung mount does.
    #[cfg(unix)]
    #[test]
    fn a_blocked_open_expires_and_recovers() {
        let dir = crate::config::test_dir("hung-fifo");
        let pipe = dir.join("pipe.mkv");
        let made = std::process::Command::new("mkfifo")
            .arg(&pipe)
            .status()
            .is_ok_and(|s| s.success());
        if !made {
            return;
        }
        let name = pipe.to_str().unwrap();
        let (mut app, ports) = prefetch_app(name);
        app.probe_deadline = Duration::from_millis(50);
        app.refresh_prefetch();
        assert_eq!(probed_paths(&app), std::slice::from_ref(&pipe));
        sent(&ports);
        std::thread::sleep(Duration::from_millis(60));
        app.handle_probe_events();
        assert_successor(&sent(&ports), name);
        assert_eq!(hung_paths(&app), std::slice::from_ref(&pipe));

        for _ in 0..3 {
            app.refresh_prefetch();
            assert!(app.probes.is_empty(), "{:?}", probed_paths(&app));
        }

        // Repeated: the probe thread may reach its `open` only after an earlier writer is
        // gone. Read and write: a write-only open would block if the probe were not reading.
        poll_until_cached(&mut app, &pipe, || {
            drop(
                std::fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(&pipe)
                    .unwrap(),
            );
        });
        assert!(app.hung.is_empty());
        assert_eq!(app.video_probe.get(&pipe), Some(&false));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn disabling_video_announces_the_waiting_successor() {
        let (mut app, ports) = prefetch_app("u.mkv");
        let _tx = hang(&mut app, "u.mkv");
        app.refresh_prefetch();
        assert_no_successor(&sent(&ports));
        app.set_video_enabled(false);
        assert_successor(&sent(&ports), "u.mkv");
        assert!(app.prefetch_wait.is_none());
    }

    /// `video_app` whose probes run no thread.
    fn fake_app() -> (App, crate::app::TestPorts) {
        let (mut app, ports) = video_app();
        app.fake_probes = Some(Vec::new());
        (app, ports)
    }

    /// The paths of the probes that got no answer. Counted apart from `probes` and `hung`, so
    /// a probe that the app forgets is still seen.
    fn unanswered(app: &App) -> Vec<PathBuf> {
        let fakes = app.fake_probes.as_ref().unwrap();
        fakes.iter().map(|(p, _)| p.clone()).collect()
    }

    fn probe_paths(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(|n| probe_path(n)).collect()
    }

    fn answer(app: &mut App, name: &str, has_video: bool) {
        let path = probe_path(name);
        let fakes = app.fake_probes.as_mut().unwrap();
        let i = fakes.iter().position(|(p, _)| *p == path);
        let (_, tx) = fakes.remove(i.unwrap_or_else(|| panic!("no probe of {name}")));
        tx.send(Probed(has_video)).unwrap();
        app.handle_probe_events();
    }

    /// At most `MAX_PROBES` unanswered, one per path, and the app knows each of them.
    fn check_probes(app: &App, step: &str) {
        let mut threads = unanswered(app);
        threads.sort();
        assert!(threads.len() <= MAX_PROBES, "{step}: {threads:?}");
        assert!(
            threads.windows(2).all(|w| w[0] != w[1]),
            "{step}: {threads:?}"
        );
        let mut known = probed_paths(app);
        known.extend(hung_paths(app));
        known.sort();
        assert_eq!(threads, known, "{step}");
    }

    /// Puts the start of the probe of `name` `PROBE_DEADLINE` back.
    fn age(app: &mut App, name: &str) {
        let path = probe_path(name);
        let probe = app.probes.iter_mut().find(|(p, ..)| *p == path);
        probe.unwrap_or_else(|| panic!("no probe of {name}")).1 =
            Instant::now().checked_sub(PROBE_DEADLINE).unwrap();
    }

    /// The commands but the successor announcements.
    fn requests(ports: &crate::app::TestPorts) -> Vec<Command> {
        let mut got = sent(ports);
        got.retain(|c| !matches!(c, Command::PrefetchNext(_)));
        got
    }

    fn assert_one_start(got: &[Command], resume: bool, name: &str) {
        let want = probe_path(name);
        match got {
            [
                Command::Load {
                    path, play: true, ..
                },
            ] if !resume => assert_eq!(*path, want),
            [Command::Resume { path, .. }] if resume => assert_eq!(*path, want),
            _ => panic!("resume {resume}, {name}: {got:?}"),
        }
    }

    fn mpv_loads(ports: &crate::app::TestPorts) -> Vec<PathBuf> {
        let calls = ports.video.take_calls().into_iter();
        calls
            .filter_map(|c| match c {
                MpvCall::Load { path, .. } => Some(path),
                _ => None,
            })
            .collect()
    }

    /// Picks `h0.mkv` to `h19.mkv`, none of which answers.
    fn pick_twenty_hung(app: &mut App, ports: &crate::app::TestPorts) {
        let before = unanswered(app).len();
        for i in 0..20 {
            load(app, &format!("h{i}.mkv"));
            app.handle_probe_events();
            check_probes(app, &format!("pick h{i}"));
            let want = MAX_PROBES.min(before + i + 1);
            assert_eq!(unanswered(app).len(), want, "h{i}");
            let got = requests(ports);
            assert!(got.is_empty(), "h{i}: {got:?}");
        }
    }

    #[test]
    fn key_check_quick_picks_on_a_dead_mount() {
        for resume in [false, true] {
            for silent in [true, false] {
                quick_picks_on_a_dead_mount(resume, silent);
            }
        }
    }

    /// Twenty hung picks, then `local.flac`. Without `silent` one hung file answers.
    fn quick_picks_on_a_dead_mount(resume: bool, silent: bool) {
        let row = format!("resume {resume}, silent {silent}");
        let first_five = probe_paths(&["h0.mkv", "h1.mkv", "h2.mkv", "h3.mkv", "h4.mkv"]);
        let (mut app, ports) = fake_app();
        pick_twenty_hung(&mut app, &ports);
        assert_eq!(unanswered(&app), first_five, "{row}");

        if resume {
            let at = Duration::from_secs(7);
            app.t_resume(probe_path("local.flac"), at, ReplayGain::default());
        } else {
            load(&mut app, "local.flac");
        }
        app.handle_probe_events();
        check_probes(&app, "local");
        assert_eq!(unanswered(&app), first_five, "{row}");
        let got = sent(&ports);
        assert!(got.is_empty(), "{row}: {got:?}");

        if !silent {
            answer(&mut app, "h1.mkv", false);
            check_probes(&app, "h1 answers");
            let want = probe_paths(&["h0.mkv", "h2.mkv", "h3.mkv", "h4.mkv", "local.flac"]);
            assert_eq!(unanswered(&app), want, "{row}");
            let got = sent(&ports);
            assert!(got.is_empty(), "{row}: {got:?}");
            answer(&mut app, "local.flac", false);
            check_probes(&app, "local answers");
            assert_one_start(&requests(&ports), resume, "local.flac");
            return;
        }

        for name in ["h0.mkv", "h1.mkv", "h2.mkv"] {
            age(&mut app, name);
            app.handle_probe_events();
            check_probes(&app, name);
            assert_eq!(unanswered(&app), first_five, "{row}");
            assert!(app.pick_parked(), "{row}: {name}");
            let got = sent(&ports);
            assert!(got.is_empty(), "{row}: {got:?}");
        }
        age(&mut app, "h3.mkv");
        app.handle_probe_events();
        check_probes(&app, "h3.mkv");
        assert_eq!(unanswered(&app), first_five, "{row}");
        assert_one_start(&requests(&ports), resume, "local.flac");

        ports.video.take_calls();
        for (name, has_video) in [("h0.mkv", true), ("h1.mkv", false)] {
            answer(&mut app, name, has_video);
            check_probes(&app, name);
            let got = requests(&ports);
            assert!(got.is_empty(), "{row}: {got:?}");
            assert!(mpv_loads(&ports).is_empty(), "{row}: {name}");
        }
        load(&mut app, "new.flac");
        check_probes(&app, "new");
        assert!(unanswered(&app).contains(&probe_path("new.flac")), "{row}");
        answer(&mut app, "new.flac", false);
        check_probes(&app, "new answers");
        assert_one_start(&requests(&ports), false, "new.flac");
    }

    #[test]
    fn key_check_picks_at_the_limit_and_with_a_hung_successor() {
        picks_at_the_limit();
        for full in [true, false] {
            picks_beside_a_hung_successor(full);
        }
    }

    /// With `MAX_HUNG` probes hung, every pick is sent at once and starts no probe.
    fn picks_at_the_limit() {
        let (mut app, ports) = fake_app();
        let hung = ["h0.mkv", "h1.mkv", "h2.mkv", "h3.mkv"];
        for name in hung {
            load(&mut app, name);
            check_probes(&app, name);
        }
        for name in hung {
            age(&mut app, name);
        }
        app.handle_probe_events();
        check_probes(&app, "expired");
        assert_eq!(app.hung.len(), MAX_HUNG);
        assert_one_start(&requests(&ports), false, "h3.mkv");

        let others = (0..20).map(|i| format!("n{i}.mkv"));
        for name in others.chain(["local.flac".into()]) {
            load(&mut app, &name);
            assert_one_start(&requests(&ports), false, &name);
            app.handle_probe_events();
            check_probes(&app, &name);
            assert_eq!(unanswered(&app), probe_paths(&hung), "{name}");
            let got = requests(&ports);
            assert!(got.is_empty(), "{name}: {got:?}");
        }
    }

    /// The probe of the gapless successor hangs. With `full`, twenty hung picks follow.
    fn picks_beside_a_hung_successor(full: bool) {
        let (mut app, ports) = prefetch_app("s.mkv");
        app.fake_probes = Some(Vec::new());
        app.refresh_prefetch();
        check_probes(&app, "successor");
        assert_eq!(unanswered(&app), probe_paths(&["s.mkv"]));

        if !full {
            load(&mut app, "local.flac");
            check_probes(&app, "local");
            assert_eq!(unanswered(&app), probe_paths(&["s.mkv", "local.flac"]));
            let got = requests(&ports);
            assert!(got.is_empty(), "{got:?}");
            answer(&mut app, "local.flac", false);
            check_probes(&app, "local answers");
            assert_one_start(&requests(&ports), false, "local.flac");
            return;
        }

        pick_twenty_hung(&mut app, &ports);
        let five = probe_paths(&["s.mkv", "h0.mkv", "h1.mkv", "h2.mkv", "h3.mkv"]);
        assert_eq!(unanswered(&app), five);
        // No pick parked ahead of it: the limit holds for a successor on its own.
        app.deferred = None;
        app.prefetch_wait = Some(probe_path("t.mkv"));
        app.start_probes();
        check_probes(&app, "successor without a pick");
        assert_eq!(unanswered(&app), five);

        load(&mut app, "local.flac");
        check_probes(&app, "local");
        assert!(app.pick_parked());

        app.prefetch_wait = Some(probe_path("t.mkv"));
        app.start_probes();
        check_probes(&app, "another successor");
        assert_eq!(unanswered(&app), five);
        let got = requests(&ports);
        assert!(got.is_empty(), "{got:?}");

        for name in ["s.mkv", "h0.mkv", "h1.mkv", "h2.mkv"] {
            let got = requests(&ports);
            assert!(got.is_empty(), "{name}: {got:?}");
            age(&mut app, name);
            app.handle_probe_events();
            check_probes(&app, name);
        }
        assert_eq!(unanswered(&app), five);
        assert_one_start(&requests(&ports), false, "local.flac");
    }

    #[test]
    fn key_check_a_slow_video_stays_a_video() {
        let v = probe_path("v.mkv");
        // `v.mkv` picked, superseded by `o.flac` and, with `again`, picked once more.
        let picked = |again: bool| {
            let (mut app, ports) = fake_app();
            load(&mut app, "v.mkv");
            let started = app.probes[0].1;
            load(&mut app, "o.flac");
            check_probes(&app, "o");
            if again {
                load(&mut app, "v.mkv");
                check_probes(&app, "v again");
            }
            assert_eq!(unanswered(&app), probe_paths(&["v.mkv", "o.flac"]));
            assert_eq!(app.probes[0].0, v);
            assert_eq!(app.probes[0].1, started, "the start was renewed");
            assert!(app.hung.is_empty());
            let got = sent(&ports);
            assert!(got.is_empty(), "{got:?}");
            (app, ports)
        };

        // Picked again and answered in time: it plays in mpv.
        let (mut app, ports) = picked(true);
        answer(&mut app, "v.mkv", true);
        check_probes(&app, "v answers");
        assert_eq!(mpv_loads(&ports), std::slice::from_ref(&v));
        let got = sent(&ports);
        assert!(
            !got.iter().any(|c| matches!(c, Command::Load { .. })),
            "{got:?}"
        );
        answer(&mut app, "o.flac", false);
        check_probes(&app, "o answers");
        let got = sent(&ports);
        assert!(
            !got.iter().any(|c| matches!(c, Command::Load { .. })),
            "{got:?}"
        );
        assert!(mpv_loads(&ports).is_empty());

        // Answered while superseded: cached, and nothing starts.
        let (mut app, ports) = picked(false);
        answer(&mut app, "v.mkv", true);
        check_probes(&app, "v answers superseded");
        assert_eq!(app.video_probe.get(&v), Some(&true));
        let got = sent(&ports);
        assert!(got.is_empty(), "{got:?}");
        assert!(mpv_loads(&ports).is_empty());
        answer(&mut app, "o.flac", false);
        assert_one_start(&requests(&ports), false, "o.flac");
        assert!(mpv_loads(&ports).is_empty());
        load(&mut app, "v.mkv");
        check_probes(&app, "v cached");
        assert!(unanswered(&app).is_empty());
        assert_eq!(mpv_loads(&ports), std::slice::from_ref(&v));

        // No answer by the deadline of its first start: it plays as audio.
        let (mut app, ports) = picked(true);
        age(&mut app, "v.mkv");
        app.handle_probe_events();
        check_probes(&app, "v expires");
        assert_one_start(&requests(&ports), false, "v.mkv");
        assert!(mpv_loads(&ports).is_empty());
    }

    /// The threads of real probes, blocked in `open` as on a hung mount, hold no pick back.
    #[cfg(unix)]
    #[test]
    fn key_check_a_blocked_open_does_not_hold_a_pick() {
        let dir = crate::config::test_dir("hung-pick-fifo");
        let pipes: Vec<_> = (0..3).map(|i| dir.join(format!("p{i}.mkv"))).collect();
        let made = std::process::Command::new("mkfifo")
            .args(&pipes)
            .status()
            .is_ok_and(|s| s.success());
        if !made {
            return;
        }
        let (mut app, ports) = video_app();
        for pipe in &pipes {
            load(&mut app, pipe.to_str().unwrap());
        }
        load(&mut app, "local.flac");
        poll_probes_until_cached(&mut app, &probe_path("local.flac"));
        assert_one_load(&sent(&ports), "local.flac");
        assert_eq!(probed_paths(&app), pipes);

        for pipe in &pipes {
            poll_until_cached(&mut app, pipe, || {
                drop(
                    std::fs::OpenOptions::new()
                        .read(true)
                        .write(true)
                        .open(pipe)
                        .unwrap(),
                );
            });
        }
        assert!(app.probes.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
