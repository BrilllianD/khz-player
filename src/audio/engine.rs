//! Decode thread: owns decoders, resamples to the output rate and feeds the ring.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use anyhow::Context as _;
use crossbeam_channel::{Receiver, Sender, select};

use crate::audio::chain::Chain;
use crate::audio::decoder::{DAMAGED, Decoder, NO_SOUND, Plain, TrackInfo, plain_words};
use crate::audio::lent::{self, Answer, Call, Reader, Refused, Released, Reopen};
use crate::audio::shared::Shared;
use crate::audio::{
    Command, Event, LoadToken, PlayerState, SpeedMode, frames_to_time, snap_speed, time_to_frames,
};
use crate::library::ReplayGain;

const IDLE_WAIT: Duration = Duration::from_millis(5);
/// The ack comes after up to one device period plus the 20 ms flush fade-out.
const FLUSH_TIMEOUT: Duration = Duration::from_millis(120);
/// How long a paused engine keeps ticking while a gapless mark is pending. Best effort:
/// it covers the 20 ms callback fade-out plus a typical device period, not the largest
/// one (8192 frames at 44.1 kHz plus the fade is more than 200 ms).
const PAUSE_SETTLE: Duration = Duration::from_millis(200);
const XRUN_LOG_INTERVAL: Duration = Duration::from_secs(10);
/// How long `consumed` may stand still, with frames in the ring while
/// playing, before the output counts as lost.
const STALL_TIMEOUT: Duration = Duration::from_secs(1);
/// How long a picked file may take to open before it is reported.
const OPEN_DEADLINE: Duration = Duration::from_secs(10);
/// Open threads that may be stuck before a folder gets no second one.
const MAX_OPENS: usize = 8;
/// How long the engine waits on the spot for a file's thread; the ring holds 0.3 s.
const CALL_WAIT: Duration = Duration::from_millis(50);
/// What a file that did not answer within `OPEN_DEADLINE` is reported with.
const NO_ANSWER: &str = "no answer, its disk or network mount may be down";

/// Notices an output whose callback stopped without reporting an error.
struct StallWatch {
    consumed: i64,
    since: Instant,
    armed: bool,
}

impl StallWatch {
    fn new(now: Instant) -> Self {
        Self {
            consumed: 0,
            since: now,
            armed: false,
        }
    }

    /// True when `armed` held on this and every call since `since` and
    /// `consumed` has not changed for `STALL_TIMEOUT`.
    fn check(&mut self, armed: bool, consumed: i64, now: Instant) -> bool {
        if !armed || !self.armed || consumed != self.consumed {
            self.consumed = consumed;
            self.since = now;
            self.armed = armed;
            return false;
        }
        if now.duration_since(self.since) >= STALL_TIMEOUT {
            self.since = now;
            return true;
        }
        false
    }
}

/// Result of a background open: (generation, path, reader).
type Prefetched = (u64, PathBuf, anyhow::Result<Reader>);

/// A picked file that is being opened on its own thread.
/// Gain and token are `last_gain`, `last_token`; `then` is the state to enter once open.
struct Opening {
    id: u64,
    path: PathBuf,
    then: PlayerState,
    at: Duration,
    /// Time of the pick; `OPEN_DEADLINE` counts from here.
    since: Instant,
    /// Its thread runs; false while `may_open` holds it back.
    started: bool,
}

/// Result of opening a picked file: (id of the pick, path, reader).
type Opened = (u64, PathBuf, anyhow::Result<Reader>);

struct Current {
    decoder: Reader,
    /// Tags of this track; `Shared` turns them into a factor on every `fill`.
    gain: ReplayGain,
    chain: Chain,
    /// It gave a frame, or a seek moved it past its start. Without that, an end or an error
    /// is a failed load.
    sounded: bool,
}

/// A tempo change made in place: from output frame `mark` on, track time
/// `track_start` plays at `speed`. Until the callback reaches `mark`, the
/// published clock keeps the old anchor.
struct SpeedMark {
    mark: i64,
    track_start: i64,
    speed: f32,
}

struct Engine {
    events: Sender<Event>,
    shared: Arc<Shared>,
    ring: rtrb::Producer<f32>,
    repaint: egui::Context,
    out_rate: u32,
    /// Speed the clock and resamplers use; snapped to `SPEED_STEP`.
    speed: f32,
    /// How a non-unit speed affects pitch; drives the chain and mpv.
    mode: SpeedMode,
    state: PlayerState,
    /// When `state` last changed.
    state_since: Instant,
    cur: Option<Current>,
    /// Path of the audible track, or of the pick from the moment it starts to
    /// open, so Play after Stop restarts it.
    last_path: Option<PathBuf>,
    /// ReplayGain tags of `last_path`.
    last_gain: ReplayGain,
    /// Token of the audible track.
    last_token: LoadToken,
    /// The pick being opened; until it is, `cur` is `None`.
    opening: Option<Opening>,
    /// Id of the newest pick.
    open_id: u64,
    /// Opens of picked files report here; an id other than that of `opening`
    /// was superseded and is dropped.
    opened_tx: Sender<Opened>,
    opened_rx: Receiver<Opened>,
    /// Paths of the running open threads, picks and successors.
    opens: Vec<PathBuf>,
    /// Threads of files that were let go; the stuck ones count toward `MAX_OPENS`.
    released: Released,
    /// Commands that need the decoder, held while a call is out.
    held: VecDeque<Command>,
    /// `CALL_WAIT`; tests set their own.
    call_wait: Duration,
    /// Seam for reopening `last_path` in the gapless window.
    reopen: fn(&Path) -> anyhow::Result<Decoder>,
    /// A reopen without an answer: `cur` is still the successor.
    reopening: Option<Reopen>,
    next: Option<(PathBuf, Reader, ReplayGain, LoadToken)>,
    /// Background opens report here; results whose generation is not
    /// `prefetch_gen` were superseded and are dropped.
    prefetch_tx: Sender<Prefetched>,
    prefetch_rx: Receiver<Prefetched>,
    prefetch_gen: u64,
    /// Open in flight for the current generation.
    pending: Option<PathBuf>,
    /// Tags for the open in flight.
    pending_gain: ReplayGain,
    /// Token for the open in flight.
    pending_token: LoadToken,
    /// Decoded, resampled frames not yet pushed to the ring.
    buf: Vec<f32>,
    buf_pos: usize,
    scratch: Vec<f32>,
    /// Frames pushed to the ring, in the callback's `consumed` domain.
    pushed_total: i64,
    /// A flush was sent and the callback has not acked it yet: nothing may be
    /// pushed until it does, the ack discards whatever sits in the ring.
    flush_pending: bool,
    /// Gapless transitions waiting to become audible: (consumed mark, info, gain, token).
    transitions: VecDeque<(i64, TrackInfo, ReplayGain, LoadToken)>,
    /// In-place tempo changes waiting to become audible, in mark order.
    speed_marks: VecDeque<SpeedMark>,
    /// Current decoder hit end of stream and nothing follows.
    eof: bool,
    /// Xrun count at the last log line, and when it was written.
    last_xruns: u64,
    last_xrun_log: Instant,
    /// Watchdog for a callback that stopped silently.
    stall: StallWatch,
    /// Runs in `check_progress` after `announce_heard`, where the callback can
    /// cross a mark before the end-of-track check.
    #[cfg(test)]
    after_announce: Option<Box<dyn FnMut()>>,
}

pub fn run(
    rx: Receiver<Command>,
    events: Sender<Event>,
    shared: Arc<Shared>,
    ring: rtrb::Producer<f32>,
    repaint: egui::Context,
) {
    let mut e = Engine::new(events, shared, ring, repaint);
    // The engine keeps the senders, so these never disconnect.
    let prefetched = e.prefetch_rx.clone();
    let opened = e.opened_rx.clone();
    loop {
        // Only playback (or a gapless mark still to cross, for `PAUSE_SETTLE` after a
        // pause), a file being opened and a call without an answer need ticks; otherwise
        // nothing changes until a command or a finished open arrives. A mark crossed after the settle window is
        // announced by the next command's `check_progress`.
        let answers = e.answers();
        let wake = if e.needs_tick(Instant::now()) {
            select! {
                recv(rx) -> c => Wake::Command(c.ok()),
                recv(prefetched) -> r => Wake::Prefetched(r.ok()),
                recv(opened) -> r => Wake::Opened(r.ok()),
                recv(answers) -> a => Wake::Answered(a.ok()),
                default(IDLE_WAIT) => Wake::Tick,
            }
        } else {
            select! {
                recv(rx) -> c => Wake::Command(c.ok()),
                recv(prefetched) -> r => Wake::Prefetched(r.ok()),
                recv(opened) -> r => Wake::Opened(r.ok()),
                recv(answers) -> a => Wake::Answered(a.ok()),
            }
        };
        match wake {
            Wake::Command(None) => break,
            Wake::Command(Some(c)) => {
                if !e.handle(c) {
                    break;
                }
                while let Ok(c) = rx.try_recv() {
                    if !e.handle(c) {
                        return;
                    }
                }
            }
            Wake::Prefetched(r) => {
                if let Some(r) = r {
                    e.prefetched(r);
                }
            }
            Wake::Opened(r) => {
                if let Some(r) = r {
                    e.opened(r);
                }
            }
            Wake::Answered(a) => e.answered(a),
            Wake::Tick => {}
        }
        if e.state == PlayerState::Playing {
            e.fill();
        }
        e.check_progress();
        e.check_open(Instant::now());
        e.check_answer(Instant::now());
        e.check_stall(Instant::now());
    }
}

enum Wake {
    /// `None` when the command channel disconnected.
    Command(Option<Command>),
    Prefetched(Option<Prefetched>),
    Opened(Option<Opened>),
    /// `None` when the thread of the current file is gone.
    Answered(Option<Answer>),
    Tick,
}

impl Engine {
    fn emit(&self, ev: Event) {
        let _ = self.events.send(ev);
        self.repaint.request_repaint();
    }

    fn needs_tick(&self, now: Instant) -> bool {
        self.state == PlayerState::Playing
            || self.opening.is_some()
            || self.waiting()
            || (!self.transitions.is_empty()
                && now.saturating_duration_since(self.state_since) < PAUSE_SETTLE)
    }

    fn set_state(&mut self, s: PlayerState) {
        if self.state != s {
            self.state = s;
            self.state_since = Instant::now();
            self.shared
                .paused
                .store(s != PlayerState::Playing, Ordering::Relaxed);
            self.emit(Event::StateChanged(s));
        }
    }

    fn consumed(&self) -> i64 {
        self.shared.consumed.load(Ordering::Acquire) as i64
    }

    fn new(
        events: Sender<Event>,
        shared: Arc<Shared>,
        ring: rtrb::Producer<f32>,
        repaint: egui::Context,
    ) -> Engine {
        let out_rate = shared.out_rate();
        let speed = shared.speed();
        let (prefetch_tx, prefetch_rx) = crossbeam_channel::unbounded();
        let (opened_tx, opened_rx) = crossbeam_channel::unbounded();
        Engine {
            events,
            shared,
            ring,
            repaint,
            out_rate,
            speed,
            mode: SpeedMode::Varispeed,
            state: PlayerState::Stopped,
            state_since: Instant::now(),
            cur: None,
            last_path: None,
            last_gain: ReplayGain::default(),
            last_token: 0,
            opening: None,
            open_id: 0,
            opened_tx,
            opened_rx,
            opens: Vec::new(),
            released: Released::default(),
            held: VecDeque::new(),
            call_wait: CALL_WAIT,
            reopen: Decoder::open,
            reopening: None,
            next: None,
            prefetch_tx,
            prefetch_rx,
            prefetch_gen: 0,
            pending: None,
            pending_gain: ReplayGain::default(),
            pending_token: 0,
            buf: Vec::with_capacity(16384),
            buf_pos: 0,
            scratch: Vec::with_capacity(16384),
            pushed_total: 0,
            flush_pending: false,
            transitions: VecDeque::new(),
            speed_marks: VecDeque::new(),
            eof: false,
            last_xruns: 0,
            last_xrun_log: Instant::now(),
            stall: StallWatch::new(Instant::now()),
            #[cfg(test)]
            after_announce: None,
        }
    }

    /// False when no live callback can ack a flush: device lost or reopening.
    fn waits_for_ack(&self) -> bool {
        !self.shared.device_lost.load(Ordering::Acquire)
            && !self.shared.reopening.load(Ordering::Acquire)
    }

    /// Discards everything buffered in the ring and waits for the callback to
    /// do it. Pending transitions are dropped: callers that keep the current
    /// decoder must announce them first. With the device lost no callback
    /// runs, so nothing waits (likewise while a reopen is in progress); the next
    /// stream acks the flag on its first call.
    fn flush(&mut self) {
        self.buf.clear();
        self.buf_pos = 0;
        self.shared.flush.store(true, Ordering::Release);
        if self.waits_for_ack() {
            let start = Instant::now();
            while self.shared.flush.load(Ordering::Acquire) && start.elapsed() < FLUSH_TIMEOUT {
                std::thread::sleep(Duration::from_millis(1));
            }
            if self.shared.flush.load(Ordering::Acquire) {
                tracing::debug!("flush not acknowledged by audio callback");
            }
        }
        self.flush_pending = self.shared.flush.load(Ordering::Acquire);
        self.pushed_total = self.consumed();
        self.transitions.clear();
        self.speed_marks.clear();
    }

    /// Anchors the clock at `track_start` for the current chain speed: pending
    /// in-place tempo changes are dropped and the speed is published (C2: after
    /// the rebase, never before).
    fn rebase(&mut self, track_start: i64) {
        self.speed_marks.clear();
        self.shared
            .track_start
            .store(track_start, Ordering::Release);
        self.shared.speed.store(self.speed);
    }

    /// Applies the in-place tempo changes whose audio reached the callback:
    /// `track_start` first, then the speed, so the UI never pairs the old frame
    /// count with the new speed (C2).
    fn apply_speed_marks(&mut self) {
        let consumed = self.consumed();
        while let Some(m) = self.speed_marks.front() {
            if m.mark > consumed {
                break;
            }
            let m = self.speed_marks.pop_front().expect("front");
            self.shared
                .track_start
                .store(m.track_start, Ordering::Release);
            self.shared.speed.store(m.speed);
        }
    }

    /// True when no flush is waiting for its ack. On a late ack the callback
    /// may have played old audio since `flush`: resync `pushed_total` and shift
    /// `track_start` by the same amount so the position stays at the seek target.
    fn flush_done(&mut self) -> bool {
        if !self.flush_pending {
            return true;
        }
        if self.shared.flush.load(Ordering::Acquire) {
            return false;
        }
        let now = self.consumed();
        let delta = now - self.pushed_total;
        if delta > 0 {
            self.shared.track_start.fetch_add(delta, Ordering::AcqRel);
        }
        self.pushed_total = now;
        self.flush_pending = false;
        true
    }

    fn advanced(&mut self, info: TrackInfo, gain: ReplayGain, token: LoadToken) {
        self.last_path = Some(info.path.clone());
        self.last_gain = gain;
        self.last_token = token;
        self.emit(Event::Advanced { info, token });
    }

    /// Returns false on shutdown.
    fn handle(&mut self, mut cmd: Command) -> bool {
        if self.waiting() {
            match self.hold(cmd) {
                Some(now) => cmd = now,
                None => return true,
            }
        }
        // While a file opens, these act on that pick.
        if let Some(o) = self.opening.as_mut() {
            match cmd {
                Command::Play => {
                    // As on a playing track, Play restarts a pick that will play.
                    if o.then == PlayerState::Playing {
                        o.at = Duration::ZERO;
                    }
                    o.then = PlayerState::Playing;
                    // So that the next key press pauses.
                    if self.state == PlayerState::Paused {
                        self.set_state(PlayerState::Playing);
                    }
                    return true;
                }
                Command::Pause => {
                    if o.then == PlayerState::Playing {
                        o.then = PlayerState::Paused;
                        if self.state == PlayerState::Playing {
                            self.set_state(PlayerState::Paused);
                        }
                    }
                    return true;
                }
                Command::Seek(pos) => {
                    o.at = pos;
                    return true;
                }
                Command::SeekRelMs(ms) => {
                    let pos = o.at.as_millis() as i64 + ms;
                    o.at = Duration::from_millis(pos.max(0) as u64);
                    return true;
                }
                _ => {}
            }
        }
        match cmd {
            Command::Load {
                path,
                play,
                gain,
                token,
            } => {
                let then = if play {
                    PlayerState::Playing
                } else {
                    PlayerState::Stopped
                };
                self.start_load(path, then, Duration::ZERO, gain, token);
            }
            Command::Resume {
                path,
                at,
                gain,
                token,
            } => self.start_load(path, PlayerState::Paused, at, gain, token),
            Command::Play => match self.state {
                PlayerState::Paused => self.set_state(PlayerState::Playing),
                PlayerState::Stopped => {
                    if self.cur.is_some() {
                        self.set_state(PlayerState::Playing);
                    } else if let Some(p) = self.last_path.clone() {
                        let (gain, token) = (self.last_gain, self.last_token);
                        self.start_load(p, PlayerState::Playing, Duration::ZERO, gain, token);
                    }
                }
                PlayerState::Playing => {
                    // Winamp restarts the track on Play while playing.
                    self.seek_heard(Duration::ZERO);
                }
            },
            Command::Pause => {
                if self.state == PlayerState::Playing {
                    self.set_state(PlayerState::Paused);
                }
            }
            Command::Stop => self.stop(),
            Command::Seek(pos) => {
                self.seek_heard(pos);
            }
            Command::SeekRelMs(ms) => {
                if self.cur.is_some() {
                    let pos = self.heard_position().as_millis() as i64 + ms;
                    self.seek_heard(Duration::from_millis(pos.max(0) as u64));
                }
            }
            Command::PrefetchNext(next) => self.prefetch(next),
            Command::SetOutput {
                ring,
                rate,
                generation,
            } => self.set_output(ring, rate, generation),
            Command::SetSpeed(speed) => self.set_speed(speed),
            Command::SetSpeedMode(mode) => self.set_speed_mode(mode),
            Command::Shutdown => return false,
        }
        true
    }

    /// A call to the current file's thread, or a reopen, has no answer yet.
    fn waiting(&self) -> bool {
        self.reopening.is_some() || self.cur.as_ref().is_some_and(|c| c.decoder.out().is_some())
    }

    /// Where the late answer arrives; never ready while no call is out.
    fn answers(&self) -> Receiver<Answer> {
        if let Some(r) = self.reopening.as_ref() {
            return r.answers.clone();
        }
        match self.cur.as_ref() {
            Some(c) if c.decoder.out().is_some() => c.decoder.answers().clone(),
            _ => crossbeam_channel::never(),
        }
    }

    /// While a call is out: returns a command that acts at once, and keeps one that needs
    /// the decoder for `answered`.
    fn hold(&mut self, cmd: Command) -> Option<Command> {
        let cmd = match cmd {
            Command::Load { .. } | Command::Resume { .. } | Command::Stop => {
                self.abandon();
                return Some(cmd);
            }
            Command::Pause | Command::Shutdown => return Some(cmd),
            // Play on a playing track restarts it.
            Command::Play if self.state == PlayerState::Playing => Command::Seek(Duration::ZERO),
            Command::Play => return Some(cmd),
            Command::SeekRelMs(ms) => {
                let pos = self.sought_position().as_millis() as i64 + ms;
                Command::Seek(Duration::from_millis(pos.max(0) as u64))
            }
            Command::Seek(_)
            | Command::PrefetchNext(_)
            | Command::SetOutput { .. }
            | Command::SetSpeed(_)
            | Command::SetSpeedMode(_) => cmd,
        };
        // The newest target wins and takes the place of the held one.
        let older = self
            .held
            .iter_mut()
            .find(|c| matches!((c, &cmd), (Command::Seek(_), Command::Seek(_))));
        match older {
            Some(older) => *older = cmd,
            None => self.held.push_back(cmd),
        }
        None
    }

    /// The held seek target, else the one of the seek or reopen that is out, else the
    /// position heard: the base of a relative seek.
    fn sought_position(&mut self) -> Duration {
        let held = self.held.iter().find_map(|c| match c {
            Command::Seek(pos) => Some(*pos),
            _ => None,
        });
        let out = self.reopening.as_ref().map(|r| r.pos).or_else(|| {
            match self.cur.as_ref()?.decoder.out()? {
                (Call::Seek { target, .. }, _) => Some(target),
                (Call::Read, _) => None,
            }
        });
        held.or(out).unwrap_or_else(|| self.heard_position())
    }

    /// Lets go of the current file, whose thread keeps the call that is out. Held output
    /// and speed changes apply; held seeks and prefetches were meant for that file.
    fn abandon(&mut self) {
        self.reopening = None;
        self.cur = None;
        for cmd in std::mem::take(&mut self.held) {
            if matches!(
                cmd,
                Command::SetOutput { .. } | Command::SetSpeed(_) | Command::SetSpeedMode(_)
            ) {
                self.handle(cmd);
            }
        }
    }

    /// Takes the late answer of the current file or of the reopen, then the held commands.
    fn answered(&mut self, a: Option<Answer>) {
        if let Some(r) = self.reopening.take() {
            let a = match a {
                Some(Answer::Reopened(a)) => a,
                _ => Err(Refused::Open(anyhow::anyhow!(
                    "the thread of the file ended"
                ))),
            };
            self.reopened(&r.path, r.pos, a);
        } else {
            let Some(cur) = self.cur.as_mut() else {
                return;
            };
            let call = cur.decoder.out();
            match cur.decoder.returned(a) {
                Answer::Read { frames, more, .. } => self.decoded(frames, more),
                Answer::Sought(reached, ..) => {
                    let (target, restart) = match call {
                        Some((Call::Seek { target, restart }, _)) => (target, restart),
                        _ => (Duration::ZERO, None),
                    };
                    self.sought(reached, target, restart);
                }
                Answer::Reopened(_) => debug_assert!(false, "a reopen from a file's thread"),
            }
        }
        // In order, until one sends a new call.
        while !self.waiting() {
            let Some(cmd) = self.held.pop_front() else {
                break;
            };
            self.handle(cmd);
        }
    }

    /// Reports a file whose call got no answer within `OPEN_DEADLINE` and stops.
    fn check_answer(&mut self, now: Instant) {
        let late = |since| now.saturating_duration_since(since) >= OPEN_DEADLINE;
        let path = if let Some(r) = self.reopening.as_ref() {
            // The app knows this track already. Its successor is not rescued.
            if !late(r.since) {
                return;
            }
            r.path.clone()
        } else {
            let Some(cur) = self.cur.as_ref() else {
                return;
            };
            let Some((_, since)) = cur.decoder.out() else {
                return;
            };
            if !late(since) {
                return;
            }
            let path = cur.decoder.info.path.clone();
            if !self.transitions.is_empty() {
                // The app does not know the stuck track yet: its predecessor plays out first.
                // With an output change held the old ring is gone and nothing more sounds.
                let replaced = self
                    .held
                    .iter()
                    .any(|c| matches!(c, Command::SetOutput { .. }));
                if !replaced
                    && (self.buf_pos < self.buf.len() || self.consumed() < self.pushed_total)
                {
                    return;
                }
                // A carried chain marks the successor past the frames it still holds, which
                // only the successor's read would push out.
                self.announce_successors();
            }
            path
        };
        self.abandon();
        self.stop();
        // Never skips on: the next file is likely on the same mount.
        self.load_failed(path, anyhow::anyhow!(NO_ANSWER), false);
    }

    fn position(&self) -> Duration {
        frames_to_time(
            self.shared.position_frames() as i64,
            self.out_rate,
            self.shared.speed(),
        )
    }

    /// Like `position`, but while a flush waits for its ack the clock is the
    /// last seek target: old audio still playing is not part of the new track.
    fn heard_position(&mut self) -> Duration {
        self.apply_speed_marks();
        if self.flush_done() {
            return self.position();
        }
        let frames = self.pushed_total - self.shared.track_start.load(Ordering::Acquire);
        frames_to_time(frames, self.out_rate, self.speed)
    }

    fn open_current(&mut self, decoder: Reader, gain: ReplayGain) -> anyhow::Result<()> {
        let chain = Chain::new(
            first_rate(&decoder.info),
            self.out_rate,
            self.speed,
            self.mode,
        )?;
        self.cur = Some(Current {
            decoder,
            gain,
            chain,
            sounded: false,
        });
        self.eof = false;
        Ok(())
    }

    /// Silences the current track and opens the pick on its own thread: a
    /// mount that does not answer must not stall the engine. `then` is the
    /// state to enter once the file is open, `at` the position to start at.
    fn start_load(
        &mut self,
        path: PathBuf,
        then: PlayerState,
        at: Duration,
        gain: ReplayGain,
        token: LoadToken,
    ) {
        self.flush();
        self.reopening = None;
        self.cur = None;
        self.cancel_prefetch();
        self.eof = false;
        // Here, not when the file opens: the app seeks to restart the pick.
        self.rebase(self.pushed_total);
        self.last_path = Some(path.clone());
        self.last_gain = gain;
        self.last_token = token;
        self.open_id += 1;
        self.opening = Some(Opening {
            id: self.open_id,
            path,
            then,
            at,
            since: Instant::now(),
            started: false,
        });
        self.check_open(Instant::now());
    }

    /// True below `MAX_OPENS`, and past it for a folder with no open running:
    /// a dead mount must not hold back healthy folders.
    fn may_open(&self, path: &Path) -> bool {
        // A thread stuck in a read or a close holds its file like a stuck open does.
        let stuck = self.released.stuck(CALL_WAIT);
        self.opens.len() + stuck.len() < MAX_OPENS
            || !(self.opens.iter().chain(&stuck)).any(|p| p.parent() == path.parent())
    }

    /// Reports a pick that got no answer within `OPEN_DEADLINE`, and starts
    /// one that was held back once `may_open` allows it.
    fn check_open(&mut self, now: Instant) {
        let Some(o) = self.opening.as_ref() else {
            return;
        };
        if now.saturating_duration_since(o.since) >= OPEN_DEADLINE {
            let path = o.path.clone();
            self.opening = None;
            // Never skips on: the next file is likely on the same mount.
            self.load_failed(path, anyhow::anyhow!(NO_ANSWER), false);
            return;
        }
        if o.started || !self.may_open(&o.path) {
            return;
        }
        let (id, path, then) = (o.id, o.path.clone(), o.then);
        let tx = self.opened_tx.clone();
        let spawned = self.spawn_open("track-open", path.clone(), move |p, r| {
            let _ = tx.send((id, p, r));
        });
        match spawned {
            Ok(()) => {
                if let Some(o) = self.opening.as_mut() {
                    o.started = true;
                }
            }
            Err(e) => {
                self.opening = None;
                let e = anyhow::anyhow!("spawn: {e}");
                self.load_failed(path, e, then == PlayerState::Playing);
            }
        }
    }

    /// Takes a finished open thread off `opens`.
    fn open_reported(&mut self, path: &Path) {
        if let Some(i) = self.opens.iter().position(|p| p == path) {
            self.opens.swap_remove(i);
        }
    }

    /// The only place where a requested file becomes current. An answer to a
    /// superseded or stopped pick is dropped.
    fn opened(&mut self, (id, path, result): Opened) {
        self.open_reported(&path);
        let Some(o) = self.opening.take_if(|o| o.id == id) else {
            return;
        };
        let opened = result.and_then(|d| {
            let info = d.info.clone();
            self.open_current(d, self.last_gain)?;
            Ok(info)
        });
        match opened {
            Ok(info) => {
                self.rebase(self.pushed_total);
                self.emit(Event::Loaded {
                    info,
                    token: self.last_token,
                });
                if !o.at.is_zero() {
                    self.seek(o.at, Some(Duration::ZERO));
                }
                self.set_state(o.then);
            }
            Err(e) => self.load_failed(o.path, e, o.then == PlayerState::Playing),
        }
    }

    fn load_failed(&mut self, path: PathBuf, e: anyhow::Error, play: bool) {
        tracing::warn!("cannot play {}: {e:#}", path.display());
        // Nothing audible: Play must not retry the failed file while the app
        // still names the previous track.
        self.last_path = None;
        // A successor announced for the failed pick must never play.
        self.cancel_prefetch();
        self.set_state(PlayerState::Stopped);
        self.emit(Event::LoadFailed {
            path,
            msg: plain_words(&e),
            play,
            token: self.last_token,
        });
    }

    /// Opens `path` on a thread named `name`, hands the result to `done`, and leaves the
    /// thread to serve the file.
    fn spawn_open(
        &mut self,
        name: &str,
        path: PathBuf,
        done: impl FnOnce(PathBuf, anyhow::Result<Reader>) + Send + 'static,
    ) -> std::io::Result<()> {
        let listed = path.clone();
        let released = self.released.clone();
        std::thread::Builder::new()
            .name(name.into())
            .spawn(move || lent::open_and_serve(path, &released, done))?;
        self.opens.push(listed);
        Ok(())
    }

    fn stop(&mut self) {
        self.opening = None;
        self.reopening = None;
        self.flush();
        self.cur = None;
        self.cancel_prefetch();
        self.eof = false;
        self.rebase(self.pushed_total);
        self.set_state(PlayerState::Stopped);
    }

    /// Inside the gapless window the decoder is already the successor while
    /// the predecessor is still audible. Reopens and seeks the predecessor as
    /// a candidate, on a thread of its own, and makes it current only once the
    /// seek succeeded, so a failed seek leaves the successor and its transition
    /// in place. A failed reopen falls back to seeking the successor.
    fn seek_heard(&mut self, pos: Duration) {
        let Some(path) = self
            .last_path
            .clone()
            .filter(|_| !self.transitions.is_empty())
        else {
            self.seek(pos, None);
            return;
        };
        if !self.may_open(&path) {
            tracing::debug!("reopen {}: too many opens waiting", path.display());
            self.seek(pos, None);
            return;
        }
        let reopen = match lent::reopen(path.clone(), pos, self.reopen, &self.released) {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!("reopen {}: {e}", path.display());
                self.seek(pos, None);
                return;
            }
        };
        let answer = reopen.answers.recv_timeout(self.call_wait);
        #[cfg(test)]
        lent::count(&lent::REOPENS, &answer);
        match answer {
            Ok(Answer::Reopened(a)) => self.reopened(&path, pos, a),
            // Not received yet, or a dead thread, which `answered` reports.
            _ => self.reopening = Some(reopen),
        }
    }

    /// Makes the reopened predecessor current, or goes on without it.
    fn reopened(&mut self, path: &Path, pos: Duration, a: Result<(Reader, Duration), Refused>) {
        let (d, reached) = match a {
            Ok(a) => a,
            Err(Refused::Open(e)) => {
                tracing::warn!("reopen {}: {e:#}", path.display());
                self.seek(pos, None);
                return;
            }
            Err(Refused::Seek(e)) => {
                self.emit_seek_error(&e);
                return;
            }
        };
        if let Err(e) = self.open_current(d, self.last_gain) {
            tracing::warn!("reopen {}: {e:#}", path.display());
            self.seek(pos, None);
            return;
        }
        // The predecessor has been heard.
        if let Some(cur) = self.cur.as_mut() {
            cur.sounded = true;
        }
        let (_, info, gain, token) = self.transitions.pop_front().expect("front");
        self.transitions.clear();
        self.cancel_prefetch();
        self.prefetch(Some((info.path, gain, token)));
        self.seeked(reached);
    }

    fn emit_seek_error(&mut self, e: &anyhow::Error) {
        tracing::warn!("seek: {e:#}");
        self.emit(Event::Error {
            path: None,
            msg: plain_words(e),
        });
    }

    /// Seeks the current track; every target is clamped to 0.5 s before the
    /// known end. The result goes to `sought`, at once or with the late answer.
    /// `restart` is set when the ring holds nothing to play on: the decoder
    /// position, where the clock goes back to if the seek fails.
    fn seek(&mut self, pos: Duration, restart: Option<Duration>) {
        // Also the drain after a revoked successor (< 0.3 s): Seek, SeekRelMs and
        // Play reach this through `seek_heard` and are silent no-ops there.
        let Some(cur) = self.cur.as_mut() else {
            return;
        };
        let target = seek_target(pos, cur.decoder.info.duration);
        // Before any flush: a failed seek must leave the ring playing.
        match cur.decoder.seek(target, restart, self.call_wait) {
            Some(Answer::Sought(reached, ..)) => self.sought(reached, target, restart),
            Some(_) => debug_assert!(false, "a seek answered as another call"),
            // Nothing else is left to show: the clock goes to the target at once.
            None if restart.is_some() => self.anchor_at(target),
            None => {}
        }
    }

    /// A failed seek changes nothing but the error event, and a target past the
    /// start counts as sounded: the ring, the clock and pending transitions stay
    /// as they were. With `restart` nothing was flushed or reset either: the
    /// decoder goes on where it stopped, so the clock is the decoder position.
    fn sought(
        &mut self,
        reached: anyhow::Result<Duration>,
        target: Duration,
        restart: Option<Duration>,
    ) {
        match reached {
            Ok(reached) => self.seeked(reached),
            Err(e) => {
                self.emit_seek_error(&e);
                if target > Duration::ZERO
                    && let Some(cur) = self.cur.as_mut()
                {
                    cur.sounded = true;
                }
                if let Some(decoded) = restart {
                    self.anchor_at(decoded);
                }
            }
        }
    }

    /// Makes `at` the position of the current track from the next frame pushed on.
    /// A pending successor is current and was never announced: announce it now.
    fn anchor_at(&mut self, at: Duration) {
        self.announce_successors();
        let frames = time_to_frames(at, self.out_rate, self.speed);
        self.rebase(self.pushed_total - frames);
    }

    fn announce_successors(&mut self) {
        while let Some((_, info, gain, token)) = self.transitions.pop_front() {
            self.advanced(info, gain, token);
        }
    }

    /// Post-seek tail: announces whichever successor becomes current, flushes
    /// the ring and rebases the clock at `reached`.
    fn seeked(&mut self, reached: Duration) {
        // The current decoder may already be a gapless successor whose first
        // frames are about to be discarded: it becomes current right now.
        self.announce_successors();
        self.flush();
        let cur = self.cur.as_mut().expect("current");
        cur.chain.reset();
        // A decode from past the start may give no frame: that is the end of the track.
        cur.sounded |= !reached.is_zero();
        self.eof = false;
        let frames = time_to_frames(reached, self.out_rate, self.speed);
        self.rebase(self.pushed_total - frames);
        self.emit(Event::Seeked {
            pos: reached,
            token: self.last_token,
        });
    }

    /// Switches to a reopened output. Whatever sat in the old ring is gone, so
    /// the current track restarts from the position last heard (during a pending
    /// flush: the last seek target), resampled to the new rate. When that seek
    /// fails, it resumes at the decoder position instead. The state is kept: paused stays paused.
    /// The prefetched successor is kept.
    /// The UI keeps the old rate with the old clock until the clock is rebased:
    /// the rate is published after the rebase, on every exit.
    fn set_output(&mut self, ring: rtrb::Producer<f32>, rate: u32, generation: u64) {
        self.switch_output(ring, rate, generation);
        self.shared.out_rate.store(rate, Ordering::Release);
    }

    /// Applies a new playback speed; setting the current one is a no-op.
    /// The UI keeps the old speed with the old clock until the clock is
    /// rebased: the speed is published after the rebase, on every exit.
    fn set_speed(&mut self, speed: f32) {
        let speed = snap_speed(speed);
        if speed == self.speed {
            return;
        }
        if self.respeed_in_place(speed) {
            return;
        }
        self.respeed(speed);
        self.shared.speed.store(speed);
    }

    /// Changes the chain tempo in place when a Tempo chain is playing and
    /// producing output (C2 amendment, yman 184): no flush, no seek, no
    /// `Seeked`; the ring, `buf` and the prefetched decoder are kept. The clock
    /// is rebased and the speed published when `consumed` reaches the mark.
    /// Every other speed change returns false and takes the flush re-anchor.
    fn respeed_in_place(&mut self, speed: f32) -> bool {
        if self.mode != SpeedMode::Tempo
            || self.speed == 1.0
            || speed == 1.0
            || self.state != PlayerState::Playing
            || self.eof
            || !self.transitions.is_empty()
            || !self.flush_done()
        {
            return false;
        }
        let Some(offset) = self.cur.as_mut().and_then(|c| c.chain.change_speed(speed)) else {
            return false;
        };
        self.apply_speed_marks();
        // Output frame of the change.
        let out_end = self.pushed_total + ((self.buf.len() - self.buf_pos) / 2) as i64;
        let mark = out_end + offset;
        // The track time at the mark follows the last anchor: a pending mark's
        // or the published one's; the chain speed is the newest (C3).
        let (ts_a, s_a) = self
            .speed_marks
            .back()
            .map(|m| (m.track_start, m.speed))
            .unwrap_or((self.shared.track_start.load(Ordering::Acquire), self.speed));
        let t = frames_to_time(mark - ts_a, self.out_rate, s_a);
        let track_start = mark - time_to_frames(t, self.out_rate, speed);
        self.speed_marks.push_back(SpeedMark {
            mark,
            track_start,
            speed,
        });
        self.speed = speed;
        true
    }

    /// Applies a new speed mode; setting the current one is a no-op. The chain
    /// changes only at a speed other than 1.0, so only then the clock is rebased.
    fn set_speed_mode(&mut self, mode: SpeedMode) {
        if mode == self.mode {
            return;
        }
        self.mode = mode;
        if self.speed != 1.0 {
            self.respeed(self.speed);
        }
    }

    /// Re-anchors the clock at the heard position at `speed`: the ring holds
    /// audio resampled for the old speed, so it is flushed and the resampler
    /// rebuilt. With no current decoder only the clock is rebased, and the ring
    /// is kept. The prefetched successor is kept. The state is kept: paused
    /// stays paused.
    fn respeed(&mut self, speed: f32) {
        let (pos, decoded) = self.resume_point();
        self.speed = speed;
        if self.cur.is_none() {
            self.rebase(self.consumed() - time_to_frames(pos, self.out_rate, speed));
            return;
        }
        // A pending successor is current and was never announced: announce it
        // now, before the flush drops the transitions.
        self.announce_successors();
        self.flush();
        self.restart_at(pos, decoded);
    }

    fn switch_output(&mut self, ring: rtrb::Producer<f32>, rate: u32, generation: u64) {
        // First: the seek below flushes and must wait for the new callback.
        // A stale `SetOutput` (an older reopen) must not end a newer one.
        if generation == self.shared.reopen_gen.load(Ordering::Acquire) {
            self.shared.reopening.store(false, Ordering::Release);
        }
        let (pos, decoded) = self.resume_point();
        self.ring = ring;
        self.out_rate = rate;
        // Frames resampled for the old rate.
        self.buf.clear();
        self.buf_pos = 0;
        self.pushed_total = self.consumed();
        self.restart_at(pos, decoded);
    }

    /// The heard position and where the decoder stands in the current track,
    /// both in track time. A pending gapless successor is already the current
    /// decoder and none of it was heard yet, so both restart from zero. The
    /// decoder is ahead of the heard position by what sat in the ring and in
    /// `buf`, which a failed seek loses.
    fn resume_point(&mut self) -> (Duration, Duration) {
        let pos = if self.transitions.is_empty() {
            self.heard_position()
        } else {
            Duration::ZERO
        };
        let decoded_end = self.pushed_total + ((self.buf.len() - self.buf_pos) / 2) as i64;
        let cur_start = match (self.transitions.back(), self.speed_marks.back()) {
            (Some(&(mark, ..)), _) => mark,
            (None, Some(m)) => m.track_start,
            (None, None) => self.shared.track_start.load(Ordering::Acquire),
        };
        let decoded = frames_to_time(decoded_end - cur_start, self.out_rate, self.speed);
        (pos, decoded)
    }

    /// Rebuilds the chain and seeks to `pos`; a failed seek resumes at
    /// `decoded` instead. Keeps the state; a chain error stops, which drops the
    /// prefetched decoder.
    fn restart_at(&mut self, pos: Duration, decoded: Duration) {
        let Some(cur) = self.cur.as_mut() else {
            self.transitions.clear();
            return;
        };
        let rebuilt = Chain::new(
            first_rate(&cur.decoder.info),
            self.out_rate,
            self.speed,
            self.mode,
        )
        .map(|chain| cur.chain = chain);
        if let Err(e) = rebuilt {
            let rate = self.out_rate;
            tracing::warn!("resampler for {rate} Hz: {e:#}");
            self.stop();
            self.emit(Event::Error {
                path: None,
                msg: format!("{e:#}"),
            });
            return;
        }
        self.seek(pos, Some(decoded));
    }

    /// Drops the prefetched decoder and makes any open in flight stale.
    fn cancel_prefetch(&mut self) {
        self.prefetch_gen += 1;
        self.next = None;
        self.pending = None;
    }

    /// Revokes the first successor the callback has not committed to yet, with
    /// all that follow it. The predecessor ends at its last frame, through the
    /// EOF branch of `check_progress`. A successor already past its mark stays
    /// and is announced.
    fn revoke_successor(&mut self) {
        // A revoke is already draining: what is still queued is committed, and
        // a second `revoke_at` with an earlier mark would replace the limit.
        if self.cur.is_none() && self.eof {
            self.announce_heard();
            return;
        }
        let late = |&(mark, ..): &(i64, _, _, _)| !self.shared.revoke_at(mark.max(0) as u64);
        let i = self.transitions.iter().take_while(|t| late(t)).count();
        if let Some(&(mark, ..)) = self.transitions.get(i) {
            self.transitions.truncate(i);
            // The predecessor's last frames can still be in `buf` and in the
            // carried chain: keep those up to the mark.
            let ahead = (mark - self.pushed_total).max(0) as usize;
            if (self.buf.len() - self.buf_pos) / 2 < ahead
                && let Some(cur) = self.cur.as_mut()
                && let Err(e) = cur.chain.drain(&mut self.buf)
            {
                tracing::warn!("chain drain: {e:#}");
            }
            self.buf.truncate(self.buf_pos + ahead * 2);
            self.pushed_total = self.pushed_total.min(mark);
            self.cur = None;
            self.eof = true;
        }
        self.announce_heard();
    }

    /// Opens `path` on a short-lived thread: a slow disk must not stall
    /// `fill`, and the ring holds only 0.3 s. The result arrives through
    /// `prefetch_rx` and lands in `prefetched`.
    fn prefetch(&mut self, next: Option<(PathBuf, ReplayGain, LoadToken)>) {
        let Some((path, gain, token)) = next else {
            self.revoke_successor();
            self.cancel_prefetch();
            return;
        };
        if self.cur.is_none() && self.eof {
            // Revoked successor: the predecessor is draining to its end.
            return;
        }
        if let Some(n) = self.next.as_mut().filter(|(p, ..)| *p == path) {
            n.2 = gain;
            n.3 = token;
            return;
        }
        if self.pending.as_ref() == Some(&path) {
            self.pending_gain = gain;
            self.pending_token = token;
            return;
        }
        self.cancel_prefetch();
        if !self.may_open(&path) {
            tracing::debug!("prefetch {}: too many opens waiting", path.display());
            return;
        }
        self.pending_gain = gain;
        self.pending_token = token;
        let generation = self.prefetch_gen;
        let tx = self.prefetch_tx.clone();
        let spawned = self.spawn_open("prefetch", path.clone(), move |p, r| {
            let _ = tx.send((generation, p, r));
        });
        match spawned {
            Ok(()) => self.pending = Some(path),
            Err(e) => tracing::warn!("spawn prefetch: {e}"),
        }
    }

    fn prefetched(&mut self, (generation, path, result): Prefetched) {
        self.open_reported(&path);
        if generation != self.prefetch_gen {
            return;
        }
        self.pending = None;
        match result {
            Ok(d) => self.next = Some((path, d, self.pending_gain, self.pending_token)),
            Err(e) => tracing::debug!("prefetch {}: {e:#}", path.display()),
        }
    }

    /// Pushes buffered frames; returns true if everything buffered was pushed.
    fn push_buf(&mut self) -> bool {
        let pending = &self.buf[self.buf_pos..];
        if pending.is_empty() {
            return true;
        }
        let room = self.ring.slots() & !1;
        let n = room.min(pending.len());
        if n == 0 {
            return false;
        }
        let (pushed, _) = self.ring.push_partial_slice(&pending[..n]);
        let pushed = pushed.len();
        self.buf_pos += pushed;
        self.pushed_total += (pushed / 2) as i64;
        if self.buf_pos >= self.buf.len() {
            self.buf.clear();
            self.buf_pos = 0;
            true
        } else {
            false
        }
    }

    fn fill(&mut self) {
        if !self.flush_done() {
            return;
        }
        loop {
            if !self.push_buf() {
                return;
            }
            // No drain and no switch before the answer: the track has not ended.
            if self.waiting() {
                return;
            }
            if self.eof {
                // A held chain is drained unless the prefetched successor can
                // carry it on.
                if let Some(cur) = self.cur.as_mut() {
                    let carry = self
                        .next
                        .as_ref()
                        .is_some_and(|(_, d, ..)| cur.chain.can_carry(first_rate(&d.info)));
                    if !carry && cur.chain.held() {
                        if let Err(e) = cur.chain.drain(&mut self.buf) {
                            tracing::warn!("chain drain: {e:#}");
                        }
                        continue;
                    }
                }
                if self.next.is_some() {
                    self.switch_to_next();
                    continue;
                }
                return;
            }
            let Some(cur) = self.cur.as_mut() else {
                return;
            };
            self.scratch.clear();
            let frames = std::mem::take(&mut self.scratch);
            match cur.decoder.read(frames, self.call_wait) {
                Some(Answer::Read { frames, more, .. }) => self.decoded(frames, more),
                Some(_) => debug_assert!(false, "a read answered as another call"),
                None => return,
            }
        }
    }

    /// Takes what the current file read: into `buf`, or the end of the track. `frames` is
    /// `scratch` on its way back.
    fn decoded(&mut self, mut frames: Vec<f32>, more: anyhow::Result<bool>) {
        let Some(cur) = self.cur.as_mut() else {
            return;
        };
        cur.sounded |= !frames.is_empty();
        if !cur.sounded && !matches!(more, Ok(true)) {
            self.scratch = frames;
            return self.no_frame(more.err().unwrap_or_else(|| anyhow::anyhow!(NO_SOUND)));
        }
        let g = self.shared.rg_factor(&cur.gain);
        let done = match more {
            Ok(true) => {
                // Chained streams may change rate mid-track: flush the
                // old rate's tail, then rebuild the chain at the new rate.
                let mut rebuilt = Ok(());
                if first_rate(&cur.decoder.info) != cur.chain.in_rate() {
                    rebuilt = cur.chain.drain(&mut self.buf).and_then(|()| {
                        cur.chain = Chain::new(
                            first_rate(&cur.decoder.info),
                            self.out_rate,
                            self.speed,
                            self.mode,
                        )?;
                        Ok(())
                    });
                }
                rebuilt
                    .and_then(|()| cur.chain.process(&mut frames, g, &mut self.buf))
                    .context(Plain("The sound of this file cannot be converted"))
            }
            Ok(false) => {
                // A held tail is drained once the successor question is
                // settled, in the `eof` branch of `fill`.
                cur.chain.finish();
                self.eof = true;
                Ok(())
            }
            Err(e) => {
                // The resampler or stretcher still holds good frames: the
                // `eof` branch drains or carries them.
                cur.chain.finish();
                Err(e)
            }
        };
        if let Err(e) = done {
            let path = cur.decoder.info.path.clone();
            tracing::warn!("{}: {e:#}", path.display());
            self.emit(Event::Error {
                path: Some(path),
                msg: plain_words(&e),
            });
            self.eof = true;
        }
        frames.clear();
        self.scratch = frames;
    }

    /// The current file ended or broke before its first frame: a failed load. A gapless
    /// successor that the app was not told about is dropped, as one that did not open: it
    /// fails on its own load.
    fn no_frame(&mut self, e: anyhow::Error) {
        let Some(mut cur) = self.cur.take() else {
            return;
        };
        let path = cur.decoder.info.path.clone();
        if self.transitions.pop_back().is_none() {
            let play = self.state == PlayerState::Playing;
            self.stop();
            self.load_failed(path, e, play);
            return;
        }
        self.cancel_prefetch();
        tracing::debug!("successor {}: {e:#}", path.display());
        // The chain can still hold the end of the predecessor.
        cur.chain.finish();
        if cur.chain.held()
            && let Err(e) = cur.chain.drain(&mut self.buf)
        {
            tracing::warn!("chain drain: {e:#}");
        }
        self.eof = true;
    }

    fn switch_to_next(&mut self) {
        let Some((_, decoder, gain, token)) = self.next.take() else {
            return;
        };
        let info = decoder.info.clone();
        // All frames of the previous track (pushed or still buffered) precede this mark.
        let out_end = self.pushed_total + ((self.buf.len() - self.buf_pos) / 2) as i64;
        if self
            .cur
            .as_ref()
            .is_some_and(|c| c.chain.can_carry(first_rate(&decoder.info)))
        {
            let old = self.cur.take().expect("carried chain needs a current");
            let mut chain = old.chain;
            let mark = out_end + chain.carry();
            self.cur = Some(Current {
                decoder,
                gain,
                chain,
                sounded: false,
            });
            self.eof = false;
            self.transitions.push_back((mark, info, gain, token));
            return;
        }
        match self.open_current(decoder, gain) {
            Ok(()) => self.transitions.push_back((out_end, info, gain, token)),
            Err(e) => {
                tracing::warn!("gapless switch failed: {e:#}");
                self.eof = true;
            }
        }
    }

    /// Logs the xrun count at most every `XRUN_LOG_INTERVAL`, when it moved.
    fn log_xruns(&mut self) {
        if self.last_xrun_log.elapsed() < XRUN_LOG_INTERVAL {
            return;
        }
        let n = self.shared.xruns.load(Ordering::Relaxed);
        if n != self.last_xruns {
            tracing::debug!("{} xruns ({n} total)", n - self.last_xruns);
            self.last_xruns = n;
        }
        self.last_xrun_log = Instant::now();
    }

    /// Sets `device_lost` when the callback has stopped consuming while frames
    /// wait in the ring; the app then reopens the output.
    fn check_stall(&mut self, now: Instant) {
        // A flush waiting for its ack holds every push: a callback that died
        // before acking must still be noticed.
        let flushing = !self.flush_done();
        let armed = self.state == PlayerState::Playing
            && !self.shared.device_lost.load(Ordering::Acquire)
            && !self.shared.reopening.load(Ordering::Acquire)
            && (flushing || self.pushed_total > self.consumed());
        if self.stall.check(armed, self.consumed(), now)
            && !self.shared.device_lost.swap(true, Ordering::AcqRel)
        {
            tracing::warn!("audio output stalled: no callback for {STALL_TIMEOUT:?}, reopening");
            self.repaint.request_repaint();
        }
    }

    /// Nothing more will ever be pushed for the current track.
    fn drained(&self) -> bool {
        self.eof
            && self.next.is_none()
            && self.buf_pos >= self.buf.len()
            && !self.cur.as_ref().is_some_and(|c| c.chain.held())
    }

    /// Applies the speed marks and announces the successors whose mark has
    /// been consumed. The speed marks go first: applied after a transition they
    /// would overwrite the successor's `track_start`. Once a drained stream is
    /// consumed to its end every queued successor is announced: a carried chain
    /// marks a successor from the input counts, and in Tempo an empty one can
    /// have its mark a frame past the last one.
    fn announce_heard(&mut self) {
        self.apply_speed_marks();
        // The reopened predecessor takes the successor's place: its mark waits for it.
        if self.reopening.is_some() {
            return;
        }
        let consumed = self.consumed();
        while let Some(&(mark, ..)) = self.transitions.front() {
            if consumed < mark && !(self.drained() && consumed >= self.pushed_total) {
                break;
            }
            let (mark, info, gain, token) = self.transitions.pop_front().expect("front");
            self.shared.track_start.store(mark, Ordering::Release);
            self.advanced(info, gain, token);
        }
    }

    fn check_progress(&mut self) {
        self.log_xruns();
        self.announce_heard();
        #[cfg(test)]
        if let Some(hook) = self.after_announce.as_mut() {
            hook();
        }
        let consumed = self.consumed();
        if self.state == PlayerState::Playing
            // A wait is not an end of track.
            && !self.waiting()
            && self.drained()
            // A mark crossed since `announce_heard` is announced first.
            && self.transitions.is_empty()
            && consumed >= self.pushed_total
        {
            if self.shared.play_limit().is_some() {
                self.flush();
            }
            self.cur = None;
            self.eof = false;
            self.set_state(PlayerState::Stopped);
            self.emit(Event::TrackEnded {
                token: self.last_token,
            });
        }
    }
}

/// Clamps a seek target to 0.5 s before the known end.
pub(super) fn seek_target(pos: Duration, duration: Option<Duration>) -> Duration {
    match duration {
        Some(d) => pos.min(d.saturating_sub(Duration::from_millis(500))),
        None => pos,
    }
}

/// The rate the chain of a track starts with. A file that names none gets a guess, which the
/// first packet corrects: `decoded` rebuilds the chain at the rate it tells.
fn first_rate(info: &TrackInfo) -> u32 {
    info.sample_rate.unwrap_or(44100)
}

/// Runs a decoder call and turns a panic into an error, so one bad file cannot end the thread
/// that makes it.
pub(super) fn guard<T>(f: impl FnOnce() -> anyhow::Result<T>) -> anyhow::Result<T> {
    // AssertUnwindSafe is sound: after a panic the caller's `Err` arm drops the decoder or ends the track.
    // `seek` is the exception: its `Err` arm keeps the possibly broken decoder current, and the next guarded read ends the track.
    // A candidate reopened in the gapless window is dropped on error instead.
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(r) => r,
        Err(p) => {
            let msg = p
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| p.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "unknown panic".into());
            Err(anyhow::anyhow!("decoder panicked: {msg}").context(Plain(DAMAGED)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    mod baseline;
    mod stall;

    /// One call of the sound card: answers a flush, and unless paused takes up to
    /// `frames` frames, no further than a revoke allows. Returns the interleaved
    /// samples that sound. It has no fades.
    fn callback(shared: &Shared, ring: &mut rtrb::Consumer<f32>, frames: usize) -> Vec<f32> {
        if shared.flush.load(Ordering::Acquire) {
            let n = ring.slots();
            ring.read_chunk(n).unwrap().commit_all();
            shared.play_until.store(u64::MAX, Ordering::Release);
            shared.flush.store(false, Ordering::Release);
        }
        if shared.paused.load(Ordering::Relaxed) {
            return Vec::new();
        }
        let consumed = shared.consumed.load(Ordering::Acquire);
        let seen = shared.play_until.load(Ordering::Acquire);
        let until = seen.saturating_sub(consumed);
        let n = (ring.slots() / 2).min(until.min(frames as u64) as usize);
        if n == 0 {
            return Vec::new();
        }
        let chunk = ring.read_chunk(n * 2).unwrap();
        let (first, second) = chunk.as_slices();
        let mut heard = [first, second].concat();
        chunk.commit_all();
        let end = shared.commit(seen, consumed + n as u64);
        let got = end.saturating_sub(consumed);
        shared.consumed.fetch_add(got, Ordering::SeqCst);
        heard.truncate(got as usize * 2);
        heard
    }

    /// `callback` is what the other tests play the ring with, so it must not
    /// differ from the real one in what sounds or in what the engine reads back.
    /// The real one fades in, so its frames are counted, not compared.
    #[test]
    fn callback_acts_as_the_real_one() {
        const START: u64 = 1000;
        const ASKED: usize = 777;
        // Name, `play_until`, flush, paused.
        let cases = [
            ("nothing set", None, false, false),
            ("a limit inside the chunk", Some(START + 500), false, false),
            (
                "a limit at the end of the chunk",
                Some(START + 777),
                false,
                false,
            ),
            ("a limit reached", Some(START), false, false),
            ("a limit already behind", Some(START - 100), false, false),
            (
                "a flush while a limit is set",
                Some(START + 500),
                true,
                false,
            ),
            ("paused", None, false, true),
            ("paused with a flush", Some(START + 500), true, true),
        ];
        // No sample is zero, so silence of the real callback is not a frame.
        let input: Vec<f32> = (1..=3000).map(|i| i as f32 / 8192.0).collect();
        for (name, limit, flush, paused) in cases {
            let setup = || {
                let shared = Arc::new(Shared::new(1.0, 0.0));
                shared.consumed.store(START, Ordering::Release);
                if let Some(limit) = limit {
                    shared.play_until.store(limit, Ordering::Release);
                }
                shared.flush.store(flush, Ordering::Release);
                shared.paused.store(paused, Ordering::Relaxed);
                let (mut tx, rx) = rtrb::RingBuffer::<f32>::new(4096);
                for &s in &input {
                    tx.push(s).unwrap();
                }
                (shared, tx, rx)
            };
            let state = |shared: &Shared, tx: &rtrb::Producer<f32>| {
                (
                    shared.consumed.load(Ordering::Acquire),
                    shared.play_until.load(Ordering::Acquire),
                    shared.flush.load(Ordering::Acquire),
                    tx.slots(),
                )
            };

            let (shared, tx, mut rx) = setup();
            let heard = callback(&shared, &mut rx, ASKED);
            let helper = (heard.len() / 2, state(&shared, &tx));

            let (shared, tx, rx) = setup();
            let mut data = vec![0.0f32; ASKED * 2];
            crate::audio::output::test_callback(shared.clone(), rx, 48000)(&mut data);
            let sounded = data
                .as_chunks::<2>()
                .0
                .iter()
                .filter(|&&f| f != [0.0, 0.0])
                .count();
            let real = (sounded, state(&shared, &tx));

            assert_eq!(helper, real, "{name}");
            assert_eq!(heard, input[..heard.len()], "{name}");
        }
    }

    /// Simulates the realtime callback at roughly 4x real time.
    fn fake_callback(shared: Arc<Shared>, mut ring: rtrb::Consumer<f32>, stop: Arc<AtomicBool>) {
        while !stop.load(Ordering::Relaxed) {
            callback(&shared, &mut ring, 1024);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn wait_for(rx: &Receiver<Event>, pred: impl Fn(&Event) -> bool, secs: u64) -> Event {
        let deadline = Instant::now() + Duration::from_secs(secs);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match rx.recv_timeout(left) {
                Ok(ev) if pred(&ev) => return ev,
                Ok(_) => continue,
                Err(_) => panic!("timed out waiting for event"),
            }
        }
    }

    /// Ring size of the test engines: 0.3 s of 48 kHz stereo.
    const TEST_RING: usize = 48000 * 2 * 3 / 10;

    /// An engine thread plus a fake callback thread, wired to one `Shared`.
    struct Threaded {
        tx: crossbeam_channel::Sender<Command>,
        events: Receiver<Event>,
        shared: Arc<Shared>,
        stop: Arc<AtomicBool>,
        eng: std::thread::JoinHandle<()>,
        cb: std::thread::JoinHandle<()>,
    }

    fn spawn_engine() -> Threaded {
        let shared = Arc::new(Shared::new(1.0, 0.0));
        let (ring_tx, ring_rx) = rtrb::RingBuffer::new(TEST_RING);
        let stop = Arc::new(AtomicBool::new(false));
        let cb = {
            let (s, st) = (shared.clone(), stop.clone());
            std::thread::spawn(move || fake_callback(s, ring_rx, st))
        };
        let (tx, rx) = crossbeam_channel::unbounded();
        let (ev_tx, events) = crossbeam_channel::unbounded();
        let eng = {
            let s = shared.clone();
            std::thread::spawn(move || run(rx, ev_tx, s, ring_tx, egui::Context::default()))
        };
        Threaded {
            tx,
            events,
            shared,
            stop,
            eng,
            cb,
        }
    }

    impl Threaded {
        /// `position_frames` at the 48 kHz test rate.
        fn pos(&self) -> Duration {
            Duration::from_secs_f64(self.shared.position_frames() as f64 / 48000.0)
        }

        /// Sends `Shutdown` when `shutdown`, drops `tx`, joins the engine, then stops and joins the callback.
        fn finish(self, shutdown: bool) {
            let Threaded {
                tx,
                events: _events,
                shared: _shared,
                stop,
                eng,
                cb,
            } = self;
            if shutdown {
                tx.send(Command::Shutdown).unwrap();
            }
            drop(tx);
            eng.join().unwrap();
            stop.store(true, Ordering::Relaxed);
            cb.join().unwrap();
        }
    }

    #[test]
    fn resume_loads_paused_at_position() {
        let dir = std::env::temp_dir().join(format!("khz-resume-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.wav");
        crate::library::scanner::tests::write_wav(&path, 8000 * 4);

        let t = spawn_engine();

        t.tx.send(Command::Resume {
            path,
            at: Duration::from_millis(2500),
            gain: ReplayGain::default(),
            token: 1,
        })
        .unwrap();
        wait_for(
            &t.events,
            |e| matches!(e, Event::StateChanged(PlayerState::Paused)),
            5,
        );
        assert!((t.pos().as_secs_f64() - 2.5).abs() < 0.05, "{:?}", t.pos());

        t.tx.send(Command::Play).unwrap();
        wait_for(
            &t.events,
            |e| matches!(e, Event::StateChanged(PlayerState::Playing)),
            5,
        );
        wait_until(|| t.pos() > Duration::from_millis(2500), 5);

        t.finish(true);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn reopen_while_paused_keeps_position_and_plays_at_the_new_rate() {
        let dir = crate::config::test_dir("engine-reopen-paused");
        let path = dir.join("t.wav");
        crate::library::scanner::tests::write_wav(&path, 8000 * 4);

        // No engine thread: the test plays the callback. The engine's flush
        // waits for the sampler thread's ack, so the sample is taken during
        // the reopen, before the clock is rebased. A sampler that misses the
        // wait (FLUSH_TIMEOUT) acks late: the engine sets `flush_pending`, and
        // that run proves nothing, so it is retried. A run where every attempt
        // was late checks nothing: `checked` fails it.
        const ATTEMPTS: usize = 20;
        let mut checked = 0;
        for _ in 0..ATTEMPTS {
            let (mut e, events, mut ring_a) = test_engine();
            e.handle(Command::Resume {
                path: path.clone(),
                at: Duration::from_secs(1),
                gain: ReplayGain::default(),
                token: 1,
            });
            settle_load(&mut e);
            consume(&e, &mut ring_a, 0);
            events.try_iter().for_each(drop);
            let shared = e.shared.clone();
            let pos = |s: &Shared| s.position_frames() as f64 / s.out_rate().max(1) as f64;
            let p0 = pos(&shared);
            assert!((p0 - 1.0).abs() < 0.05, "p0 {p0}");

            let sampler = {
                let shared = shared.clone();
                std::thread::spawn(move || {
                    wait_until(|| shared.flush.load(Ordering::Acquire), 5);
                    let sample = (shared.out_rate(), pos(&shared));
                    shared.flush.store(false, Ordering::Release);
                    sample
                })
            };
            let (ring_b, mut ring_b_rx) = rtrb::RingBuffer::new(44100 * 2 * 3 / 10);
            e.handle(Command::SetOutput {
                ring: ring_b,
                rate: 44100,
                generation: 0,
            });
            let (rate, p) = sampler.join().expect("sampler thread");
            if e.flush_pending {
                continue;
            }
            checked += 1;
            assert_eq!(rate, 48000, "new rate published before the rebase");
            assert!((p - p0).abs() < 0.005, "position jumped to {p} (was {p0})");
            assert_eq!(shared.out_rate(), 44100);
            assert!(
                (pos(&shared) - p0).abs() < 0.005,
                "position after reopen {} (was {p0})",
                pos(&shared)
            );
            let seen: Vec<Event> = events.try_iter().collect();
            assert!(
                seen.iter().any(|ev| matches!(ev, Event::Seeked { .. })),
                "{seen:?}"
            );
            assert!(
                !seen
                    .iter()
                    .any(|ev| matches!(ev, Event::StateChanged(PlayerState::Playing))),
                "paused engine started playing across a reopen"
            );
            assert_eq!(e.state, PlayerState::Paused);

            // Play at the new rate: 4410 frames are 0.1 s at 44.1 kHz.
            e.handle(Command::Play);
            assert!(
                e.needs_tick(Instant::now()),
                "engine idle after Play across a reopen"
            );
            e.fill();
            assert!(ring_b_rx.slots() > 0, "nothing reached the new ring");
            while ring_b_rx.pop().is_ok() {}
            shared.consumed.fetch_add(4410, Ordering::AcqRel);
            let p1 = pos(&shared);
            assert!(
                (p1 - (p0 + 0.1)).abs() < 0.002,
                "position {p1}, want {}",
                p0 + 0.1
            );
            break;
        }
        assert!(
            checked > 0,
            "every attempt acked after FLUSH_TIMEOUT: nothing was checked"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn idle_engine_wakes_on_commands_and_exits_on_disconnect() {
        let dir = std::env::temp_dir().join(format!("khz-idle-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.wav");
        crate::library::scanner::tests::write_wav(&path, 8000);

        let t = spawn_engine();

        // Stopped: the engine is blocked on the channel and must still react.
        t.tx.send(Command::Load {
            path,
            play: true,
            gain: ReplayGain::default(),
            token: 1,
        })
        .unwrap();
        wait_for(
            &t.events,
            |e| matches!(e, Event::StateChanged(PlayerState::Playing)),
            5,
        );
        t.tx.send(Command::Stop).unwrap();
        wait_for(
            &t.events,
            |e| matches!(e, Event::StateChanged(PlayerState::Stopped)),
            5,
        );

        // Dropping the sender while blocked ends the thread.
        t.finish(false);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Polls `cond` every millisecond; panics after `secs` seconds.
    fn wait_until(cond: impl Fn() -> bool, secs: u64) {
        let start = Instant::now();
        while !cond() {
            assert!(
                start.elapsed() < Duration::from_secs(secs),
                "condition not met in {secs} s"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn test_engine() -> (Engine, Receiver<Event>, rtrb::Consumer<f32>) {
        let shared = Arc::new(Shared::new(1.0, 0.0));
        let (ring, ring_rx) = rtrb::RingBuffer::new(TEST_RING);
        let (ev_tx, ev_rx) = crossbeam_channel::unbounded();
        let mut e = Engine::new(ev_tx, shared, ring, egui::Context::default());
        // A busy machine must not make a healthy call late.
        e.call_wait = Duration::from_secs(10);
        (e, ev_rx, ring_rx)
    }

    /// A source opened as `path`, behind its own thread.
    fn lent_source(
        released: &Released,
        path: &Path,
        source: Box<dyn symphonia::core::io::MediaSource>,
    ) -> anyhow::Result<Reader> {
        Decoder::open_source(path, source).map(|d| Reader::spawn(d, released))
    }

    /// Delivers the answers of the opens, as the run loop would, until no pick is left.
    fn settle_load(e: &mut Engine) {
        while e.opening.is_some() {
            let r = recv_opened(e);
            e.opened(r);
        }
    }

    /// Waits for the next open of a picked file to report (any id).
    fn recv_opened(e: &Engine) -> Opened {
        e.opened_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("open result")
    }

    impl Engine {
        /// A pick and its open, in one step.
        fn load(&mut self, path: PathBuf, play: bool, gain: ReplayGain, token: LoadToken) {
            let then = if play {
                PlayerState::Playing
            } else {
                PlayerState::Stopped
            };
            self.start_load(path, then, Duration::ZERO, gain, token);
            settle_load(self);
        }
    }

    /// Waits for the next background open to report (any generation).
    fn recv_prefetch(e: &Engine) -> Prefetched {
        e.prefetch_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("prefetch result")
    }

    /// Drops the engine's own sender: from now on only in-flight opens hold one.
    fn detach_prefetch_tx(e: &mut Engine) {
        e.prefetch_tx = crossbeam_channel::unbounded().0;
    }

    /// Every open has reported and no further one is in flight: the channel is
    /// disconnected once the last open thread drops its sender.
    fn assert_no_more_prefetch(e: &Engine) {
        assert!(
            matches!(
                e.prefetch_rx.recv_timeout(Duration::from_secs(5)),
                Err(crossbeam_channel::RecvTimeoutError::Disconnected)
            ),
            "an extra open was started"
        );
    }

    /// `prefetch` and wait until its result is applied, as the run loop would.
    fn prefetch_now(e: &mut Engine, path: PathBuf) {
        prefetch_now_gain(e, path, ReplayGain::default());
    }

    fn prefetch_now_gain(e: &mut Engine, path: PathBuf, gain: ReplayGain) {
        e.prefetch(Some((path, gain, 2)));
        let r = recv_prefetch(e);
        e.prefetched(r);
        assert!(e.pending.is_none() && e.next.is_some());
    }

    #[test]
    fn prefetch_result_from_old_generation_is_ignored() {
        let dir = crate::config::test_dir("engine-prefetch-gen");
        let [a, b] = ["a.wav", "b.wav"].map(|n| dir.join(n));
        for p in [&a, &b] {
            crate::library::scanner::tests::write_wav(p, 800);
        }
        let (mut e, _events, _ring) = test_engine();
        e.prefetch(Some((a.clone(), ReplayGain::default(), 2)));
        e.prefetch(Some((b.clone(), ReplayGain::default(), 2)));
        // Same path again while in flight: no new open.
        e.prefetch(Some((b.clone(), ReplayGain::default(), 2)));
        assert_eq!(e.pending.as_ref(), Some(&b));
        detach_prefetch_tx(&mut e);
        // Deliver A's stale result last, the worst order.
        let mut results = [recv_prefetch(&e), recv_prefetch(&e)];
        results.sort_by_key(|r| r.1 == a);
        for r in results {
            e.prefetched(r);
        }
        assert_no_more_prefetch(&e);
        assert!(e.pending.is_none());
        assert_eq!(e.next.as_ref().map(|(p, ..)| p), Some(&b));

        // A stop makes an open in flight stale too.
        (e.prefetch_tx, e.prefetch_rx) = crossbeam_channel::unbounded();
        e.prefetch(Some((a, ReplayGain::default(), 2)));
        e.stop();
        let r = recv_prefetch(&e);
        e.prefetched(r);
        assert!(e.next.is_none() && e.pending.is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn load_during_pending_transition_emits_no_advanced() {
        let dir = crate::config::test_dir("engine-pending");
        let [a, b, c] = ["a.wav", "b.wav", "c.wav"].map(|n| dir.join(n));
        for p in [&a, &b, &c] {
            crate::library::scanner::tests::write_wav(p, 800);
        }
        let (mut e, events, mut ring) = test_engine();
        e.load(a, true, ReplayGain::default(), 1);
        consume(&e, &mut ring, 0);
        prefetch_now(&mut e, b.clone());
        // A is shorter than the ring: decoding runs into B without any of A
        // being played, so the switch to B is pending.
        e.fill();
        assert_eq!(e.transitions.len(), 1);
        assert_eq!(e.last_path.as_deref(), Some(dir.join("a.wav").as_path()));

        e.load(c.clone(), true, ReplayGain::default(), 1);
        consume(&e, &mut ring, 0);
        let evs: Vec<Event> = events.try_iter().collect();
        assert!(
            !evs.iter().any(|ev| matches!(ev, Event::Advanced { .. })),
            "{evs:?}"
        );
        assert!(
            matches!(evs.last(), Some(Event::Loaded { info: i, .. }) if i.path == c),
            "{evs:?}"
        );

        // Stop drops a pending switch too, and Play then restarts the audible track.
        while ring.pop().is_ok() {}
        prefetch_now(&mut e, b);
        e.fill();
        assert_eq!(e.transitions.len(), 1);
        e.stop();
        assert!(
            !events
                .try_iter()
                .any(|ev| matches!(ev, Event::Advanced { .. }))
        );
        assert_eq!(e.last_path.as_ref(), Some(&c));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_last_pick_wins_in_any_order() {
        let dir = crate::config::test_dir("engine-last-pick");
        let [a, b] = ["a.wav", "b.wav"].map(|n| dir.join(n));
        for p in [&a, &b] {
            crate::library::scanner::tests::write_wav(p, 8000);
        }
        let load = (PlayerState::Playing, Duration::ZERO);
        let resume = (PlayerState::Paused, Duration::from_millis(500));
        for (first, second) in [(load, load), (resume, load), (load, resume)] {
            for newest_first in [false, true] {
                let (mut e, events, _ring) = test_engine();
                let gain = ReplayGain::default();
                e.start_load(a.clone(), first.0, first.1, gain, 1);
                e.start_load(b.clone(), second.0, second.1, gain, 2);
                let mut results = [recv_opened(&e), recv_opened(&e)];
                results.sort_by_key(|r| r.0);
                if newest_first {
                    results.reverse();
                }
                for r in results {
                    e.opened(r);
                }
                let loaded: Vec<LoadToken> = events
                    .try_iter()
                    .filter_map(|ev| match ev {
                        Event::Loaded { token, .. } => Some(token),
                        _ => None,
                    })
                    .collect();
                assert_eq!(loaded, [2], "newest first: {newest_first}");
                assert_eq!(e.cur.as_ref().map(|c| &c.decoder.info.path), Some(&b));
                assert_eq!(e.state, second.0);
                assert!(e.opening.is_none());
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_pick_during_a_join_silences_it() {
        let dir = crate::config::test_dir("engine-pick-during-join");
        let [a, b, c] = ["a.wav", "b.wav", "c.wav"].map(|n| dir.join(n));
        for p in [&a, &b, &c] {
            crate::library::scanner::tests::write_wav(p, 800);
        }
        let (mut e, events, mut ring) = test_engine();
        e.load(a, true, ReplayGain::default(), 1);
        consume(&e, &mut ring, 0);
        prefetch_now(&mut e, b);
        e.fill();
        assert_eq!(e.transitions.len(), 1);
        events.try_iter().for_each(drop);

        e.start_load(
            c,
            PlayerState::Playing,
            Duration::ZERO,
            ReplayGain::default(),
            3,
        );
        let pushed = e.pushed_total;
        for _ in 0..50 {
            e.fill();
            e.check_progress();
            consume(&e, &mut ring, 777);
        }
        let evs: Vec<Event> = events.try_iter().collect();
        assert!(
            !evs.iter()
                .any(|ev| matches!(ev, Event::Advanced { .. } | Event::TrackEnded { .. })),
            "{evs:?}"
        );
        assert_eq!(e.pushed_total, pushed);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A named pipe with no writer blocks the open thread, as a hung mount does.
    #[cfg(unix)]
    #[test]
    fn a_blocked_open_does_not_block_the_engine() {
        let dir = crate::config::test_dir("engine-hung-fifo");
        let pipe = dir.join("pipe.wav");
        let made = std::process::Command::new("mkfifo")
            .arg(&pipe)
            .status()
            .is_ok_and(|s| s.success());
        if !made {
            return;
        }
        let path = dir.join("t.wav");
        crate::library::scanner::tests::write_wav(&path, 8000 * 4);
        let load = |path: &Path, token| Command::Load {
            path: path.to_path_buf(),
            play: true,
            gain: ReplayGain::default(),
            token,
        };

        let t = spawn_engine();
        t.tx.send(load(&pipe, 1)).unwrap();
        t.tx.send(load(&path, 2)).unwrap();
        wait_for(
            &t.events,
            |e| matches!(e, Event::Loaded { token: 2, .. }),
            5,
        );
        wait_until(|| t.pos() > Duration::ZERO, 5);
        t.finish(true);

        // Quit while a file hangs.
        let t = spawn_engine();
        t.tx.send(load(&pipe, 1)).unwrap();
        t.finish(true);

        // Frees the open threads. Read and write: a write-only open would block if
        // neither had reached its `open` yet.
        drop(
            std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&pipe)
                .unwrap(),
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Starts opening `path` to play, with no offset.
    fn pick(e: &mut Engine, path: &Path, token: LoadToken) {
        e.start_load(
            path.to_path_buf(),
            PlayerState::Playing,
            Duration::ZERO,
            ReplayGain::default(),
            token,
        );
    }

    #[test]
    fn play_pause_and_seek_apply_to_the_opening_file() {
        let dir = crate::config::test_dir("engine-opening-commands");
        let path = dir.join("t.wav");
        crate::library::scanner::tests::write_wav(&path, 8000 * 4);
        let seeked = |evs: &[Event]| -> Vec<Duration> {
            evs.iter()
                .filter_map(|ev| match ev {
                    Event::Seeked { pos, .. } => Some(*pos),
                    _ => None,
                })
                .collect()
        };
        // Sends `cmds` while the file opens, then delivers the answer.
        let run = |cmds: Vec<Command>| {
            let (mut e, events, _ring) = test_engine();
            pick(&mut e, &path, 1);
            for c in cmds {
                assert!(e.handle(c));
            }
            settle_load(&mut e);
            let evs: Vec<Event> = events.try_iter().collect();
            assert!(e.cur.is_some(), "{evs:?}");
            (e.state, seeked(&evs))
        };
        assert_eq!(run(vec![Command::Pause]), (PlayerState::Paused, vec![]));
        assert_eq!(
            run(vec![Command::Pause, Command::Play]),
            (PlayerState::Playing, vec![])
        );
        let at = Duration::from_millis(1500);
        assert_eq!(
            run(vec![
                Command::Seek(Duration::from_secs(1)),
                Command::SeekRelMs(500),
            ]),
            (PlayerState::Playing, vec![at])
        );
        assert_eq!(
            run(vec![
                Command::Seek(Duration::from_secs(1)),
                Command::SeekRelMs(-5000),
            ]),
            (PlayerState::Playing, vec![])
        );
        // Pause keeps the seek; Play on a playing pick clears it.
        assert_eq!(
            run(vec![Command::Seek(at), Command::Pause]),
            (PlayerState::Paused, vec![at])
        );
        assert_eq!(
            run(vec![Command::Seek(at), Command::Play]),
            (PlayerState::Playing, vec![])
        );

        // Over a playing track the state follows the key at once, so that the
        // next press does the opposite.
        let (mut e, events, _ring) = test_engine();
        e.load(path.clone(), true, ReplayGain::default(), 1);
        pick(&mut e, &path, 2);
        e.handle(Command::Pause);
        assert_eq!(e.state, PlayerState::Paused);
        e.handle(Command::Play);
        assert_eq!(e.state, PlayerState::Playing);
        settle_load(&mut e);
        assert_eq!(e.state, PlayerState::Playing);

        events.try_iter().for_each(drop);
        let missing = dir.join("missing.wav");
        pick(&mut e, &missing, 3);
        e.handle(Command::Pause);
        settle_load(&mut e);
        let evs: Vec<Event> = events.try_iter().collect();
        assert!(
            evs.iter().any(|ev| matches!(
                ev,
                Event::LoadFailed { path, play: false, token: 3, .. } if *path == missing
            )),
            "{evs:?}"
        );
        assert_eq!(e.state, PlayerState::Stopped);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn stop_drops_the_opening_file() {
        let dir = crate::config::test_dir("engine-opening-stop");
        let path = dir.join("t.wav");
        crate::library::scanner::tests::write_wav(&path, 8000);
        let (mut e, events, _ring) = test_engine();
        pick(&mut e, &path, 7);
        e.handle(Command::Stop);
        let r = recv_opened(&e);
        e.opened(r);
        let evs: Vec<Event> = events.try_iter().collect();
        assert!(
            !evs.iter().any(|ev| matches!(ev, Event::Loaded { .. })),
            "{evs:?}"
        );
        assert!(e.cur.is_none());
        assert_eq!(e.state, PlayerState::Stopped);

        e.handle(Command::Play);
        assert_eq!(e.opening.as_ref().map(|o| &o.path), Some(&path));
        settle_load(&mut e);
        let evs: Vec<Event> = events.try_iter().collect();
        assert!(
            evs.iter()
                .any(|ev| matches!(ev, Event::Loaded { token: 7, .. })),
            "{evs:?}"
        );
        assert_eq!(e.state, PlayerState::Playing);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn speed_and_output_changes_reach_the_opening_file() {
        let dir = crate::config::test_dir("engine-opening-output");
        let path = dir.join("t.wav");
        crate::library::scanner::tests::write_wav(&path, 8000);
        let (mut e, events, _ring) = test_engine();
        pick(&mut e, &path, 1);
        e.handle(Command::SetSpeed(1.5));
        let (ring, mut ring_rx) = rtrb::RingBuffer::new(44100 * 2 * 3 / 10);
        e.handle(Command::SetOutput {
            ring,
            rate: 44100,
            generation: 0,
        });
        settle_load(&mut e);
        assert_eq!(e.shared.speed(), 1.5);
        assert_eq!(e.position(), Duration::ZERO);
        let start = e.pushed_total;
        run_to_end(&mut e, &events, &mut ring_rx);
        // 1 s of file at speed 1.5 and 44.1 kHz.
        let frames = e.pushed_total - start;
        assert!((frames - 29_400).abs() < 300, "{frames} frames");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_unanswered_file_is_reported_once() {
        let dir = crate::config::test_dir("engine-unanswered");
        let [a, b, c] = ["a.wav", "b.wav", "c.wav"].map(|n| dir.join(n));
        for p in [&a, &b, &c] {
            crate::library::scanner::tests::write_wav(p, 8000);
        }
        // (state before the pick, state the pick asks for, Pause sent meanwhile)
        for (before, then, pause) in [
            (PlayerState::Stopped, PlayerState::Playing, false),
            (PlayerState::Playing, PlayerState::Playing, false),
            (PlayerState::Playing, PlayerState::Playing, true),
            (PlayerState::Paused, PlayerState::Playing, false),
            (PlayerState::Stopped, PlayerState::Paused, false),
        ] {
            let case = format!("{before:?} {then:?} pause: {pause}");
            let (mut e, events, mut ring) = test_engine();
            if before != PlayerState::Stopped {
                e.load(c.clone(), true, ReplayGain::default(), 1);
                if before == PlayerState::Paused {
                    e.handle(Command::Pause);
                }
                consume(&e, &mut ring, 0);
            }
            e.start_load(a.clone(), then, Duration::ZERO, ReplayGain::default(), 5);
            if pause {
                e.handle(Command::Pause);
            }
            e.prefetch(Some((b.clone(), ReplayGain::default(), 6)));
            let r = recv_prefetch(&e);
            e.prefetched(r);
            assert!(e.next.is_some(), "{case}");
            let answer = recv_opened(&e);
            events.try_iter().for_each(drop);
            let since = e.opening.as_ref().expect("opening").since;

            e.check_open(since + OPEN_DEADLINE - Duration::from_millis(1));
            assert!(events.is_empty(), "{case}");
            assert!(e.needs_tick(Instant::now()), "{case}");

            e.check_open(since + OPEN_DEADLINE);
            e.check_open(since + OPEN_DEADLINE * 2);
            let evs: Vec<Event> = events.try_iter().collect();
            let failed: Vec<_> = evs
                .iter()
                .filter_map(|ev| match ev {
                    Event::LoadFailed {
                        path, play, token, ..
                    } => Some((path.clone(), *play, *token)),
                    _ => None,
                })
                .collect();
            assert_eq!(failed, [(a.clone(), false, 5)], "{case}");
            assert_eq!(e.state, PlayerState::Stopped, "{case}");
            assert!(e.last_path.is_none() && e.next.is_none(), "{case}");
            assert!(!e.needs_tick(Instant::now()), "{case}");

            let pushed = e.pushed_total;
            e.opened(answer);
            e.fill();
            e.check_progress();
            e.handle(Command::Play);
            let evs: Vec<Event> = events.try_iter().collect();
            assert!(evs.is_empty(), "{case}: {evs:?}");
            assert_eq!(e.pushed_total, pushed, "{case}");
            assert!(e.cur.is_none() && e.opening.is_none(), "{case}");
        }

        // A newer pick gets its own time.
        let (mut e, events, _ring) = test_engine();
        pick(&mut e, &a, 1);
        let first = Instant::now() - Duration::from_secs(9);
        e.opening.as_mut().expect("opening").since = first;
        pick(&mut e, &b, 2);
        e.check_open(first + OPEN_DEADLINE);
        assert!(events.is_empty());
        assert_eq!(e.opening.as_ref().map(|o| &o.path), Some(&b));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn stuck_opens_are_bounded_per_folder() {
        let dir = crate::config::test_dir("engine-stuck-opens");
        std::fs::create_dir_all(dir.join("other")).unwrap();
        let [a, b, other] = ["a.wav", "b.wav", "other/c.wav"].map(|n| dir.join(n));
        for p in [&a, &b, &other] {
            crate::library::scanner::tests::write_wav(p, 800);
        }
        let stuck = dir.join("stuck.wav");
        let (mut e, _events, _ring) = test_engine();
        // As one file picked `MAX_OPENS` times on a mount that does not answer.
        e.opens = vec![stuck.clone(); MAX_OPENS];
        let started = |e: &Engine| e.opening.as_ref().expect("opening").started;

        pick(&mut e, &a, 1);
        e.prefetch(Some((b.clone(), ReplayGain::default(), 2)));
        assert!(!started(&e));
        assert!(e.pending.is_none());
        assert_eq!(e.opens.len(), MAX_OPENS);

        pick(&mut e, &other, 3);
        assert!(started(&e));
        settle_load(&mut e);
        assert_eq!(e.cur.as_ref().map(|c| &c.decoder.info.path), Some(&other));
        assert_eq!(e.opens.len(), MAX_OPENS);

        // A stuck thread that returns makes room, even with a superseded answer.
        let late: [fn(&mut Engine, PathBuf); 2] = [
            |e, p| e.opened((0, p, Err(anyhow::anyhow!("late")))),
            |e, p| e.prefetched((u64::MAX, p, Err(anyhow::anyhow!("late")))),
        ];
        for answer in late {
            e.opens = vec![stuck.clone(); MAX_OPENS];
            pick(&mut e, &a, 4);
            e.check_open(Instant::now());
            assert!(!started(&e));
            answer(&mut e, stuck.clone());
            e.check_open(Instant::now());
            assert!(started(&e));
            settle_load(&mut e);
            assert_eq!(e.cur.as_ref().map(|c| &c.decoder.info.path), Some(&a));
            assert_eq!(e.opens.len(), MAX_OPENS - 1);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_last_pick_always_wins() {
        #[derive(Clone, Copy, Debug, PartialEq)]
        enum Before {
            Idle,
            Opening,
            Prefetched,
            Joining,
            Reported,
        }
        /// When the answer for a still unanswered A arrives, next to C's.
        #[derive(Clone, Copy, Debug, PartialEq)]
        enum Late {
            BeforeC,
            AfterC,
            Never,
        }
        #[derive(Clone, Copy, Debug)]
        enum End {
            Pick(Late),
            Stop,
            Report,
        }
        use Before::*;
        use End::Pick;
        let dir = crate::config::test_dir("engine-last-always");
        let [a, b, c] = ["a.wav", "b.wav", "c.wav"].map(|n| dir.join(n));
        for p in [&a, &b, &c] {
            crate::library::scanner::tests::write_wav(p, 800);
        }
        let report = |e: &mut Engine| {
            let since = e.opening.as_ref().expect("opening").since;
            e.check_open(since + OPEN_DEADLINE);
        };
        let mut rows = vec![
            (Idle, Pick(Late::Never)),
            (Prefetched, Pick(Late::Never)),
            (Joining, Pick(Late::Never)),
        ];
        for before in [Opening, Reported] {
            for late in [Late::BeforeC, Late::AfterC, Late::Never] {
                rows.push((before, Pick(late)));
            }
        }
        rows.push((Opening, End::Stop));
        rows.push((Opening, End::Report));

        for (before, end) in rows {
            let case = format!("{before:?} {end:?}");
            let (mut e, events, mut ring) = test_engine();
            match before {
                Idle => {}
                Opening | Reported => pick(&mut e, &a, 1),
                Prefetched | Joining => {
                    e.load(a.clone(), true, ReplayGain::default(), 1);
                    consume(&e, &mut ring, 0);
                    prefetch_now(&mut e, b.clone());
                    if before == Joining {
                        e.fill();
                        assert_eq!(e.transitions.len(), 1, "{case}");
                    }
                }
            }
            if before == Reported {
                report(&mut e);
                assert!(e.opening.is_none(), "{case}");
            }
            events.try_iter().for_each(drop);

            let Pick(late) = end else {
                // No newer pick: silence, also with a successor open.
                e.prefetch(Some((b.clone(), ReplayGain::default(), 2)));
                let r = recv_prefetch(&e);
                e.prefetched(r);
                let pushed = e.pushed_total;
                if matches!(end, End::Stop) {
                    e.handle(Command::Stop);
                } else {
                    report(&mut e);
                }
                let answer = recv_opened(&e);
                e.opened(answer);
                for _ in 0..20 {
                    e.fill();
                    e.check_progress();
                    consume(&e, &mut ring, 777);
                }
                let evs: Vec<Event> = events.try_iter().collect();
                assert!(
                    !evs.iter().any(|ev| matches!(
                        ev,
                        Event::Loaded { .. } | Event::Advanced { .. } | Event::TrackEnded { .. }
                    )),
                    "{case}: {evs:?}"
                );
                assert_eq!(e.pushed_total, pushed, "{case}");
                assert!(e.cur.is_none(), "{case}");
                continue;
            };

            pick(&mut e, &c, 3);
            let pending = if matches!(before, Opening | Reported) {
                2
            } else {
                1
            };
            let mut answers: Vec<Opened> = (0..pending).map(|_| recv_opened(&e)).collect();
            answers.sort_by_key(|r| r.0);
            let of_c = answers.pop().expect("answer of C");
            let of_a = answers.pop();
            match (of_a, late) {
                (Some(of_a), Late::BeforeC) => {
                    e.opened(of_a);
                    e.opened(of_c);
                }
                (Some(of_a), Late::AfterC) => {
                    e.opened(of_c);
                    e.opened(of_a);
                }
                _ => e.opened(of_c),
            }
            let evs = run_to_end(&mut e, &events, &mut ring);
            let loaded: Vec<(&Path, LoadToken)> = evs
                .iter()
                .filter_map(|ev| match ev {
                    Event::Loaded { info, token } => Some((info.path.as_path(), *token)),
                    _ => None,
                })
                .collect();
            assert_eq!(loaded, [(c.as_path(), 3)], "{case}");
            assert!(
                !evs.iter().any(|ev| matches!(ev, Event::Advanced { .. })),
                "{case}: {evs:?}"
            );
            let ended: Vec<LoadToken> = evs
                .iter()
                .filter_map(|ev| match ev {
                    Event::TrackEnded { token } => Some(*token),
                    _ => None,
                })
                .collect();
            assert_eq!(ended, [3], "{case}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_successor_that_opens_before_its_pick_joins_without_a_gap() {
        let dir = crate::config::test_dir("engine-successor-first");
        let [a, b] = ["a.wav", "b.wav"].map(|n| dir.join(n));
        // At the output rate, so file frames are output frames.
        write_tone_wav(&a, 48000, 0, 4800, 440.0);
        write_tone_wav(&b, 48000, 0, 2400, 440.0);
        for revoked in [false, true] {
            let (mut e, events, mut ring) = test_engine();
            pick(&mut e, &a, 1);
            let start = e.pushed_total;
            e.handle(Command::PrefetchNext(Some((
                b.clone(),
                ReplayGain::default(),
                2,
            ))));
            let successor = recv_prefetch(&e);
            e.prefetched(successor);
            if revoked {
                e.handle(Command::PrefetchNext(None));
            }
            settle_load(&mut e);
            let seen: Vec<(&str, LoadToken)> = run_to_end(&mut e, &events, &mut ring)
                .iter()
                .filter_map(|ev| match ev {
                    Event::Loaded { token, .. } => Some(("loaded", *token)),
                    Event::Advanced { token, .. } => Some(("advanced", *token)),
                    Event::TrackEnded { token } => Some(("ended", *token)),
                    _ => None,
                })
                .collect();
            let (want, frames): (&[_], i64) = if revoked {
                (&[("loaded", 1), ("ended", 1)], 4800)
            } else {
                (&[("loaded", 1), ("advanced", 2), ("ended", 2)], 4800 + 2400)
            };
            assert_eq!(seen, want, "revoked: {revoked}");
            assert_eq!(e.pushed_total - start, frames, "revoked: {revoked}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A pick held back by `MAX_OPENS` starts only from the `check_open` of the
    /// run loop, so this covers that call without waiting for the deadline.
    #[cfg(unix)]
    #[test]
    fn the_run_loop_starts_a_held_back_pick() {
        let dir = crate::config::test_dir("engine-held-back");
        let pipe = dir.join("pipe.wav");
        let made = std::process::Command::new("mkfifo")
            .arg(&pipe)
            .status()
            .is_ok_and(|s| s.success());
        if !made {
            return;
        }
        let path = dir.join("t.wav");
        crate::library::scanner::tests::write_wav(&path, 8000);
        let load = |path: &Path, token| Command::Load {
            path: path.to_path_buf(),
            play: true,
            gain: ReplayGain::default(),
            token,
        };
        let loaded = |e: &Event| matches!(e, Event::Loaded { token: 0, .. });

        let t = spawn_engine();
        for token in 1..=MAX_OPENS as LoadToken {
            t.tx.send(load(&pipe, token)).unwrap();
        }
        t.tx.send(load(&path, 0)).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        assert!(!t.events.try_iter().any(|e| loaded(&e)), "not held back");

        // Frees the open threads. Again and again: one may not have reached its
        // `open` yet. Read and write, so that this open never blocks.
        wait_until(
            || {
                drop(
                    std::fs::OpenOptions::new()
                        .read(true)
                        .write(true)
                        .open(&pipe)
                        .unwrap(),
                );
                std::thread::sleep(Duration::from_millis(10));
                t.events.try_iter().any(|e| loaded(&e))
            },
            5,
        );
        t.finish(true);
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn ms(t0: Instant, n: u64) -> Instant {
        t0 + Duration::from_millis(n)
    }

    #[test]
    fn stall_watch_trips_after_timeout_only_while_armed() {
        let t0 = Instant::now();
        let mut w = StallWatch::new(t0);
        assert!(!w.check(true, 10, ms(t0, 0)));
        assert!(!w.check(true, 10, ms(t0, 999)));
        assert!(w.check(true, 10, ms(t0, 1000)));
        assert!(!w.check(true, 10, ms(t0, 1005)));

        let mut w = StallWatch::new(t0);
        assert!(!w.check(true, 10, ms(t0, 0)));
        assert!(!w.check(true, 11, ms(t0, 500)));
        assert!(!w.check(true, 11, ms(t0, 1000)));
        assert!(w.check(true, 11, ms(t0, 1500)));

        let mut w = StallWatch::new(t0);
        assert!(!w.check(false, 10, ms(t0, 0)));
        assert!(!w.check(false, 10, ms(t0, 5000)));
    }

    #[test]
    fn stall_watch_ignores_time_spent_disarmed() {
        let t0 = Instant::now();
        let mut w = StallWatch::new(t0);
        assert!(!w.check(false, 10, ms(t0, 0)));
        assert!(!w.check(true, 10, ms(t0, 60_000)));
        assert!(!w.check(true, 10, ms(t0, 60_999)));
        assert!(w.check(true, 10, ms(t0, 61_000)));
    }

    #[test]
    fn check_stall_sets_device_lost_only_when_playing_with_frames() {
        let dir = crate::config::test_dir("engine-stall");
        let path = dir.join("t.wav");
        crate::library::scanner::tests::write_wav(&path, 8000 * 2);
        let (mut e, _events, mut ring_rx) = test_engine();
        e.load(path, true, ReplayGain::default(), 1);
        consume(&e, &mut ring_rx, 0);
        e.fill();
        let t0 = Instant::now();
        let lost = |e: &Engine| e.shared.device_lost.load(Ordering::Acquire);

        e.set_state(PlayerState::Paused);
        e.check_stall(ms(t0, 0));
        e.check_stall(ms(t0, 2000));
        assert!(!lost(&e));

        e.set_state(PlayerState::Playing);
        e.check_stall(ms(t0, 3000));
        assert!(!lost(&e));
        e.check_stall(ms(t0, 4000));
        assert!(lost(&e));

        e.shared.device_lost.store(false, Ordering::Release);
        e.stop();
        e.check_stall(ms(t0, 5000));
        e.check_stall(ms(t0, 7000));
        assert!(!lost(&e));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn needs_tick_only_briefly_while_paused_with_a_transition() {
        let (mut e, _ev, _ring) = test_engine();
        e.transitions.push_back((
            0,
            TrackInfo {
                path: "t.wav".into(),
                sample_rate: Some(48000),
                channels: Some(2),
                duration: None,
                kbps: None,
                codec: "pcm".into(),
            },
            ReplayGain::default(),
            2,
        ));
        e.state = PlayerState::Paused;
        let t = e.state_since;
        assert!(e.needs_tick(t));
        assert!(!e.needs_tick(t + PAUSE_SETTLE));

        e.transitions.clear();
        e.state = PlayerState::Playing;
        assert!(e.needs_tick(t + Duration::from_secs(10)));
        e.state = PlayerState::Paused;
        assert!(!e.needs_tick(t));
    }

    #[test]
    fn set_output_switches_ring_and_rate() {
        let dir = crate::config::test_dir("engine-set-output");
        let path = dir.join("t.wav");
        crate::library::scanner::tests::write_wav(&path, 8000 * 2);
        let (mut e, events, mut old_rx) = test_engine();
        e.load(path, true, ReplayGain::default(), 1);
        consume(&e, &mut old_rx, 0);
        e.fill();
        // The callback played 100 ms of it.
        let heard = 4800;
        for _ in 0..heard * 2 {
            old_rx.pop().unwrap();
        }
        e.shared.consumed.fetch_add(heard, Ordering::AcqRel);
        assert!((e.position().as_secs_f64() - 0.1).abs() < 1e-6);
        let old_left = old_rx.slots();
        events.try_iter().for_each(drop);

        let (ring, mut new_rx) = rtrb::RingBuffer::new(44100 * 2 * 3 / 10);
        assert!(e.handle(Command::SetOutput {
            ring,
            rate: 44100,
            generation: 0
        }));
        assert_eq!(e.out_rate, 44100);
        assert_eq!(e.shared.out_rate(), 44100);
        assert_eq!(e.state, PlayerState::Playing);
        let pos = e.position().as_secs_f64();
        assert!((pos - 0.1).abs() < 0.010, "position {pos}");
        assert!(
            events
                .try_iter()
                .any(|ev| matches!(ev, Event::Seeked { .. }))
        );

        consume(&e, &mut new_rx, 0);
        e.fill();
        assert!(old_rx.is_abandoned());
        assert_eq!(old_rx.slots(), old_left, "frames went to the old ring");
        let queued = new_rx.slots();
        assert!(queued > 0, "nothing reached the new ring");
        assert_eq!(e.pushed_total - e.consumed(), queued as i64 / 2);
        // 1.9 s left at 44.1 kHz is far more than the ring holds.
        assert_eq!(queued, 44100 * 2 * 3 / 10);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn set_output_during_pending_flush_restarts_at_the_seek_target() {
        let dir = crate::config::test_dir("engine-set-output-flush");
        let path = dir.join("t.wav");
        crate::library::scanner::tests::write_wav(&path, 8000 * 4);
        let (mut e, events, mut old_rx) = test_engine();
        e.load(path, true, ReplayGain::default(), 1);
        consume(&e, &mut old_rx, 0);
        e.fill();
        consume(&e, &mut old_rx, 4800);
        // No callback acks the flush; old frames keep playing.
        e.handle(Command::Seek(Duration::from_secs(2)));
        assert!(e.shared.flush.load(Ordering::Acquire));
        play_unacked(&e, &mut old_rx, 4800);
        events.try_iter().for_each(drop);
        let (ring, _new_rx) = rtrb::RingBuffer::new(44100 * 2 * 3 / 10);
        e.handle(Command::SetOutput {
            ring,
            rate: 44100,
            generation: 0,
        });
        let seeked: Vec<Duration> = events
            .try_iter()
            .filter_map(|ev| match ev {
                Event::Seeked { pos, .. } => Some(pos),
                _ => None,
            })
            .collect();
        assert_eq!(seeked.len(), 1);
        let got = seeked[0].as_secs_f64();
        assert!((got - 2.0).abs() <= 0.001, "seeked to {got}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn set_output_during_pending_transition_restarts_successor() {
        let dir = crate::config::test_dir("engine-set-output-pending");
        let [a, b] = ["a.wav", "b.wav"].map(|n| dir.join(n));
        for p in [&a, &b] {
            crate::library::scanner::tests::write_wav(p, 800);
        }
        let (mut e, events, mut old_rx) = test_engine();
        e.load(a, true, ReplayGain::default(), 1);
        consume(&e, &mut old_rx, 0);
        prefetch_now(&mut e, b.clone());
        e.fill();
        assert_eq!(e.transitions.len(), 1);
        events.try_iter().for_each(drop);

        let (ring, mut new_rx) = rtrb::RingBuffer::new(1024);
        e.handle(Command::SetOutput {
            ring,
            rate: 44100,
            generation: 0,
        });
        consume(&e, &mut new_rx, 0);
        let evs: Vec<Event> = events.try_iter().collect();
        assert!(
            matches!(evs.first(), Some(Event::Advanced { info: i, .. }) if i.path == b),
            "{evs:?}"
        );
        assert!(e.transitions.is_empty());
        assert_eq!(e.last_path.as_ref(), Some(&b));
        assert_eq!(e.position(), Duration::ZERO);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn set_speed_to_current_value_does_nothing() {
        let dir = crate::config::test_dir("engine-speed-noop");
        let path = dir.join("t.wav");
        crate::library::scanner::tests::write_wav(&path, 8000 * 2);
        let (mut e, events, mut ring) = test_engine();
        e.load(path, true, ReplayGain::default(), 1);
        consume(&e, &mut ring, 0);
        e.fill();
        events.try_iter().for_each(drop);
        let slots = ring.slots();

        assert!(e.handle(Command::SetSpeed(1.0)));
        let evs: Vec<Event> = events.try_iter().collect();
        assert!(evs.is_empty(), "{evs:?}");
        assert!(!e.shared.flush.load(Ordering::Acquire));
        assert_eq!(ring.slots(), slots);

        // A value that snaps to the current speed is a no-op too.
        assert!(e.handle(Command::SetSpeed(1.25)));
        consume(&e, &mut ring, 0);
        events.try_iter().for_each(drop);
        let slots = ring.slots();
        assert!(e.handle(Command::SetSpeed(1.26)));
        let evs: Vec<Event> = events.try_iter().collect();
        assert!(evs.is_empty(), "{evs:?}");
        assert!(!e.shared.flush.load(Ordering::Acquire));
        assert_eq!(ring.slots(), slots);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn set_speed_snaps_and_publishes() {
        let (mut e, _events, _ring) = test_engine();
        e.handle(Command::SetSpeed(1.27));
        assert_eq!(e.speed, 1.25);
        assert_eq!(e.shared.speed(), 1.25);
        e.handle(Command::SetSpeed(f32::NAN));
        assert_eq!(e.speed, 1.0);
        assert_eq!(e.shared.speed(), 1.0);
    }

    #[test]
    fn speed_is_published_only_after_the_clock_is_rebased() {
        let dir = crate::config::test_dir("engine-speed-publish-order");
        let path = dir.join("t.wav");
        crate::library::scanner::tests::write_wav(&path, 8000 * 4);

        // Plays the callback: records the published speed when the engine asks
        // for a flush and acks it, so it observes the state during `respeed`.
        // The engine's flush waits for that ack; every flush is recorded,
        // since `respeed` may flush twice (its own and the seek in
        // `restart_at`) and both happen before the publish. A thread that
        // misses the wait (not scheduled within FLUSH_TIMEOUT) acks late,
        // after the speed was published: the engine sets `flush_pending`, and
        // that run proves nothing, so it is retried on a fresh engine. A run
        // where every attempt was late checks nothing: `checked` fails it.
        const ATTEMPTS: usize = 20;
        let mut checked = 0;
        for _ in 0..ATTEMPTS {
            let (mut e, _events, mut ring) = test_engine();
            e.load(path.clone(), true, ReplayGain::default(), 1);
            consume(&e, &mut ring, 0);
            e.fill();
            consume(&e, &mut ring, 4800);

            let shared = e.shared.clone();
            let stop = Arc::new(AtomicBool::new(false));
            let callback = {
                let shared = shared.clone();
                let stop = stop.clone();
                std::thread::spawn(move || {
                    let mut seen = None;
                    while !stop.load(Ordering::Acquire) {
                        if shared.flush.load(Ordering::Acquire) {
                            seen = Some(shared.speed());
                            shared.flush.store(false, Ordering::Release);
                        }
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    seen
                })
            };

            assert!(e.handle(Command::SetSpeed(1.5)));
            stop.store(true, Ordering::Release);
            let mid = callback.join().expect("callback thread");
            if e.flush_pending {
                continue;
            }
            checked += 1;
            assert_eq!(
                mid,
                Some(1.0),
                "speed published before the clock was rebased"
            );
            assert_eq!(shared.speed(), 1.5);
            break;
        }
        assert!(
            checked > 0,
            "every attempt acked after FLUSH_TIMEOUT: nothing was checked"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn clock_and_length_at_1_5x() {
        let dir = crate::config::test_dir("engine-clock-1-5x");
        let path = dir.join("t.wav");
        crate::library::scanner::tests::write_wav(&path, 8000);
        let (mut e, events, mut ring) = test_engine();
        assert!(e.handle(Command::SetSpeed(1.5)));
        e.load(path, true, ReplayGain::default(), 1);
        consume(&e, &mut ring, 0);
        e.fill();
        events.try_iter().for_each(drop);
        consume(&e, &mut ring, 4800);

        let pos = e.position().as_secs_f64();
        assert!((pos - 0.15).abs() <= 1e-6, "position {pos}");
        let shared_pos = frames_to_time(
            e.shared.position_frames() as i64,
            e.shared.out_rate(),
            e.shared.speed(),
        );
        assert_eq!(shared_pos, e.position());

        let mut ended = false;
        for _ in 0..1000 {
            e.fill();
            e.check_progress();
            if events
                .try_iter()
                .any(|ev| matches!(ev, Event::TrackEnded { .. }))
            {
                ended = true;
                break;
            }
            consume(&e, &mut ring, 777);
        }
        assert!(ended, "no TrackEnded");
        assert!(
            (e.pushed_total - 32000).abs() <= 2,
            "pushed {}",
            e.pushed_total
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Mono 16-bit PCM WAV: `silent` zero frames, then `tone` frames of a `freq`
    /// Hz sine at 0.5 amplitude.
    fn write_tone_wav(path: &std::path::Path, rate: u32, silent: u32, tone: u32, freq: f32) {
        let frames = silent + tone;
        let data_len = frames * 2;
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + data_len).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes()); // PCM
        b.extend_from_slice(&1u16.to_le_bytes()); // mono
        b.extend_from_slice(&rate.to_le_bytes());
        b.extend_from_slice(&(rate * 2).to_le_bytes()); // byte rate
        b.extend_from_slice(&2u16.to_le_bytes());
        b.extend_from_slice(&16u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&data_len.to_le_bytes());
        for n in 0..frames {
            let s = if n < silent {
                0.0
            } else {
                2.0 * std::f32::consts::PI * freq * (n - silent) as f32 / rate as f32
            };
            b.extend_from_slice(&((s.sin() * 0.5 * i16::MAX as f32) as i16).to_le_bytes());
        }
        std::fs::write(path, b).unwrap();
    }

    /// Writes a valid 8 kHz mono 16-bit FLAC of `blocks` silent 16-sample blocks.
    /// Returns the length of the metadata and first frame.
    fn write_silent_flac(path: &std::path::Path, blocks: u32) -> usize {
        fn crc8(bytes: &[u8]) -> u8 {
            let mut c = 0u8;
            for &b in bytes {
                c ^= b;
                for _ in 0..8 {
                    c = if c & 0x80 != 0 {
                        (c << 1) ^ 0x07
                    } else {
                        c << 1
                    };
                }
            }
            c
        }
        fn crc16(bytes: &[u8]) -> u16 {
            let mut c = 0u16;
            for &b in bytes {
                c ^= u16::from(b) << 8;
                for _ in 0..8 {
                    c = if c & 0x8000 != 0 {
                        (c << 1) ^ 0x8005
                    } else {
                        c << 1
                    };
                }
            }
            c
        }
        const BLOCK: u16 = 16;
        let total = u64::from(BLOCK) * u64::from(blocks);
        let mut b = Vec::new();
        b.extend_from_slice(b"fLaC");
        b.extend_from_slice(&[0x80, 0, 0, 34]);
        b.extend_from_slice(&BLOCK.to_be_bytes());
        b.extend_from_slice(&BLOCK.to_be_bytes());
        b.extend_from_slice(&[0; 6]);
        let packed: u64 = (8000u64 << 44) | (15u64 << 36) | total;
        b.extend_from_slice(&packed.to_be_bytes());
        b.extend_from_slice(&[0; 16]);
        let mut first_end = b.len();
        for n in 0..blocks {
            let mut f = vec![0xff, 0xf8, 0x64, 0x08];
            if n < 0x80 {
                f.push(n as u8);
            } else {
                f.extend_from_slice(&[0xC0 | (n >> 6) as u8, 0x80 | (n & 0x3f) as u8]);
            }
            f.push((BLOCK - 1) as u8);
            f.push(crc8(&f));
            f.extend_from_slice(&[0x00, 0x00, 0x00]);
            let crc = crc16(&f);
            f.extend_from_slice(&crc.to_be_bytes());
            if n == 0 {
                first_end = b.len() + f.len();
            }
            b.extend_from_slice(&f);
        }
        std::fs::write(path, b).unwrap();
        first_end
    }

    #[test]
    fn tempo_chain_only_off_unit_speed() {
        let dir = crate::config::test_dir("engine-tempo-chain");
        let path = dir.join("t.wav");
        crate::library::scanner::tests::write_wav(&path, 8000 * 2);
        let (mut e, _events, mut ring) = test_engine();
        e.load(path, true, ReplayGain::default(), 1);
        consume(&e, &mut ring, 0);

        e.handle(Command::SetSpeed(1.5));
        assert!(e.cur.as_ref().unwrap().chain.tempo().is_none());
        e.handle(Command::SetSpeed(1.0));
        e.handle(Command::SetSpeedMode(SpeedMode::Tempo));
        assert_eq!(e.mode, SpeedMode::Tempo);
        assert!(
            e.cur.as_ref().unwrap().chain.tempo().is_none(),
            "Tempo at 1.0 has no stretcher"
        );

        e.handle(Command::SetSpeed(1.5));
        assert_eq!(e.cur.as_ref().unwrap().chain.tempo(), Some(1.5));

        e.handle(Command::SetSpeedMode(SpeedMode::Varispeed));
        assert!(e.cur.as_ref().unwrap().chain.tempo().is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn speed_mode_change_reanchors_only_off_unit_speed() {
        // At 1.0 both modes are the same chain: the mode is only stored.
        let dir = crate::config::test_dir("engine-mode-unit");
        let path = dir.join("t.wav");
        crate::library::scanner::tests::write_wav(&path, 8000 * 2);
        let (mut e, events, mut ring) = test_engine();
        e.load(path, true, ReplayGain::default(), 1);
        consume(&e, &mut ring, 0);
        e.fill();
        consume(&e, &mut ring, 4800);
        events.try_iter().for_each(drop);

        assert!(e.handle(Command::SetSpeedMode(SpeedMode::Tempo)));
        let evs: Vec<Event> = events.try_iter().collect();
        assert!(evs.is_empty(), "{evs:?}");
        assert!(!e.shared.flush.load(Ordering::Acquire));
        assert_eq!(e.mode, SpeedMode::Tempo);
        assert_eq!(e.state, PlayerState::Playing);
        std::fs::remove_dir_all(dir).unwrap();

        // Off unit speed it re-anchors like a speed change.
        let dir = crate::config::test_dir("engine-mode-anchor");
        let [a, b] = ["a.wav", "b.wav"].map(|n| dir.join(n));
        crate::library::scanner::tests::write_wav(&a, 8000 * 4);
        crate::library::scanner::tests::write_wav_rate(&b, 8000, 8000);
        let (mut e, events, mut ring) = test_engine();
        e.handle(Command::SetSpeed(1.5));
        e.load(a, true, ReplayGain::default(), 1);
        consume(&e, &mut ring, 0);
        e.fill();
        consume(&e, &mut ring, 4800);
        e.handle(Command::Pause);
        prefetch_now(&mut e, b.clone());
        events.try_iter().for_each(drop);

        assert!(e.handle(Command::SetSpeedMode(SpeedMode::Tempo)));
        let evs: Vec<Event> = events.try_iter().collect();
        let seeked: Vec<Duration> = evs
            .iter()
            .filter_map(|ev| match ev {
                Event::Seeked { pos, .. } => Some(*pos),
                _ => None,
            })
            .collect();
        assert_eq!(seeked.len(), 1, "{evs:?}");
        let got = seeked[0].as_secs_f64();
        // 4800 output frames at 1.5x are 0.15 s of track time (C3).
        assert!((got - 0.15).abs() <= 0.001, "seeked to {got}");
        assert!(
            !evs.iter().any(|ev| matches!(ev, Event::StateChanged(_))),
            "{evs:?}"
        );
        assert_eq!(e.state, PlayerState::Paused);
        assert_eq!(e.mode, SpeedMode::Tempo);
        assert!(
            e.next.as_ref().is_some_and(|n| n.0 == b),
            "prefetched successor dropped"
        );

        // The same mode twice is a no-op. Ack the seek's flush first.
        consume(&e, &mut ring, 0);
        events.try_iter().for_each(drop);
        assert!(e.handle(Command::SetSpeedMode(SpeedMode::Tempo)));
        let evs: Vec<Event> = events.try_iter().collect();
        assert!(evs.is_empty(), "{evs:?}");
        assert!(!e.shared.flush.load(Ordering::Acquire));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn tempo_track_end_drains_the_tail() {
        let dir = crate::config::test_dir("engine-tempo-end");
        let path = dir.join("t.wav");
        crate::library::scanner::tests::write_wav_rate(&path, 16000, 8000);
        let (mut e, events, mut ring) = test_engine();
        e.handle(Command::SetSpeedMode(SpeedMode::Tempo));
        e.handle(Command::SetSpeed(1.5));
        e.load(path, true, ReplayGain::default(), 1);
        consume(&e, &mut ring, 0);
        events.try_iter().for_each(drop);

        let mut ended = false;
        for _ in 0..2000 {
            e.fill();
            e.check_progress();
            if events
                .try_iter()
                .any(|ev| matches!(ev, Event::TrackEnded { .. }))
            {
                ended = true;
                break;
            }
            consume(&e, &mut ring, 777);
        }
        assert!(ended, "no TrackEnded");
        let want = (16000.0f64 / 1.5 * 48000.0 / 8000.0).round() as i64;
        assert!(
            (e.pushed_total - want).abs() <= 2,
            "pushed {} frames, want {want}",
            e.pushed_total
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_gain_change_while_playing_makes_no_step() {
        use crate::audio::{RG_OFF, RG_TRACK};

        let dir = crate::config::test_dir("engine-gain-step");
        let path = dir.join("t.wav");
        write_tone_wav(&path, 48000, 0, 48000 * 8, 440.0);
        // Plays the tone and alternates between two ReplayGain modes as it sounds.
        let play = |mode: SpeedMode, speed: f32, modes: [u8; 2]| {
            let (mut e, events, mut ring) = test_engine();
            e.shared.rg_mode.store(modes[0], Ordering::Relaxed);
            e.handle(Command::SetSpeedMode(mode));
            e.handle(Command::SetSpeed(speed));
            e.load(path.clone(), true, gain_db(-12.0), 1);
            consume(&e, &mut ring, 0);
            let mut out = Vec::new();
            let mut switches = 0;
            let mut ended = false;
            for _ in 0..2000 {
                e.fill();
                e.check_progress();
                if events
                    .try_iter()
                    .any(|ev| matches!(ev, Event::TrackEnded { .. }))
                {
                    ended = true;
                    break;
                }
                take_left(&e, &mut ring, 777, &mut out);
                if switches < 16 && out.len() >= (switches + 1) * 10_000 {
                    switches += 1;
                    e.shared
                        .rg_mode
                        .store(modes[switches % 2], Ordering::Relaxed);
                }
            }
            assert!(ended, "no TrackEnded");
            assert_eq!(switches, 16);
            out
        };
        let step = |out: &[f32]| {
            out.windows(2)
                .fold(0.0f32, |m, w| m.max((w[1] - w[0]).abs()))
        };
        for (mode, speed) in [(SpeedMode::Varispeed, 1.0), (SpeedMode::Tempo, 1.5)] {
            let tone = step(&play(mode, speed, [RG_OFF, RG_OFF]));
            let out = play(mode, speed, [RG_OFF, RG_TRACK]);
            let peaks: Vec<f32> = out
                .as_chunks::<480>()
                .0
                .iter()
                .map(|w| w.iter().fold(0.0f32, |m, s| m.max(s.abs())))
                .collect();
            let full = peaks.iter().filter(|&&p| p > 0.4).count();
            let reduced = peaks.iter().filter(|p| (0.1..0.15).contains(*p)).count();
            assert!(full > 50, "{mode:?}: {full} windows at full level");
            assert!(reduced > 50, "{mode:?}: {reduced} windows reduced");
            let got = step(&out);
            assert!(
                got <= tone * 1.01,
                "{mode:?}: a step of {got}, the tone makes {tone}"
            );
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn tempo_gain_applied_once() {
        let dir = crate::config::test_dir("engine-tempo-gain");
        let path = dir.join("t.wav");
        write_tone_wav(&path, 48000, 0, 96000, 440.0);
        let (mut e, _events, mut ring) = test_engine();
        let gain = gain_db(-6.0);
        e.shared
            .rg_mode
            .store(crate::audio::RG_TRACK, Ordering::Relaxed);
        e.handle(Command::SetSpeedMode(SpeedMode::Tempo));
        e.handle(Command::SetSpeed(1.5));
        e.load(path, true, gain, 1);
        consume(&e, &mut ring, 0);

        let mut out = Vec::new();
        for _ in 0..2000 {
            e.fill();
            while let Ok(s) = ring.pop() {
                out.push(s);
            }
            // `out` holds every frame popped so far.
            e.shared
                .consumed
                .store(out.len() as u64 / 2, Ordering::Release);
            if e.eof && ring.slots() == 0 {
                break;
            }
        }
        let left: Vec<f32> = out.iter().step_by(2).copied().collect();
        assert!(left.len() > 4, "no output");
        let mid = &left[left.len() / 4..left.len() * 3 / 4];
        let rms = (mid.iter().map(|s| s * s).sum::<f32>() / mid.len() as f32).sqrt();
        let factor = e.shared.rg_factor(&gain);
        let want = 0.5 / std::f32::consts::SQRT_2 * factor;
        assert!(
            (rms - want).abs() <= want * 0.10,
            "rms {rms}, want {want} (factor {factor})"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn prefetched_successor_survives_speed_mode_and_output_changes() {
        for case in ["speed", "mode", "output"] {
            let dir = crate::config::test_dir(&format!("engine-survives-{case}"));
            let [a, b] = ["a.wav", "b.wav"].map(|n| dir.join(n));
            // 1 s: at 1.5x the ring alone holds 0.45 s of it.
            crate::library::scanner::tests::write_wav(&a, 8000);
            crate::library::scanner::tests::write_wav(&b, 800);
            let (mut e, events, mut ring) = test_engine();
            if case == "mode" {
                e.handle(Command::SetSpeed(1.5));
            }
            e.load(a, true, ReplayGain::default(), 1);
            consume(&e, &mut ring, 0);
            prefetch_now(&mut e, b.clone());
            e.fill();
            consume(&e, &mut ring, 2400);
            e.fill();
            assert!(e.transitions.is_empty(), "{case}: already in the window");
            events.try_iter().for_each(drop);

            match case {
                "speed" => {
                    e.handle(Command::SetSpeed(1.5));
                }
                "mode" => {
                    e.handle(Command::SetSpeedMode(SpeedMode::Tempo));
                }
                _ => {
                    let (new_ring, new_rx) = rtrb::RingBuffer::new(44100 * 2 * 3 / 10);
                    e.handle(Command::SetOutput {
                        ring: new_ring,
                        rate: 44100,
                        generation: 0,
                    });
                    ring = new_rx;
                }
            }
            assert!(
                e.next.as_ref().is_some_and(|n| n.0 == b && n.3 == 2),
                "{case}: prefetched successor dropped"
            );

            let mut got = Vec::new();
            for _ in 0..2000 {
                e.fill();
                e.check_progress();
                consume(&e, &mut ring, 777);
                got.extend(
                    events.try_iter().filter(|ev| {
                        matches!(ev, Event::Advanced { .. } | Event::TrackEnded { .. })
                    }),
                );
                if matches!(got.last(), Some(Event::TrackEnded { .. })) {
                    break;
                }
            }
            assert!(
                matches!(
                    &got[..],
                    [
                        Event::Advanced { info, token: 2 },
                        Event::TrackEnded { token: 2 }
                    ] if info.path == b
                ),
                "{case}: {got:?}"
            );
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn open_in_flight_survives_a_speed_change() {
        let dir = crate::config::test_dir("engine-survives-in-flight");
        let [a, b] = ["a.wav", "b.wav"].map(|n| dir.join(n));
        crate::library::scanner::tests::write_wav(&a, 4000);
        crate::library::scanner::tests::write_wav(&b, 800);
        let (mut e, _events, mut ring) = test_engine();
        e.load(a, true, ReplayGain::default(), 1);
        consume(&e, &mut ring, 0);
        e.prefetch(Some((b.clone(), ReplayGain::default(), 2)));
        e.handle(Command::SetSpeed(1.5));
        let r = recv_prefetch(&e);
        e.prefetched(r);
        assert!(
            e.next.as_ref().is_some_and(|n| n.0 == b && n.3 == 2),
            "the open in flight was dropped"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// An engine in Tempo at `speed`, as the app configures it at start-up.
    fn tempo_engine(speed: f32) -> (Engine, Receiver<Event>, rtrb::Consumer<f32>) {
        let (mut e, events, ring) = test_engine();
        e.handle(Command::SetSpeedMode(SpeedMode::Tempo));
        e.handle(Command::SetSpeed(speed));
        (e, events, ring)
    }

    /// Plays `a` with `b` prefetched at 48 kHz and returns everything pushed to
    /// the ring, A's track start and the mark at which B takes over.
    fn engine_output(
        mode: SpeedMode,
        speed: f32,
        a: (&Path, ReplayGain),
        b: (&Path, ReplayGain),
    ) -> (Vec<f32>, i64, i64) {
        let (mut e, events, mut ring) = test_engine();
        e.handle(Command::SetSpeedMode(mode));
        e.handle(Command::SetSpeed(speed));
        e.shared
            .rg_mode
            .store(crate::audio::RG_TRACK, Ordering::Relaxed);
        e.load(a.0.to_path_buf(), true, a.1, 1);
        consume(&e, &mut ring, 0);
        let ts_a = e.shared.track_start.load(Ordering::Acquire);
        prefetch_now_gain(&mut e, b.0.to_path_buf(), b.1);

        let _guard = Watchdog::new(events.clone());
        let mut out = Vec::new();
        let mut mark = None;
        let mut seen = Vec::new();
        for _ in 0..5000 {
            e.fill();
            mark = mark.or_else(|| e.transitions.front().map(|t| t.0));
            e.check_progress();
            seen.extend(events.try_iter());
            while let Ok(s) = ring.pop() {
                out.push(s);
            }
            e.shared
                .consumed
                .store(out.len() as u64 / 2, Ordering::Release);
            if seen
                .iter()
                .any(|ev| matches!(ev, Event::TrackEnded { token: 2 }))
            {
                break;
            }
        }
        let count = |pred: fn(&Event) -> bool| seen.iter().filter(|ev| pred(ev)).count();
        assert_eq!(
            count(|ev| matches!(ev, Event::Advanced { token: 2, .. })),
            1,
            "{seen:?}"
        );
        assert_eq!(count(|ev| matches!(ev, Event::Error { .. })), 0, "{seen:?}");
        assert_eq!(
            count(|ev| matches!(ev, Event::TrackEnded { token: 1 })),
            0,
            "{seen:?}"
        );
        assert_eq!(
            count(|ev| matches!(ev, Event::TrackEnded { token: 2 })),
            1,
            "{seen:?}"
        );
        (out, ts_a, mark.expect("no transition mark"))
    }

    /// The same two tracks through `Decoder`, `Stretcher` and `Resampler`
    /// directly, without `Chain`: the output at 48 kHz and where B starts,
    /// counted from the start of A.
    fn reference_output(
        mode: SpeedMode,
        speed: f32,
        a: (&Path, ReplayGain),
        b: (&Path, ReplayGain),
    ) -> (Vec<f32>, i64) {
        use crate::audio::resample::Resampler;
        use crate::audio::stretch::Stretcher;

        let shared = Shared::new(1.0, 0.0);
        shared
            .rg_mode
            .store(crate::audio::RG_TRACK, Ordering::Relaxed);
        let decode = |(path, gain): (&Path, ReplayGain)| {
            let mut decoder = Decoder::open(path).unwrap();
            let rate = decoder.info.sample_rate.unwrap();
            let mut chunks = Vec::new();
            loop {
                let mut scratch = Vec::new();
                if !decoder.next_frames(&mut scratch).unwrap() {
                    break;
                }
                chunks.push(scratch);
            }
            (rate, shared.rg_factor(&gain), chunks)
        };
        let tracks = [decode(a), decode(b)];
        let mut out: Vec<f32> = Vec::new();
        let mut offset = 0;

        if mode != SpeedMode::Tempo || speed == 1.0 {
            let [(rate_a, g_a, chunks_a), (rate_b, g_b, chunks_b)] = tracks;
            let new_resampler = |rate: u32| Resampler::new(rate, 48000, speed).unwrap();
            let mut resampler = new_resampler(rate_a);
            let mut frames_a = 0;
            for (i, (g, chunks)) in [(g_a, chunks_a), (g_b, chunks_b)].into_iter().enumerate() {
                for mut chunk in chunks {
                    if g != 1.0 {
                        chunk.iter_mut().for_each(|s| *s *= g);
                    }
                    if i == 0 {
                        frames_a += chunk.len() / 2;
                    }
                    resampler.process(&chunk, &mut out).unwrap();
                }
                if i == 0 {
                    if rate_a == rate_b {
                        let ratio = 48000.0 / (rate_a as f64 * speed as f64);
                        offset = (frames_a as f64 * ratio).round() as i64;
                    } else {
                        resampler.finish(&mut out).unwrap();
                        offset = (out.len() / 2) as i64;
                        resampler = new_resampler(rate_b);
                    }
                }
            }
            resampler.finish(&mut out).unwrap();
            return (out, offset);
        }

        let new_chain = |rate: u32| {
            let mut stretch = Stretcher::new(2, rate);
            stretch.set_tempo(speed);
            (stretch, Resampler::new(rate, 48000, 1.0).unwrap())
        };
        let drain = |stretch: &mut Stretcher, resampler: &mut Resampler, out: &mut Vec<f32>| {
            let mut stretched = Vec::new();
            stretch.finish(&mut stretched);
            resampler.process(&stretched, out).unwrap();
            resampler.finish(out).unwrap();
        };
        let [(rate_a, g_a, chunks_a), (rate_b, g_b, chunks_b)] = tracks;
        let (mut stretch, mut resampler) = new_chain(rate_a);
        for (i, (g, chunks)) in [(g_a, chunks_a), (g_b, chunks_b)].into_iter().enumerate() {
            for mut chunk in chunks {
                if g != 1.0 {
                    chunk.iter_mut().for_each(|s| *s *= g);
                }
                let mut stretched = Vec::new();
                stretch.process(&chunk, &mut stretched);
                resampler.process(&stretched, &mut out).unwrap();
            }
            if i == 0 {
                if rate_a == rate_b {
                    offset = (stretch.expected_out() * 48000.0 / rate_a as f64).round() as i64;
                } else {
                    drain(&mut stretch, &mut resampler, &mut out);
                    offset = (out.len() / 2) as i64;
                    (stretch, resampler) = new_chain(rate_b);
                }
            }
        }
        drain(&mut stretch, &mut resampler, &mut out);
        (out, offset)
    }

    #[test]
    fn chain_output_marks_and_gain_match_the_reference() {
        let dir = crate::config::test_dir("engine-chain-reference");
        let [a, a_odd, b44, b48] =
            ["a.wav", "a_odd.wav", "b44.wav", "b48.wav"].map(|n| dir.join(n));
        write_tone_wav(&a, 44100, 0, 44100, 440.0);
        // At 1.5x, 44105 frames are a length where carrying the chain into a
        // track at another rate puts the mark one frame off draining it. That
        // rests on rounding; `can_carry` itself is covered directly by
        // `tempo_holds_then_drains_or_carries` in chain.rs.
        write_tone_wav(&a_odd, 44100, 0, 44105, 440.0);
        write_tone_wav(&b44, 44100, 0, 44100, 440.0);
        write_tone_wav(&b48, 48000, 0, 48000, 440.0);
        let (gain_a, gain_b) = (gain_db(-6.0), gain_db(-3.0));

        for (case, mode, speed, a, b) in [
            ("tempo, carried chain", SpeedMode::Tempo, 1.5, &a, &b44),
            ("tempo, rate change", SpeedMode::Tempo, 1.5, &a_odd, &b48),
            (
                "varispeed, rate change",
                SpeedMode::Varispeed,
                1.25,
                &a_odd,
                &b48,
            ),
            (
                "varispeed, carried resampler",
                SpeedMode::Varispeed,
                1.0,
                &a_odd,
                &b44,
            ),
            (
                "varispeed 1.25, carried resampler",
                SpeedMode::Varispeed,
                1.25,
                &a_odd,
                &b44,
            ),
            ("varispeed, bypass", SpeedMode::Varispeed, 1.0, &b48, &b48),
        ] {
            let (out, ts_a, mark) = engine_output(mode, speed, (a, gain_a), (b, gain_b));
            let (want, offset) = reference_output(mode, speed, (a, gain_a), (b, gain_b));
            assert_eq!(out.len(), want.len(), "{case}: length");
            let first = out
                .iter()
                .zip(&want)
                .position(|(x, y)| x.to_bits() != y.to_bits());
            if let Some(i) = first {
                panic!("{case}: sample {i} is {}, want {}", out[i], want[i]);
            }
            assert_eq!(mark, ts_a + offset, "{case}: mark");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Steps the engine against the real output callback on this thread: plays
    /// a 4 s tone at 1.5x in `mode`, switches to `to` after 0.75 s of audio and
    /// records the left channel. Returns the recording and the frame index at
    /// which `to` was sent.
    fn stepped_speed_change(mode: SpeedMode, to: f32) -> (Vec<f32>, usize) {
        let dir = crate::config::test_dir("engine-stepped-speed");
        let path = dir.join("t.wav");
        write_tone_wav(&path, 48000, 0, 48000 * 4, 440.0);

        let (mut e, _events, ring) = test_engine();
        e.handle(Command::SetSpeedMode(mode));
        e.handle(Command::SetSpeed(1.5));
        let mut cb = crate::audio::output::test_callback(e.shared.clone(), ring, 48000);
        e.load(path, true, ReplayGain::default(), 1);
        let mut data = vec![0.0f32; 2048];
        let mut rec = Vec::<f32>::new();
        let mut at = None;
        for _ in 0..200 {
            e.fill();
            e.check_progress();
            cb(&mut data);
            rec.extend(data.iter().step_by(2).copied());
            match at {
                None if rec.len() >= 36000 => {
                    at = Some(rec.len());
                    e.handle(Command::SetSpeed(to));
                }
                Some(at) if rec.len() >= at + 36000 => break,
                _ => {}
            }
        }
        let at = at.expect("speed change sent");
        assert!(
            rec.len() >= at + 36000,
            "recording too short: {}",
            rec.len()
        );
        std::fs::remove_dir_all(dir).unwrap();
        (rec, at)
    }

    fn rms(xs: &[f32]) -> f32 {
        (xs.iter().map(|x| x * x).sum::<f32>() / xs.len() as f32).sqrt()
    }

    /// Worst 480-frame window ratio to the level just before `at` and the
    /// longest run of near-silence over the 0.7 s after it:
    /// `(window index, ratio, silent frames)`.
    fn change_glitch(rec: &[f32], at: usize) -> (usize, f32, usize) {
        let steady = rms(&rec[at - 9600..at]);
        let mut worst = (0usize, f32::INFINITY);
        for (i, w) in rec[at..at + 33600].as_chunks::<480>().0.iter().enumerate() {
            let ratio = rms(w) / steady;
            if ratio < worst.1 {
                worst = (i, ratio);
            }
        }
        let (mut run, mut longest) = (0, 0);
        for s in &rec[at..at + 33600] {
            if s.abs() < 0.02 {
                run += 1;
                longest = longest.max(run);
            } else {
                run = 0;
            }
        }
        (worst.0, worst.1, longest)
    }

    #[test]
    fn tempo_speed_change_plays_through_the_callback() {
        // Every run measures before any assert, so the numbers of both
        // directions and of the Varispeed reference are printed even on failure.
        let mut measured = Vec::new();
        for (mode, to) in [
            (SpeedMode::Tempo, 1.45f32),
            (SpeedMode::Tempo, 1.55),
            // Printed only: Varispeed keeps the flush re-anchor (C2).
            (SpeedMode::Varispeed, 1.45),
        ] {
            let (rec, at) = stepped_speed_change(mode, to);
            let (window, ratio, run) = change_glitch(&rec, at);
            println!(
                "{mode:?} 1.5 -> {to}: worst window {window} ratio {ratio:.3}, \
                 longest silent run {run} frames ({:.1} ms)",
                run as f64 * 1000.0 / 48000.0
            );
            measured.push((mode, to, window, ratio, run));
        }

        for &(mode, to, window, ratio, run) in &measured {
            if mode != SpeedMode::Tempo {
                continue;
            }
            assert!(
                ratio >= 0.8,
                "tempo 1.5 -> {to}: window {window} at {ratio:.3} of the steady level"
            );
            assert!(
                run <= 24,
                "tempo 1.5 -> {to}: silent run of {run} frames ({:.1} ms)",
                run as f64 * 1000.0 / 48000.0
            );
        }
    }

    /// One `callback` that appends the left channel to `out`.
    fn take_left(
        e: &Engine,
        ring: &mut rtrb::Consumer<f32>,
        frames: usize,
        out: &mut Vec<f32>,
    ) -> usize {
        let heard = callback(&e.shared, ring, frames);
        out.extend(heard.iter().step_by(2));
        heard.len() / 2
    }

    #[test]
    fn a_chain_error_names_the_track() {
        let dir = crate::config::test_dir("engine-chain-error");
        let path = dir.join("t.wav");
        write_tone_wav(&path, 48000, 0, 48000 * 2, 440.0);
        let (mut e, events, mut ring) = test_engine();
        e.load(path.clone(), true, ReplayGain::default(), 1);
        callback(&e.shared, &mut ring, 0);
        e.fill();
        let made = e.pushed_total as usize + (e.buf.len() - e.buf_pos) / 2;
        assert!(made > 0 && made < 48000 * 2, "not in mid-track: {made}");
        // The next packet now needs a new chain, and none can be made for 0 Hz.
        e.cur.as_mut().unwrap().chain =
            Chain::new(44100, 48000, 1.0, SpeedMode::Varispeed).unwrap();
        e.out_rate = 0;

        let mut heard = Vec::new();
        let mut errors = Vec::new();
        let mut ended = false;
        for _ in 0..2000 {
            e.fill();
            e.check_progress();
            for ev in events.try_iter() {
                match ev {
                    Event::Error { path, msg } => {
                        assert!(!ended, "the error came after the end");
                        errors.push((path, msg));
                    }
                    Event::TrackEnded { .. } => ended = true,
                    _ => {}
                }
            }
            if ended {
                break;
            }
            take_left(&e, &mut ring, 777, &mut heard);
        }
        assert!(ended, "no TrackEnded");
        let msg = "The sound of this file cannot be converted".to_string();
        assert_eq!(errors, [(Some(path), msg)]);
        assert_eq!(heard.len(), made);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Plays to the end, collecting the left channel.
    fn play_all(
        e: &mut Engine,
        events: Receiver<Event>,
        ring: &mut rtrb::Consumer<f32>,
    ) -> Vec<f32> {
        let mut out = Vec::new();
        let mut ended = false;
        for _ in 0..2000 {
            e.fill();
            e.check_progress();
            if events
                .try_iter()
                .any(|ev| matches!(ev, Event::TrackEnded { .. }))
            {
                ended = true;
                break;
            }
            take_left(e, ring, 777, &mut out);
        }
        assert!(ended, "no TrackEnded");
        out
    }

    /// Plays `frames` output frames in real-time-ish steps: fill, consume.
    fn play_frames(e: &mut Engine, ring: &mut rtrb::Consumer<f32>, frames: i64) {
        let target = e.consumed() + frames;
        while e.consumed() < target {
            e.fill();
            let need = (target - e.consumed()) as usize;
            assert!(
                consume(e, ring, need) > 0,
                "ring starved at {}",
                e.consumed()
            );
        }
    }

    #[test]
    fn tempo_speed_change_in_place_keeps_ring_and_clock() {
        let dir = crate::config::test_dir("engine-speed-in-place");
        let path = dir.join("t.wav");
        write_tone_wav(&path, 48000, 0, 48000 * 4, 440.0);
        let (mut e, events, mut ring) = tempo_engine(1.5);
        e.load(path, true, ReplayGain::default(), 1);
        consume(&e, &mut ring, 0);
        // 0.5 s of track time at 1.5x, then leave the ring full.
        play_frames(&mut e, &mut ring, 16000);
        e.fill();
        let slots = ring.slots();
        events.try_iter().for_each(drop);
        let t0 = e.position().as_secs_f64();
        let c0 = e.consumed();
        let ts_old = e.shared.track_start.load(Ordering::Acquire);

        assert!(e.handle(Command::SetSpeed(1.45)));
        assert!(!e.shared.flush.load(Ordering::Acquire), "flush requested");
        assert_eq!(ring.slots(), slots, "ring changed");
        let evs: Vec<Event> = events.try_iter().collect();
        assert!(
            !evs.iter().any(|ev| matches!(ev, Event::Seeked { .. })),
            "{evs:?}"
        );
        assert_eq!(e.shared.speed(), 1.5, "published before the mark");
        assert_eq!(e.speed, 1.45);
        assert_eq!(e.speed_marks.len(), 1);
        let mark = e.speed_marks.front().unwrap().mark;
        assert!(
            mark > e.pushed_total,
            "mark {mark} not ahead of pushed {}",
            e.pushed_total
        );
        // Track time at the mark under the old mapping.
        let t_m = frames_to_time(mark - ts_old, e.out_rate, 1.5).as_secs_f64();

        let mut after = 0;
        for _ in 0..1000 {
            e.fill();
            consume(&e, &mut ring, 480);
            e.check_progress();
            let c = e.consumed();
            let pos = e.position().as_secs_f64();
            if c < mark {
                let want = t0 + (c - c0) as f64 * 1.5 / 48000.0;
                assert!(
                    (pos - want).abs() <= 0.001,
                    "before the mark: consumed {c}, position {pos}, want {want}"
                );
                assert_eq!(e.shared.speed(), 1.5);
            } else {
                let want = t_m + (c - mark) as f64 * 1.45 / 48000.0;
                assert!(
                    (pos - want).abs() <= 0.001,
                    "after the mark: consumed {c}, position {pos}, want {want}"
                );
                assert_eq!(e.shared.speed(), 1.45);
                after += 1;
                if after > 20 {
                    break;
                }
            }
        }
        assert!(after > 0, "the mark was never applied");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn tempo_speed_change_in_place_lands_on_content() {
        let dir = crate::config::test_dir("engine-speed-in-place-content");
        let path = dir.join("t.wav");
        // 1.5 s of silence, then 2 s of tone.
        write_tone_wav(&path, 48000, 72000, 96000, 1000.0);
        let (mut e, events, mut ring) = tempo_engine(1.5);
        e.load(path, true, ReplayGain::default(), 1);
        consume(&e, &mut ring, 0);
        // 0.6 s of track time at 1.5x.
        play_frames(&mut e, &mut ring, 19200);
        e.fill();
        events.try_iter().for_each(drop);
        let ts_old = e.shared.track_start.load(Ordering::Acquire);

        assert!(e.handle(Command::SetSpeed(0.75)));
        let evs: Vec<Event> = events.try_iter().collect();
        assert!(
            !evs.iter().any(|ev| matches!(ev, Event::Seeked { .. })),
            "{evs:?}"
        );
        let mark = e.speed_marks.front().expect("no speed mark").mark;
        let t_m = frames_to_time(mark - ts_old, e.out_rate, 1.5);
        let want = mark + time_to_frames(Duration::from_secs_f64(1.5) - t_m, 48000, 0.75);

        let base = e.consumed() as usize;
        let mut out = Vec::new();
        while (base + out.len()) as i64 <= want + 4800 {
            e.fill();
            e.check_progress();
            take_left(&e, &mut ring, 777, &mut out);
        }
        let onset = out
            .iter()
            .position(|s| s.abs() > 0.1)
            .expect("no tone after the change");
        let at = (base + onset) as i64;
        assert!(
            (at - want).abs() <= 480,
            "tone at {at}, the clock reads 1.5 s at {want} (mark {mark})"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A 44.1 kHz track on the 48 kHz engine, played to 0.6 s of track time at
    /// 1.5x, then changed in place to 1.45x and 1.40x before the first mark
    /// lands. Without a fill between the changes both marks are equal.
    fn chained_in_place(path: &std::path::Path, fill_between: bool) -> Chained {
        let (mut e, events, mut ring) = tempo_engine(1.5);
        e.load(path.to_path_buf(), true, ReplayGain::default(), 1);
        consume(&e, &mut ring, 0);
        play_frames(&mut e, &mut ring, 19200);
        e.fill();
        events.try_iter().for_each(drop);
        let t0 = e.position().as_secs_f64();
        let c0 = e.consumed();
        let ts_old = e.shared.track_start.load(Ordering::Acquire);

        assert!(e.handle(Command::SetSpeed(1.45)));
        let mark1 = e.speed_marks.back().expect("no first mark").mark;
        if fill_between {
            consume(&e, &mut ring, 480);
            e.fill();
            assert!(e.consumed() < mark1, "the first mark already landed");
        }
        assert!(e.handle(Command::SetSpeed(1.40)));
        assert_eq!(e.speed_marks.len(), 2, "fill between: {fill_between}");
        let mark2 = e.speed_marks.back().expect("no second mark").mark;
        if fill_between {
            assert!(mark2 > mark1, "marks {mark1}, {mark2}");
        } else {
            assert_eq!(mark2, mark1);
        }
        assert!(!e.shared.flush.load(Ordering::Acquire), "flush requested");
        let evs: Vec<Event> = events.try_iter().collect();
        assert!(
            !evs.iter().any(|ev| matches!(ev, Event::Seeked { .. })),
            "{evs:?}"
        );
        // Track time at each mark: 1.5x up to the first, 1.45x up to the second.
        let t_m1 = (mark1 - ts_old) as f64 * 1.5 / 48000.0;
        let t_m2 = t_m1 + (mark2 - mark1) as f64 * 1.45 / 48000.0;
        Chained {
            e,
            ring,
            t0,
            c0,
            mark1,
            mark2,
            t_m1,
            t_m2,
        }
    }

    struct Chained {
        e: Engine,
        ring: rtrb::Consumer<f32>,
        t0: f64,
        c0: i64,
        mark1: i64,
        mark2: i64,
        t_m1: f64,
        t_m2: f64,
    }

    #[test]
    fn tempo_chained_in_place_changes_across_rates() {
        let dir = crate::config::test_dir("engine-in-place-chained");
        let path = dir.join("t.wav");
        // 1.5 s of silence, then 2 s of tone.
        write_tone_wav(&path, 44100, 66150, 88200, 1000.0);
        for fill_between in [true, false] {
            // The clock across both marks.
            let Chained {
                mut e,
                mut ring,
                t0,
                c0,
                mark1,
                mark2,
                t_m1,
                t_m2,
            } = chained_in_place(&path, fill_between);
            let mut after = 0;
            for _ in 0..2000 {
                e.fill();
                consume(&e, &mut ring, 480);
                e.check_progress();
                let c = e.consumed();
                let pos = e.position().as_secs_f64();
                let want = if c < mark1 {
                    t0 + (c - c0) as f64 * 1.5 / 48000.0
                } else if c < mark2 {
                    t_m1 + (c - mark1) as f64 * 1.45 / 48000.0
                } else {
                    t_m2 + (c - mark2) as f64 * 1.40 / 48000.0
                };
                assert!(
                    (pos - want).abs() <= 0.001,
                    "fill between: {fill_between}, marks {mark1} {mark2}, consumed {c}, \
                     position {pos}, want {want}"
                );
                if c >= mark2 {
                    assert_eq!(e.shared.speed(), 1.40);
                    after += 1;
                    if after > 20 {
                        break;
                    }
                }
            }
            assert!(after > 0, "the second mark was never applied");

            // The content: the tone starts where the clock reads 1.5 s.
            let Chained {
                mut e,
                mut ring,
                mark2,
                t_m2,
                ..
            } = chained_in_place(&path, fill_between);
            let want = mark2 + time_to_frames(Duration::from_secs_f64(1.5 - t_m2), 48000, 1.40);
            let base = e.consumed() as usize;
            let mut out = Vec::new();
            for _ in 0..2000 {
                if (base + out.len()) as i64 > want + 4800 {
                    break;
                }
                e.fill();
                e.check_progress();
                take_left(&e, &mut ring, 777, &mut out);
            }
            assert!(
                (base + out.len()) as i64 > want + 4800,
                "playback stalled at {}, short of {}",
                base + out.len(),
                want + 4800
            );
            let onset = out
                .iter()
                .position(|s| s.abs() > 0.1)
                .expect("no tone after the changes");
            let at = (base + onset) as i64;
            // Tighter than the 10 ms of the 48 kHz test: a mark left in the
            // file's rate moves the tone only about 450 frames early here.
            assert!(
                (at - want).abs() <= 300,
                "fill between: {fill_between}, tone at {at}, the clock reads 1.5 s at {want} \
                 (marks {mark1} {mark2})"
            );
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn tempo_gapless_after_in_place_change() {
        let dir = crate::config::test_dir("engine-in-place-gapless");
        let [a, b] = ["a.wav", "b.wav"].map(|n| dir.join(n));
        write_tone_wav(&a, 48000, 0, 48000, 440.0);
        write_tone_wav(&b, 48000, 0, 48000, 440.0);
        let (mut e, events, mut ring) = tempo_engine(1.5);
        e.load(a, true, ReplayGain::default(), 1);
        consume(&e, &mut ring, 0);
        let first_pushed = e.shared.track_start.load(Ordering::Acquire);
        prefetch_now(&mut e, b.clone());
        // 0.3 s of track time at 1.5x.
        play_frames(&mut e, &mut ring, 9600);
        e.fill();
        events.try_iter().for_each(drop);

        assert!(e.handle(Command::SetSpeed(1.25)));
        let m = e.speed_marks.front().expect("no speed mark").mark;
        let i_break = (m - first_pushed) as f64 * 1.5;
        let want_b = m + ((48000.0 - i_break) / 1.25).round() as i64;

        let mut b_mark = None;
        for _ in 0..2000 {
            e.fill();
            if let Some(&(mark, ..)) = e.transitions.front() {
                b_mark = Some(mark);
                break;
            }
            consume(&e, &mut ring, 777);
        }
        let b_mark = b_mark.expect("B never became next");
        assert!(
            (b_mark - want_b).abs() <= 2,
            "B's mark {b_mark}, want {want_b} (in-place mark {m}, first pushed {first_pushed})"
        );

        // Reach B's first frame exactly, then read the clock 480 frames later.
        while e.consumed() < b_mark {
            e.fill();
            let need = (b_mark - e.consumed()) as usize;
            assert!(consume(&e, &mut ring, need) > 0, "ring starved");
        }
        e.check_progress();
        assert_eq!(e.shared.track_start.load(Ordering::Acquire), b_mark);
        consume(&e, &mut ring, 480);
        e.check_progress();
        let pos = e.position().as_secs_f64();
        let want = 480.0 * 1.25 / 48000.0;
        assert!(
            (pos - want).abs() <= 0.001,
            "position {pos} 480 frames into B, want {want}"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn in_place_speed_change_only_when_eligible() {
        // Paused: still the flush re-anchor.
        let dir = crate::config::test_dir("engine-in-place-ineligible");
        let tone = dir.join("t.wav");
        write_tone_wav(&tone, 48000, 0, 48000 * 4, 440.0);
        let (mut e, events, mut ring) = tempo_engine(1.5);
        e.load(tone.clone(), true, ReplayGain::default(), 1);
        consume(&e, &mut ring, 0);
        e.fill();
        consume(&e, &mut ring, 4800);
        e.handle(Command::Pause);
        events.try_iter().for_each(drop);
        assert!(e.handle(Command::SetSpeed(1.45)));
        assert!(e.shared.flush.load(Ordering::Acquire), "paused: no flush");
        assert!(
            events
                .try_iter()
                .any(|ev| matches!(ev, Event::Seeked { .. })),
            "paused: no Seeked"
        );
        assert!(e.speed_marks.is_empty(), "paused: speed mark");

        // Varispeed: still the flush re-anchor.
        let (mut e, events, mut ring) = test_engine();
        e.handle(Command::SetSpeed(1.5));
        e.load(tone.clone(), true, ReplayGain::default(), 1);
        consume(&e, &mut ring, 0);
        e.fill();
        consume(&e, &mut ring, 4800);
        events.try_iter().for_each(drop);
        assert!(e.handle(Command::SetSpeed(1.45)));
        assert!(
            e.shared.flush.load(Ordering::Acquire),
            "varispeed: no flush"
        );
        assert!(
            events
                .try_iter()
                .any(|ev| matches!(ev, Event::Seeked { .. })),
            "varispeed: no Seeked"
        );
        assert!(e.speed_marks.is_empty(), "varispeed: speed mark");

        // A crossing of 1.0: still the flush re-anchor.
        let (mut e, events, mut ring) = tempo_engine(1.5);
        e.load(tone.clone(), true, ReplayGain::default(), 1);
        consume(&e, &mut ring, 0);
        e.fill();
        consume(&e, &mut ring, 4800);
        events.try_iter().for_each(drop);
        assert!(e.handle(Command::SetSpeed(1.0)));
        assert!(e.shared.flush.load(Ordering::Acquire), "1.0: no flush");
        assert!(
            events
                .try_iter()
                .any(|ev| matches!(ev, Event::Seeked { .. })),
            "1.0: no Seeked"
        );
        assert!(e.speed_marks.is_empty(), "1.0: speed mark");

        // A pending gapless transition: still the flush re-anchor.
        let [a, b] = ["a.wav", "b.wav"].map(|n| dir.join(n));
        write_tone_wav(&a, 48000, 0, 48000, 440.0);
        write_tone_wav(&b, 48000, 0, 48000, 440.0);
        let (mut e, events, mut ring) = tempo_engine(1.5);
        e.load(a, true, ReplayGain::default(), 1);
        consume(&e, &mut ring, 0);
        prefetch_now(&mut e, b.clone());
        for _ in 0..2000 {
            e.fill();
            if !e.transitions.is_empty() {
                break;
            }
            consume(&e, &mut ring, 777);
        }
        assert!(!e.transitions.is_empty(), "no pending transition");
        events.try_iter().for_each(drop);
        assert!(e.handle(Command::SetSpeed(1.45)));
        assert!(
            e.shared.flush.load(Ordering::Acquire),
            "pending transition: no flush"
        );
        let evs: Vec<Event> = events.try_iter().collect();
        assert!(
            evs.iter().any(|ev| matches!(ev, Event::Seeked { .. })),
            "{evs:?}"
        );
        assert!(e.speed_marks.is_empty(), "pending transition: speed mark");

        // A seek drops a pending speed mark and publishes the chain speed.
        let (mut e, events, mut ring) = tempo_engine(1.5);
        e.load(tone, true, ReplayGain::default(), 1);
        consume(&e, &mut ring, 0);
        e.fill();
        consume(&e, &mut ring, 4800);
        e.fill();
        assert!(e.handle(Command::SetSpeed(1.45)));
        assert_eq!(e.speed_marks.len(), 1);
        assert_eq!(e.shared.speed(), 1.5);
        events.try_iter().for_each(drop);
        assert!(e.handle(Command::Seek(Duration::from_secs(1))));
        assert!(e.speed_marks.is_empty(), "seek kept the speed mark");
        assert_eq!(e.shared.speed(), 1.45);
        assert!(
            events
                .try_iter()
                .any(|ev| matches!(ev, Event::Seeked { .. })),
            "no Seeked after the seek"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn tempo_keeps_pitch_and_clock() {
        use crate::audio::stretch::tests::{peak_bin, sine};

        let dir = crate::config::test_dir("engine-tempo-pitch");
        let path = dir.join("t.wav");
        write_tone_wav(&path, 48000, 24000, 96000, 1000.0);
        let (mut e, events, mut ring) = tempo_engine(1.5);
        e.load(path, true, ReplayGain::default(), 1);
        consume(&e, &mut ring, 0);
        events.try_iter().for_each(drop);

        // The silent 0.5 s are 16000 output frames: stop right at the onset.
        let mut out = Vec::new();
        for _ in 0..2000 {
            e.fill();
            e.check_progress();
            if out.len() >= 16000 {
                break;
            }
            take_left(&e, &mut ring, (16000 - out.len()).min(777), &mut out);
        }
        assert_eq!(out.len(), 16000, "not enough output before the tone");
        let pos = e.position().as_secs_f64();
        assert!(
            (pos - 0.5).abs() <= 0.001,
            "position {pos} after 16000 frames"
        );

        out.extend(play_all(&mut e, events, &mut ring));

        // The tone starts at input frame 24000, which is output frame 16000
        // at 1.5x (C3: the output is aligned to track time).
        let onset = out.iter().position(|s| s.abs() > 0.1).expect("no tone");
        assert!((onset as i64 - 16000).abs() <= 480, "onset at {onset}");

        // The stretcher keeps the pitch: same 1 kHz per bin as the sine.
        let tone = &out[16000..];
        let want_sine: Vec<f32> = sine(1000.0, 96000, 48000)
            .iter()
            .step_by(2)
            .copied()
            .collect();
        let want = peak_bin(&want_sine);
        let got = peak_bin(tone);
        assert!(got.abs_diff(want) <= 1, "peak bin {got}, want {want}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn tempo_gapless_pair_is_continuous() {
        let dir = crate::config::test_dir("engine-tempo-gapless");
        let [a, b] = ["a.wav", "b.wav"].map(|n| dir.join(n));
        write_tone_wav(&a, 48000, 0, 48000, 440.0);
        write_tone_wav(&b, 48000, 0, 48000, 440.0);
        let (mut e, events, mut ring) = tempo_engine(1.5);
        e.load(a, true, ReplayGain::default(), 1);
        consume(&e, &mut ring, 0);
        let first_pushed = e.shared.track_start.load(Ordering::Acquire);
        prefetch_now(&mut e, b.clone());
        events.try_iter().for_each(drop);

        let mut out = Vec::new();
        let mut mark = None;
        let mut advanced_pos = None;
        let mut ended = false;
        for _ in 0..2000 {
            e.fill();
            e.check_progress();
            for ev in events.try_iter() {
                match ev {
                    Event::Advanced { info, token } => {
                        assert_eq!(info.path, b, "advanced to the wrong track");
                        assert_eq!(token, 2);
                    }
                    Event::TrackEnded { token } => {
                        assert_eq!(token, 2);
                        ended = true;
                    }
                    _ => {}
                }
            }
            if mark.is_none() {
                mark = e.transitions.front().map(|&(m, ..)| m);
            }
            match mark.filter(|_| advanced_pos.is_none()) {
                Some(m) => {
                    if e.shared.track_start.load(Ordering::Acquire) == m {
                        // The clock restarted at the mark: sample it exactly
                        // 10 ms (480 output frames) later.
                        advanced_pos = Some(e.position());
                    }
                    let left = (m + 480 - e.consumed()).max(0) as usize;
                    take_left(&e, &mut ring, left.min(777), &mut out);
                }
                None => {
                    take_left(&e, &mut ring, 777, &mut out);
                }
            }
            if ended {
                break;
            }
        }
        assert!(ended, "no TrackEnded");

        // The successor's mark is the output frame of A's last input frame:
        // 48000 input frames at 1.5x, from A's first pushed frame.
        let mark = mark.expect("no gapless transition");
        assert!(
            (mark - first_pushed - 32000).abs() <= 2,
            "B's mark {mark} (A started at {first_pushed})"
        );
        // No gap at the carried boundary: no silent run over 5 ms.
        let total = out.len();
        assert!(total > 9600, "only {total} frames");
        let mut run = 0;
        let mut worst = 0;
        for s in &out[4800..total - 4800] {
            if s.abs() < 0.01 {
                run += 1;
                worst = worst.max(run);
            } else {
                run = 0;
            }
        }
        assert!(worst <= 240, "silent run of {worst} frames");
        // B's clock advances from its mark in track time.
        let pos = advanced_pos.expect("no Advanced");
        let want = 480.0 * 1.5 / 48000.0;
        assert!(
            (pos.as_secs_f64() - want).abs() <= 0.001,
            "position {pos:?}, want {want}"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn tempo_gapless_mark_across_rates() {
        // The carried chain with the resampler active: both tracks at 44.1 kHz
        // played to a 48 kHz output. The successor's mark follows the Global
        // constraints formula, not what the chain emitted so far: the stretcher
        // still holds A's last input frames.
        let dir = crate::config::test_dir("engine-tempo-gapless-rates");
        let [a, b] = ["a.wav", "b.wav"].map(|n| dir.join(n));
        write_tone_wav(&a, 44100, 0, 44100, 440.0);
        write_tone_wav(&b, 44100, 0, 44100, 440.0);
        let (mut e, events, mut ring) = tempo_engine(1.5);
        e.load(a, true, ReplayGain::default(), 1);
        consume(&e, &mut ring, 0);
        assert_eq!(e.out_rate, 48000);
        let cur = e.cur.as_ref().expect("current");
        assert_eq!(cur.chain.in_rate(), 44100, "resampler bypassed");
        assert!(cur.chain.tempo().is_some(), "not in the Tempo chain");
        let first_pushed = e.shared.track_start.load(Ordering::Acquire);
        prefetch_now(&mut e, b.clone());
        events.try_iter().for_each(drop);

        let mut mark = None;
        let mut advanced = false;
        let mut discarded = Vec::new();
        for _ in 0..2000 {
            e.fill();
            e.check_progress();
            for ev in events.try_iter() {
                match ev {
                    Event::Advanced { info, token } => {
                        assert_eq!(info.path, b, "advanced to the wrong track");
                        assert_eq!(token, 2);
                        advanced = true;
                    }
                    Event::TrackEnded { token } => {
                        panic!("ended at {token} instead of carrying the chain")
                    }
                    _ => {}
                }
            }
            if mark.is_none() {
                mark = e.transitions.front().map(|&(m, ..)| m);
            }
            // The audio itself is checked by tempo_gapless_pair_is_continuous.
            take_left(&e, &mut ring, 777, &mut discarded);
            discarded.clear();
            if advanced {
                break;
            }
        }
        assert!(advanced, "no gapless transition");

        // A is 44100 input frames at 1.5x: round(44100 * 48000 / (44100 * 1.5))
        // = 32000 output frames at 48 kHz.
        let mark = mark.expect("no gapless mark");
        assert!(
            (mark - first_pushed - 32000).abs() <= 2,
            "B's mark {mark} (A started at {first_pushed})"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn tempo_seek_lands_on_content() {
        let dir = crate::config::test_dir("engine-tempo-seek");
        let path = dir.join("t.wav");
        write_tone_wav(&path, 48000, 24000, 96000, 1000.0);
        let (mut e, events, mut ring) = tempo_engine(1.5);
        e.load(path, true, ReplayGain::default(), 1);
        consume(&e, &mut ring, 0);
        e.fill();
        consume(&e, &mut ring, 4800);
        events.try_iter().for_each(drop);

        assert!(e.handle(Command::Seek(Duration::from_secs_f64(0.4))));
        let evs: Vec<Event> = events.try_iter().collect();
        let seeked: Vec<Duration> = evs
            .iter()
            .filter_map(|ev| match ev {
                Event::Seeked { pos, .. } => Some(*pos),
                _ => None,
            })
            .collect();
        assert_eq!(seeked.len(), 1, "{evs:?}");
        assert!(
            (seeked[0].as_secs_f64() - 0.4).abs() <= 0.001,
            "seeked to {:?}",
            seeked[0]
        );

        // The tone starts 0.1 s past the target: 3200 output frames at 1.5x.
        // A chain still holding pre-seek input would land it later.
        let out = play_all(&mut e, events, &mut ring);
        let onset = out
            .iter()
            .position(|s| s.abs() > 0.1)
            .expect("no tone after the seek");
        assert!((onset as i64 - 3200).abs() <= 480, "onset at {onset}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn seek_at_1_5x_reports_the_track_target() {
        let dir = crate::config::test_dir("engine-seek-1-5x");
        let path = dir.join("t.wav");
        crate::library::scanner::tests::write_wav(&path, 8000 * 4);
        let (mut e, events, mut ring) = test_engine();
        e.handle(Command::SetSpeed(1.5));
        e.load(path, true, ReplayGain::default(), 1);
        consume(&e, &mut ring, 0);
        events.try_iter().for_each(drop);

        assert!(e.handle(Command::Seek(Duration::from_secs(2))));
        let seeked: Vec<Duration> = events
            .try_iter()
            .filter_map(|ev| match ev {
                Event::Seeked { pos, .. } => Some(pos),
                _ => None,
            })
            .collect();
        assert_eq!(seeked.len(), 1);
        let got = seeked[0].as_secs_f64();
        assert!((got - 2.0).abs() <= 0.001, "seeked to {got}");
        let pos = e.position().as_secs_f64();
        assert!((pos - 2.0).abs() <= 0.001, "position {pos}");

        consume(&e, &mut ring, 0);
        e.fill();
        consume(&e, &mut ring, 4800);
        let pos = e.position().as_secs_f64();
        assert!((pos - 2.15).abs() <= 0.001, "position {pos}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn gapless_successor_at_1_5x_starts_at_zero() {
        let dir = crate::config::test_dir("engine-gapless-1-5x");
        let [a, b] = ["a.wav", "b.wav"].map(|n| dir.join(n));
        crate::library::scanner::tests::write_wav_rate(&a, 8000, 8000);
        crate::library::scanner::tests::write_wav_rate(&b, 8000, 8000);
        let (mut e, events, mut ring) = test_engine();
        assert_eq!(e.out_rate, 48000);
        e.handle(Command::SetSpeed(1.5));
        e.load(a, true, ReplayGain::default(), 1);
        consume(&e, &mut ring, 0);
        prefetch_now(&mut e, b.clone());
        events.try_iter().for_each(drop);

        let mut mark = None;
        let mut advanced_at = None;
        let mut advanced_pos = None;
        let mut ended = 0;
        for _ in 0..1000 {
            e.fill();
            if mark.is_none() {
                mark = e.transitions.front().map(|&(m, ..)| m);
            }
            let consumed = e.consumed();
            e.check_progress();
            for ev in events.try_iter() {
                match ev {
                    Event::Advanced { info, token } => {
                        assert_eq!(info.path, b);
                        assert_eq!(token, 2);
                        assert!(advanced_at.is_none(), "Advanced twice");
                        advanced_at = Some(consumed);
                        advanced_pos = Some(e.position());
                    }
                    Event::TrackEnded { token } => {
                        assert_eq!(token, 2);
                        ended += 1;
                    }
                    _ => {}
                }
            }
            if let Some(m) = mark {
                // Fires on the first check at or past the mark, never before.
                assert_eq!(
                    advanced_at.is_some(),
                    consumed >= m,
                    "consumed {consumed}, mark {m}"
                );
            }
            if ended > 0 {
                break;
            }
            consume(&e, &mut ring, 777);
        }
        let mark = mark.expect("no gapless transition");
        let advanced_at = advanced_at.expect("no Advanced");
        let advanced_pos = advanced_pos.expect("no Advanced");
        assert!(advanced_at >= mark && advanced_at < mark + 777);
        assert_eq!(ended, 1);
        // B starts at zero: its first frame is the position the check reports.
        assert!(
            advanced_pos.as_secs_f64() < 777.0 * 1.5 / 48000.0,
            "position {advanced_pos:?}"
        );
        // A and B resampled to 48 kHz at 1.5x: 8000 input frames give 32000.
        assert!((mark - 32000).abs() <= 2, "A pushed {mark} frames");
        assert!(
            (e.pushed_total - mark - 32000).abs() <= 2,
            "B pushed {} frames",
            e.pushed_total - mark
        );
        assert_eq!(e.consumed(), e.pushed_total);
        assert_eq!(ring.slots(), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn speed_change_keeps_the_heard_position() {
        let dir = crate::config::test_dir("engine-speed-anchor");
        let path = dir.join("t.wav");
        crate::library::scanner::tests::write_wav(&path, 8000 * 4);
        let (mut e, events, mut ring) = test_engine();
        e.load(path, true, ReplayGain::default(), 1);
        consume(&e, &mut ring, 0);
        e.fill();
        consume(&e, &mut ring, 4800);
        e.handle(Command::Pause);
        events.try_iter().for_each(drop);

        assert!(e.handle(Command::SetSpeed(1.5)));
        let evs: Vec<Event> = events.try_iter().collect();
        let seeked: Vec<Duration> = evs
            .iter()
            .filter_map(|ev| match ev {
                Event::Seeked { pos, .. } => Some(*pos),
                _ => None,
            })
            .collect();
        assert_eq!(seeked.len(), 1);
        let got = seeked[0].as_secs_f64();
        assert!((got - 0.1).abs() <= 0.001, "seeked to {got}");
        assert!(
            !evs.iter().any(|ev| matches!(ev, Event::StateChanged(_))),
            "{evs:?}"
        );
        assert_eq!(e.state, PlayerState::Paused);
        let pos = e.position().as_secs_f64();
        assert!((pos - 0.1).abs() <= 0.001, "position {pos}");
        assert_eq!(e.shared.speed(), 1.5);
        assert!(e.next.is_none());

        e.handle(Command::Play);
        consume(&e, &mut ring, 0);
        e.fill();
        consume(&e, &mut ring, 4800);
        let pos = e.position().as_secs_f64();
        assert!((pos - 0.25).abs() <= 0.001, "position {pos}");
        std::fs::remove_dir_all(dir).unwrap();

        // A pending successor is current: the speed change announces it and
        // restarts the track at zero.
        let dir = crate::config::test_dir("engine-speed-anchor-window");
        let (mut e, events, mut ring) = test_engine();
        let [_, b] = into_gapless_window(&mut e, &events, &mut ring, &dir);
        assert!(e.handle(Command::SetSpeed(1.5)));
        let evs: Vec<Event> = events.try_iter().collect();
        assert!(
            matches!(evs.first(), Some(Event::Advanced { info, .. }) if info.path == b),
            "{evs:?}"
        );
        assert!(e.transitions.is_empty());
        assert_eq!(e.position(), Duration::ZERO);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn stale_set_output_keeps_newer_reopen_pending() {
        let (mut e, _events, _old_rx) = test_engine();
        e.shared.reopen_gen.store(2, Ordering::Release);
        e.shared.reopening.store(true, Ordering::Release);
        let (ring, _rx) = rtrb::RingBuffer::new(1024);
        e.handle(Command::SetOutput {
            ring,
            rate: 44100,
            generation: 1,
        });
        assert!(e.shared.reopening.load(Ordering::Acquire));
        let (ring, _rx2) = rtrb::RingBuffer::new(1024);
        e.handle(Command::SetOutput {
            ring,
            rate: 44100,
            generation: 2,
        });
        assert!(!e.shared.reopening.load(Ordering::Acquire));
    }

    #[test]
    fn check_stall_ignores_old_ring_while_reopening() {
        let dir = crate::config::test_dir("engine-stall-reopen");
        let path = dir.join("t.wav");
        crate::library::scanner::tests::write_wav(&path, 8000 * 2);
        let (mut e, _events, mut ring_rx) = test_engine();
        e.load(path, true, ReplayGain::default(), 1);
        consume(&e, &mut ring_rx, 0);
        e.fill();
        let t0 = Instant::now();
        e.shared.reopening.store(true, Ordering::Release);
        e.set_state(PlayerState::Playing);
        for t in [0, 2000, 4000] {
            e.check_stall(ms(t0, t));
        }
        assert!(!e.shared.device_lost.load(Ordering::Acquire));

        // The new stream reports an error before the engine takes its ring.
        e.shared.device_lost.store(true, Ordering::Release);
        let (ring, _new_rx) = rtrb::RingBuffer::new(44100 * 2 * 3 / 10);
        e.handle(Command::SetOutput {
            ring,
            rate: 44100,
            generation: 0,
        });
        assert!(!e.shared.reopening.load(Ordering::Acquire));
        assert!(e.shared.device_lost.load(Ordering::Acquire));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn flush_skips_ack_wait_without_live_callback() {
        let (mut e, _events, _ring) = test_engine();
        assert!(e.waits_for_ack());
        e.shared.reopening.store(true, Ordering::Release);
        assert!(!e.waits_for_ack());
        e.shared.reopening.store(false, Ordering::Release);
        e.shared.device_lost.store(true, Ordering::Release);
        assert!(!e.waits_for_ack());
        // No callback runs, so the flag is never acknowledged.
        e.flush();
        assert!(e.shared.flush.load(Ordering::Acquire));
    }

    #[test]
    fn load_failure_emits_load_failed() {
        let (mut e, events, _ring) = test_engine();
        let path = PathBuf::from("/nonexistent/khz-test.mp3");
        e.load(path.clone(), true, ReplayGain::default(), 1);
        let evs: Vec<Event> = events.try_iter().collect();
        assert!(
            evs.iter().any(
                |ev| matches!(ev, Event::LoadFailed { path: p, play: true, .. } if *p == path)
            ),
            "{evs:?}"
        );
        assert!(
            evs.iter()
                .any(|ev| matches!(ev, Event::LoadFailed { token: 1, .. })),
            "{evs:?}"
        );
        assert_eq!(e.state, PlayerState::Stopped);
        // Nothing audible: Play must not retry the failed file.
        assert!(e.last_path.is_none());
        e.handle(Command::Play);
        let evs: Vec<Event> = events.try_iter().collect();
        assert!(
            !evs.iter().any(|ev| matches!(ev, Event::Loaded { .. })),
            "{evs:?}"
        );
        assert_eq!(e.state, PlayerState::Stopped);
    }

    #[test]
    fn load_failure_with_a_pending_speed_mark_publishes_the_chain_speed() {
        let dir = crate::config::test_dir("engine-speed-mark-load-failure");
        let path = dir.join("t.wav");
        write_tone_wav(&path, 48000, 0, 48000 * 4, 440.0);
        let (mut e, _events, mut ring) = tempo_engine(1.5);
        e.load(path, true, ReplayGain::default(), 1);
        consume(&e, &mut ring, 0);
        play_frames(&mut e, &mut ring, 4800);
        e.fill();
        assert!(e.handle(Command::SetSpeed(1.45)));
        assert_eq!(e.speed_marks.len(), 1);
        assert_eq!(e.shared.speed(), 1.5, "published before the mark");

        e.load(
            PathBuf::from("/nonexistent/khz-test.mp3"),
            true,
            ReplayGain::default(),
            2,
        );
        assert!(e.speed_marks.is_empty(), "the mark survived the flush");
        assert_eq!(e.state, PlayerState::Stopped);
        assert_eq!(e.shared.speed(), 1.45, "stale published speed");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// One `callback` of up to `frames` frames; returns how many sounded.
    fn consume(e: &Engine, ring: &mut rtrb::Consumer<f32>, frames: usize) -> usize {
        callback(&e.shared, ring, frames).len() / 2
    }

    fn gain_db(db: f32) -> ReplayGain {
        ReplayGain {
            track_gain_db: Some(db),
            ..Default::default()
        }
    }

    /// A file that names no rate gets a guessed chain, which the first packet corrects.
    #[test]
    fn a_file_that_names_no_rate_plays_as_one_that_does() {
        use crate::audio::decoder::fixtures::TestSource;
        let dir = crate::config::test_dir("engine-no-rate");
        let a = dir.join("a.wav");
        crate::library::scanner::tests::write_wav_rate(&a, 48_000, 48_000);
        let play = |named: bool| {
            let (mut e, _events, mut ring) = test_engine();
            let gain = ReplayGain::default();
            e.start_load(a.clone(), PlayerState::Playing, Duration::ZERO, gain, 1);
            let (id, path, _) = recv_opened(&e);
            let bytes = std::fs::read(&a).unwrap();
            let source = Box::new(TestSource::new(bytes, None, false));
            let mut d = Decoder::open_source(&a, source).unwrap();
            assert_eq!(d.info.sample_rate, Some(48_000));
            if !named {
                d.info.sample_rate = None;
            }
            let reader = Reader::spawn(d, &e.released);
            e.opened((id, path, Ok(reader)));
            for _ in 0..10_000 {
                e.fill();
                let taken = consume(&e, &mut ring, 4096);
                if e.eof && e.buf.is_empty() && taken == 0 {
                    break;
                }
            }
            assert!(e.eof && e.buf.is_empty(), "did not drain");
            (e.pushed_total, e.position())
        };
        let named = play(true);
        assert_eq!(named, (48_000, Duration::from_secs(1)));
        assert_eq!(play(false), named);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Runs the fill / progress / consume loop for a file that never sounds; returns all
    /// events seen.
    fn run_silent(
        e: &mut Engine,
        events: &Receiver<Event>,
        ring: &mut rtrb::Consumer<f32>,
    ) -> Vec<Event> {
        let _guard = Watchdog::new(events.clone());
        let mut seen = Vec::new();
        for _ in 0..20 {
            consume(e, ring, 777);
            e.fill();
            e.check_progress();
            seen.extend(events.try_iter());
        }
        seen
    }

    /// `evs` are one `LoadFailed` of `file` and no end of a track.
    fn assert_failed_load(evs: &[Event], file: &Path, words: &str, asked: bool, token: LoadToken) {
        let failed: Vec<_> = evs
            .iter()
            .filter_map(|ev| match ev {
                Event::LoadFailed {
                    path,
                    msg,
                    play,
                    token,
                } => Some((path.as_path(), msg.as_str(), *play, *token)),
                _ => None,
            })
            .collect();
        assert_eq!(failed, [(file, words, asked, token)], "{evs:?}");
        assert!(
            !evs.iter()
                .any(|ev| matches!(ev, Event::Error { .. } | Event::TrackEnded { .. })),
            "{evs:?}"
        );
    }

    #[test]
    fn a_file_without_a_frame_is_a_failed_load() {
        use crate::audio::decoder::fixtures::TestSource;
        let dir = crate::config::test_dir("engine-no-frame");
        let [empty, broken] = ["empty.wav", "broken.wav"].map(|n| dir.join(n));
        crate::library::scanner::tests::write_wav(&empty, 0);
        crate::library::scanner::tests::write_wav(&broken, 8000);
        for (p, words) in [
            (&empty, "The file has no sound"),
            (&broken, "The file cannot be read"),
        ] {
            for play in [true, false] {
                let (mut e, events, mut ring) = test_engine();
                e.load(p.clone(), play, ReplayGain::default(), 7);
                if *p == broken {
                    let bytes = std::fs::read(p).unwrap();
                    let source = Box::new(TestSource::new(bytes, Some(44), false));
                    e.cur.as_mut().unwrap().decoder = lent_source(&e.released, p, source).unwrap();
                }
                events.try_iter().for_each(drop);
                let evs = run_silent(&mut e, &events, &mut ring);
                assert_failed_load(&evs, p, words, play, 7);
                assert_eq!(e.state, PlayerState::Stopped);
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_successor_without_a_frame_leaves_its_predecessor_alone() {
        use crate::audio::decoder::fixtures::TestSource;
        let dir = crate::config::test_dir("engine-successor-no-frame");
        for rate in [8000, 44100, 48000] {
            let [a, empty, broken] =
                ["a", "empty", "broken"].map(|n| dir.join(format!("{n}-{rate}.wav")));
            write_tone_wav(&a, rate, 0, rate, 440.0);
            write_tone_wav(&empty, rate, 0, 0, 440.0);
            write_tone_wav(&broken, rate, 0, rate, 440.0);
            for mode in [SpeedMode::Varispeed, SpeedMode::Tempo] {
                let play = |next: Option<&PathBuf>| {
                    let (mut e, events, mut ring) = test_engine();
                    e.handle(Command::SetSpeedMode(mode));
                    e.handle(Command::SetSpeed(1.25));
                    e.load(a.clone(), true, ReplayGain::default(), 1);
                    consume(&e, &mut ring, 0);
                    if let Some(next) = next {
                        prefetch_now(&mut e, next.clone());
                        if *next == broken {
                            let bytes = std::fs::read(next).unwrap();
                            let source = Box::new(TestSource::new(bytes, Some(44), false));
                            e.next.as_mut().unwrap().1 =
                                lent_source(&e.released, next, source).unwrap();
                        }
                    }
                    events.try_iter().for_each(drop);
                    let evs = run_to_end(&mut e, &events, &mut ring);
                    assert!(
                        !evs.iter().any(|ev| matches!(
                            ev,
                            Event::Advanced { .. } | Event::Error { .. } | Event::LoadFailed { .. }
                        )),
                        "{rate} {mode:?} {next:?}: {evs:?}"
                    );
                    assert_eq!(count_ended(&evs), 1, "{rate} {mode:?} {next:?}: {evs:?}");
                    e.consumed()
                };
                let alone = play(None);
                assert_eq!(play(Some(&empty)), alone, "{rate} {mode:?} empty");
                assert_eq!(play(Some(&broken)), alone, "{rate} {mode:?} broken");
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The first decode after a seek may give no frame: that is the end of the track.
    #[test]
    fn no_frame_after_a_seek_is_a_normal_end() {
        let dir = crate::config::test_dir("engine-no-frame-after-seek");
        let [whole, short] = ["whole.wav", "short.wav"].map(|n| dir.join(n));
        crate::library::scanner::tests::write_wav(&whole, 8000);
        // The header names 1 s, the file holds the first half.
        crate::library::scanner::tests::write_wav(&short, 8000);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&short)
            .unwrap()
            .set_len(44 + 8000)
            .unwrap();
        let end = Duration::from_secs(1);
        for p in [&whole, &short] {
            for resume in [true, false] {
                let (mut e, events, mut ring) = test_engine();
                let gain = ReplayGain::default();
                if resume {
                    e.handle(Command::Resume {
                        path: p.clone(),
                        at: end,
                        gain,
                        token: 1,
                    });
                    settle_load(&mut e);
                    e.handle(Command::Play);
                } else {
                    e.handle(Command::Load {
                        path: p.clone(),
                        play: true,
                        gain,
                        token: 1,
                    });
                    e.handle(Command::Seek(end));
                    settle_load(&mut e);
                }
                let mut evs: Vec<Event> = events.try_iter().collect();
                consume(&e, &mut ring, 0);
                evs.extend(run_to_end(&mut e, &events, &mut ring));
                assert!(
                    !evs.iter()
                        .any(|ev| matches!(ev, Event::LoadFailed { .. } | Event::Error { .. })),
                    "{p:?} {resume}: {evs:?}"
                );
                assert_eq!(count_ended(&evs), 1, "{p:?} {resume}: {evs:?}");
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A header that names more length than the file has, with a seek past its
    /// real end before the first frame is decoded, ends the track.
    #[test]
    fn a_seek_past_the_real_end_of_a_truncated_flac_is_a_normal_end() {
        let dir = crate::config::test_dir("engine-flac-seek-past-end");
        let p = dir.join("short.flac");
        let cut = write_silent_flac(&p, 500);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&p)
            .unwrap()
            .set_len(cut as u64)
            .unwrap();
        let end = Duration::from_secs(1);
        let (mut e, events, mut ring) = test_engine();
        e.handle(Command::Load {
            path: p.clone(),
            play: true,
            gain: ReplayGain::default(),
            token: 1,
        });
        e.handle(Command::Seek(end));
        settle_load(&mut e);
        let mut evs: Vec<Event> = events.try_iter().collect();
        consume(&e, &mut ring, 0);
        evs.extend(run_to_end(&mut e, &events, &mut ring));
        assert!(
            !evs.iter().any(|ev| matches!(ev, Event::LoadFailed { .. })),
            "{evs:?}"
        );
        assert_eq!(count_ended(&evs), 1, "{evs:?}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_rate_of_zero_is_a_failed_load() {
        let dir = crate::config::test_dir("engine-rate-zero");
        let a = dir.join("zero.wav");
        write_tone_wav(&a, 0, 0, 800, 440.0);
        let (mut e, events, mut ring) = test_engine();
        e.load(a.clone(), true, ReplayGain::default(), 1);
        events.try_iter().for_each(drop);
        let evs = run_silent(&mut e, &events, &mut ring);
        assert_failed_load(&evs, &a, "The file is damaged", true, 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The successor is carried on the guessed 44100 Hz, and its first packet rebuilds the chain.
    #[test]
    fn a_join_into_a_file_that_names_no_rate_is_the_join_of_one_that_does() {
        let dir = crate::config::test_dir("engine-no-rate-join");
        let [a, b] = ["a.wav", "b.wav"].map(|n| dir.join(n));
        write_tone_wav(&a, 44100, 0, 44100, 440.0);
        write_tone_wav(&b, 48000, 0, 48000, 880.0);
        let play = |named: bool| {
            let (mut e, events, mut ring) = test_engine();
            e.load(a.clone(), true, ReplayGain::default(), 1);
            consume(&e, &mut ring, 0);
            prefetch_now(&mut e, b.clone());
            let mut d = Decoder::open(&b).unwrap();
            if !named {
                d.info.sample_rate = None;
            }
            e.next.as_mut().unwrap().1 = Reader::spawn(d, &e.released);
            events.try_iter().for_each(drop);
            let (mut out, mut mark, mut ended) = (Vec::new(), None, false);
            for _ in 0..2000 {
                e.fill();
                mark = mark.or_else(|| e.transitions.front().map(|&(m, ..)| m));
                e.check_progress();
                if events
                    .try_iter()
                    .any(|ev| matches!(ev, Event::TrackEnded { .. }))
                {
                    ended = true;
                    break;
                }
                take_left(&e, &mut ring, 777, &mut out);
            }
            assert!(ended, "no TrackEnded");
            (mark.expect("no gapless transition"), e.pushed_total, out)
        };
        let (mark, pushed, out) = play(true);
        let (guessed_mark, guessed_pushed, guessed_out) = play(false);
        assert_eq!((guessed_mark, guessed_pushed), (mark, pushed));
        assert_eq!((mark, pushed), (48_000, 96_000));
        assert!(guessed_out == out, "the joins differ in sound");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn load_stores_gain_in_current_and_last() {
        let dir = crate::config::test_dir("engine-gain-load");
        let a = dir.join("a.wav");
        crate::library::scanner::tests::write_wav(&a, 800);
        let (mut e, _events, _ring) = test_engine();
        e.load(a, true, gain_db(-3.0), 1);
        assert_eq!(e.cur.as_ref().map(|c| c.gain), Some(gain_db(-3.0)));
        assert_eq!(e.last_gain, gain_db(-3.0));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn gapless_successor_carries_its_gain() {
        let dir = crate::config::test_dir("engine-gain-gapless");
        let [a, b] = ["a.wav", "b.wav"].map(|n| dir.join(n));
        crate::library::scanner::tests::write_wav_rate(&a, 8000, 8000);
        crate::library::scanner::tests::write_wav_rate(&b, 8000, 8000);
        let (mut e, events, mut ring) = test_engine();
        e.load(a, true, gain_db(-3.0), 1);
        consume(&e, &mut ring, 0);
        prefetch_now_gain(&mut e, b.clone(), gain_db(-9.0));
        events.try_iter().for_each(drop);
        let mut switched = false;
        for _ in 0..1000 {
            e.fill();
            if !switched && !e.transitions.is_empty() {
                switched = true;
                assert_eq!(e.cur.as_ref().map(|c| c.gain), Some(gain_db(-9.0)));
                // Not audible yet: A's gain is still the reported one.
                assert_eq!(e.last_gain, gain_db(-3.0));
            }
            e.check_progress();
            if e.transitions.is_empty() && switched {
                break;
            }
            consume(&e, &mut ring, 777);
        }
        assert!(switched);
        assert_eq!(e.last_gain, gain_db(-9.0));
        assert_eq!(e.last_path.as_ref(), Some(&b));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A (2 s) is playing and B is prefetched under token 2; runs until the
    /// engine has switched to B's decoder but A is still audible.
    fn into_gapless_window(
        e: &mut Engine,
        events: &crossbeam_channel::Receiver<Event>,
        ring: &mut rtrb::Consumer<f32>,
        dir: &std::path::Path,
    ) -> [PathBuf; 2] {
        let [a, b] = ["a.wav", "b.wav"].map(|n| dir.join(n));
        crate::library::scanner::tests::write_wav_rate(&a, 16000, 8000);
        crate::library::scanner::tests::write_wav_rate(&b, 8000, 8000);
        e.load(a.clone(), true, ReplayGain::default(), 1);
        consume(e, ring, 0);
        prefetch_now(e, b.clone());
        for _ in 0..1000 {
            e.fill();
            if !e.transitions.is_empty() {
                break;
            }
            e.check_progress();
            consume(e, ring, 777);
        }
        assert!(!e.transitions.is_empty(), "no gapless switch");
        events.try_iter().for_each(drop);
        [a, b]
    }

    #[test]
    fn seek_rel_in_gapless_window_seeks_predecessor() {
        let dir = crate::config::test_dir("engine-window-seek");
        let (mut e, events, mut ring) = test_engine();
        let [a, b] = into_gapless_window(&mut e, &events, &mut ring, &dir);
        e.handle(Command::SeekRelMs(-1000));
        let evs: Vec<Event> = events.try_iter().collect();
        assert!(
            !evs.iter().any(|ev| matches!(ev, Event::Advanced { .. })),
            "{evs:?}"
        );
        let seeked: Vec<_> = evs
            .iter()
            .filter_map(|ev| match ev {
                Event::Seeked { pos, token } => Some((*pos, *token)),
                _ => None,
            })
            .collect();
        assert_eq!(seeked.len(), 1, "{evs:?}");
        let (pos, token) = seeked[0];
        assert_eq!(token, 1);
        assert!(
            pos >= Duration::from_millis(600) && pos <= Duration::from_millis(1000),
            "{pos:?}"
        );
        assert_eq!(e.last_path.as_ref(), Some(&a));
        assert_eq!(e.cur.as_ref().map(|c| &c.decoder.info.path), Some(&a));
        assert!(e.transitions.is_empty());
        assert_eq!(e.pending.as_ref(), Some(&b));
        assert_eq!(e.pending_token, 2);

        let mut advanced = None;
        for _ in 0..2000 {
            let r = recv_prefetch_if_pending(&e);
            if let Some(r) = r {
                e.prefetched(r);
            }
            e.fill();
            e.check_progress();
            for ev in events.try_iter() {
                if let Event::Advanced { info, token } = ev {
                    advanced = Some((info.path, token));
                }
            }
            if advanced.is_some() {
                break;
            }
            consume(&e, &mut ring, 777);
        }
        assert_eq!(advanced, Some((b, 2)));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn seek_in_gapless_window_seeks_predecessor() {
        let dir = crate::config::test_dir("engine-window-seek-abs");
        let (mut e, events, mut ring) = test_engine();
        let [a, _b] = into_gapless_window(&mut e, &events, &mut ring, &dir);
        e.handle(Command::Seek(Duration::from_millis(500)));
        let evs: Vec<Event> = events.try_iter().collect();
        assert!(
            !evs.iter().any(|ev| matches!(ev, Event::Advanced { .. })),
            "{evs:?}"
        );
        let seeked: Vec<_> = evs
            .iter()
            .filter_map(|ev| match ev {
                Event::Seeked { pos, token } => Some((*pos, *token)),
                _ => None,
            })
            .collect();
        assert_eq!(seeked.len(), 1, "{evs:?}");
        assert_eq!(seeked[0].1, 1);
        assert!(
            seeked[0].0 <= Duration::from_millis(500),
            "{:?}",
            seeked[0].0
        );
        assert_eq!(e.last_path.as_ref(), Some(&a));
        assert!(e.transitions.is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn play_in_gapless_window_restarts_predecessor() {
        let dir = crate::config::test_dir("engine-window-play");
        let (mut e, events, mut ring) = test_engine();
        let [a, _b] = into_gapless_window(&mut e, &events, &mut ring, &dir);
        assert_eq!(e.state, PlayerState::Playing);
        e.handle(Command::Play);
        let evs: Vec<Event> = events.try_iter().collect();
        assert!(
            !evs.iter().any(|ev| matches!(ev, Event::Advanced { .. })),
            "{evs:?}"
        );
        let seeked: Vec<_> = evs
            .iter()
            .filter_map(|ev| match ev {
                Event::Seeked { pos, token } => Some((*pos, *token)),
                _ => None,
            })
            .collect();
        assert_eq!(seeked.len(), 1, "{evs:?}");
        assert_eq!(seeked[0], (Duration::ZERO, 1));
        assert_eq!(e.last_path.as_ref(), Some(&a));
        assert_eq!(e.cur.as_ref().map(|c| &c.decoder.info.path), Some(&a));
        assert!(e.transitions.is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn failed_seek_in_gapless_window_advances_to_successor() {
        use crate::audio::decoder::fixtures::TestSource;
        let dir = crate::config::test_dir("engine-window-failed-seek");
        let (mut e, events, mut ring) = test_engine();
        let [_a, b] = into_gapless_window(&mut e, &events, &mut ring, &dir);
        let mark = e.transitions.front().map(|&(m, ..)| m).expect("mark");
        // The reopen reads its header from the first read-ahead block; the
        // forward scan of the seek then hits the injected read error.
        e.reopen = |p| {
            Decoder::open_source(
                p,
                Box::new(TestSource::new(std::fs::read(p)?, Some(1024), false)),
            )
        };
        e.handle(Command::Seek(Duration::from_millis(500)));
        let evs: Vec<Event> = events.try_iter().collect();
        assert_eq!(
            evs.iter()
                .filter(|ev| matches!(ev, Event::Error { path: None, .. }))
                .count(),
            1,
            "{evs:?}"
        );
        assert!(
            !evs.iter().any(|ev| matches!(ev, Event::Seeked { .. })),
            "{evs:?}"
        );
        assert!(
            !evs.iter().any(|ev| matches!(ev, Event::Advanced { .. })),
            "{evs:?}"
        );
        assert_eq!(e.cur.as_ref().map(|c| &c.decoder.info.path), Some(&b));
        assert!(!e.transitions.is_empty());

        let mut advanced = None;
        let mut at_mark_before = false;
        for _ in 0..2000 {
            e.fill();
            let consumed = e.consumed();
            let earlier = at_mark_before;
            at_mark_before |= consumed >= mark;
            e.check_progress();
            for ev in events.try_iter() {
                if let Event::Advanced { info, token } = ev {
                    advanced = Some((info.path, token, consumed, earlier));
                }
            }
            if advanced.is_some() {
                break;
            }
            consume(&e, &mut ring, 777);
        }
        let (path, token, consumed, earlier) =
            advanced.expect("Advance after a failed window seek");
        assert_eq!((path, token), (b, 2));
        assert!(consumed >= mark, "advanced at {consumed}, mark {mark}");
        assert!(
            !earlier,
            "Advanced did not come at the first check_progress with consumed >= mark"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The result of the open in flight, if any, without blocking when none is.
    fn recv_prefetch_if_pending(e: &Engine) -> Option<Prefetched> {
        e.prefetch_rx.try_recv().ok().or_else(|| {
            e.pending
                .as_ref()
                .and_then(|_| e.prefetch_rx.recv_timeout(Duration::from_secs(5)).ok())
        })
    }

    #[test]
    fn prefetch_none_in_gapless_window_ends_predecessor() {
        let dir = crate::config::test_dir("engine-window-revoke");
        let (mut e, events, mut ring) = test_engine();
        let [a, b] = into_gapless_window(&mut e, &events, &mut ring, &dir);
        let mark = e.transitions.front().map(|&(m, ..)| m).expect("mark");
        e.handle(Command::PrefetchNext(None));
        // A new announcement during the drain is ignored.
        e.prefetch(Some((b, ReplayGain::default(), 3)));
        assert!(e.pending.is_none() && e.next.is_none());

        let mut ended = 0;
        for _ in 0..2000 {
            e.fill();
            let consumed = e.consumed();
            e.check_progress();
            for ev in events.try_iter() {
                match ev {
                    Event::TrackEnded { token } => {
                        assert_eq!(token, 1);
                        assert!(consumed >= mark, "ended at {consumed}, mark {mark}");
                        ended += 1;
                    }
                    Event::Advanced { .. } => panic!("Advanced after revoke"),
                    _ => {}
                }
            }
            if ended > 0 {
                break;
            }
            assert!(
                consumed < mark || ended > 0,
                "consumed {consumed} past mark {mark}"
            );
            consume(&e, &mut ring, 777);
        }
        assert_eq!(ended, 1);
        assert_eq!(e.state, PlayerState::Stopped);
        assert_eq!(e.last_path.as_ref(), Some(&a));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn revoked_successor_plays_no_frame_after_the_mark() {
        let dir = crate::config::test_dir("engine-window-revoke-callback");
        let [a, b] = ["a.wav", "b.wav"].map(|n| dir.join(n));
        write_tone_wav(&a, 48000, 0, 24000, 440.0);
        write_tone_wav(&b, 48000, 0, 48000, 440.0);
        let (mut e, events, ring) = test_engine();
        let mut cb = crate::audio::output::test_callback(e.shared.clone(), ring, 48000);
        let mut data = vec![0.0f32; 1024 * 2];
        e.load(a, true, ReplayGain::default(), 1);
        prefetch_now(&mut e, b);
        for _ in 0..1000 {
            e.fill();
            if !e.transitions.is_empty() {
                break;
            }
            e.check_progress();
            cb(&mut data);
        }
        let mark = e.transitions.front().map(|&(m, ..)| m).expect("mark");
        e.handle(Command::PrefetchNext(None));
        assert_eq!(
            e.shared.play_until.load(Ordering::Acquire),
            mark.max(0) as u64,
            "revoke did not set play_until"
        );

        let mut ended = false;
        for _ in 0..2000 {
            e.fill();
            e.check_progress();
            for ev in events.try_iter() {
                match ev {
                    Event::TrackEnded { token } => {
                        assert_eq!(token, 1);
                        ended = true;
                    }
                    Event::Advanced { .. } => panic!("Advanced after revoke"),
                    _ => {}
                }
            }
            let before = e.shared.consumed.load(Ordering::Acquire);
            cb(&mut data);
            let after = e.shared.consumed.load(Ordering::Acquire);
            assert!(after <= mark as u64, "consumed {after} past mark {mark}");
            for i in 0..data.len() / 2 {
                if before + i as u64 >= mark as u64 {
                    assert_eq!(
                        (data[i * 2], data[i * 2 + 1]),
                        (0.0, 0.0),
                        "frame {} at/past mark {mark} is audible",
                        before + i as u64
                    );
                }
            }
            if ended {
                break;
            }
        }
        assert!(ended, "no TrackEnded");
        for _ in 0..10 {
            e.check_progress();
            data.fill(1.0);
            cb(&mut data);
            assert!(
                data.iter().all(|&s| s == 0.0),
                "audio after TrackEnded: {:?}",
                &data[..data.len().min(8)]
            );
        }
        assert_eq!(e.shared.play_until.load(Ordering::Acquire), u64::MAX);
        assert!(!e.shared.flush.load(Ordering::Acquire));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn late_revoke_keeps_the_audible_successor() {
        let dir = crate::config::test_dir("engine-late-revoke");
        let [a, b] = ["a.wav", "b.wav"].map(|n| dir.join(n));
        write_tone_wav(&a, 48000, 0, 24000, 440.0);
        write_tone_wav(&b, 48000, 0, 48000, 440.0);
        let (mut e, events, ring) = test_engine();
        let mut cb = crate::audio::output::test_callback(e.shared.clone(), ring, 48000);
        let mut data = vec![0.0f32; 1024 * 2];
        let shared = e.shared.clone();
        let mut heard: Vec<f32> = Vec::new();
        let mut play = |heard: &mut Vec<f32>| {
            let before = shared.consumed.load(Ordering::Acquire);
            cb(&mut data);
            let n = (shared.consumed.load(Ordering::Acquire) - before) as usize;
            heard.extend(data.iter().step_by(2).take(n));
        };
        e.load(a, true, ReplayGain::default(), 1);
        prefetch_now(&mut e, b);
        for _ in 0..1000 {
            e.fill();
            if !e.transitions.is_empty() {
                break;
            }
            e.check_progress();
            play(&mut heard);
        }
        let mark = e.transitions.front().map(|&(m, ..)| m).expect("mark");
        for _ in 0..1000 {
            if e.consumed() > mark {
                break;
            }
            e.fill();
            play(&mut heard);
        }
        assert!(e.consumed() > mark, "mark {mark} not crossed");
        e.handle(Command::PrefetchNext(None));

        let mut advanced = 0;
        let mut ended = false;
        for _ in 0..2000 {
            e.fill();
            e.check_progress();
            for ev in events.try_iter() {
                match ev {
                    Event::Advanced { token, .. } => {
                        assert_eq!(token, 2);
                        assert!(!ended, "Advanced after TrackEnded");
                        advanced += 1;
                    }
                    Event::TrackEnded { token } => {
                        assert_eq!(token, 2, "TrackEnded after a late revoke");
                        ended = true;
                    }
                    _ => {}
                }
            }
            if ended {
                break;
            }
            play(&mut heard);
        }
        assert_eq!(advanced, 1, "Advanced count");
        assert!(ended, "no TrackEnded");
        assert_eq!(e.consumed(), 72000);
        let around = mark as usize - 4800..mark as usize + 4800;
        let mut silent = 0;
        for (i, s) in heard[around.clone()].iter().enumerate() {
            silent = if s.abs() < 1e-4 { silent + 1 } else { 0 };
            assert!(silent <= 240, "silence at frame {}", around.start + i);
        }
        assert_eq!(e.shared.play_limit(), None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn revoke_keeps_the_stretched_tail() {
        let dir = crate::config::test_dir("engine-revoke-tail");
        let [a, b] = ["a.wav", "b.wav"].map(|n| dir.join(n));
        write_tone_wav(&a, 48000, 0, 48000, 440.0);
        write_tone_wav(&b, 48000, 0, 48000, 440.0);
        let (mut e, events, ring) = tempo_engine(1.5);
        let mut cb = crate::audio::output::test_callback(e.shared.clone(), ring, 48000);
        let mut data = vec![0.0f32; 1024 * 2];
        let shared = e.shared.clone();
        let mut heard: Vec<f32> = Vec::new();
        let mut play = |heard: &mut Vec<f32>| {
            let before = shared.consumed.load(Ordering::Acquire);
            cb(&mut data);
            let n = (shared.consumed.load(Ordering::Acquire) - before) as usize;
            heard.extend(data.iter().step_by(2).take(n));
        };
        e.load(a, true, ReplayGain::default(), 1);
        prefetch_now(&mut e, b);
        for _ in 0..1000 {
            e.fill();
            if !e.transitions.is_empty() {
                break;
            }
            e.check_progress();
            play(&mut heard);
        }
        let mark = e.transitions.front().map(|&(m, ..)| m).expect("mark");
        assert!(
            mark > e.pushed_total,
            "precondition: mark {mark}, pushed {}",
            e.pushed_total
        );
        e.handle(Command::PrefetchNext(None));

        let mut ended = false;
        for _ in 0..100 {
            e.fill();
            e.check_progress();
            for ev in events.try_iter() {
                match ev {
                    Event::TrackEnded { token } => {
                        assert_eq!(token, 1);
                        ended = true;
                    }
                    Event::Advanced { .. } => panic!("Advanced after revoke"),
                    _ => {}
                }
            }
            if ended {
                break;
            }
            play(&mut heard);
        }
        assert!(
            ended,
            "no TrackEnded, consumed {} mark {mark}",
            e.consumed()
        );
        let consumed = e.consumed();
        assert!(
            (consumed - mark).abs() <= 2,
            "consumed {consumed}, mark {mark}"
        );
        let end = consumed as usize;
        let mut silent = 0;
        for (i, s) in heard[end - 4800..end - 240].iter().enumerate() {
            silent = if s.abs() < 1e-4 { silent + 1 } else { 0 };
            assert!(silent <= 240, "silence at frame {}", end - 4800 + i);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn revoke_before_at_and_after_the_mark() {
        let dir = crate::config::test_dir("engine-revoke-positions");
        let [a, b] = ["a.wav", "b.wav"].map(|n| dir.join(n));
        for (name, tempo, rate) in [
            ("varispeed", false, 48000),
            ("varispeed resampled", false, 44100),
            ("Tempo 1.5", true, 48000),
        ] {
            for p in [&a, &b] {
                write_tone_wav(p, rate, 0, rate, 440.0);
            }
            for offset in [-1i64, 0, 1] {
                let case = format!("{name}, revoke at mark{offset:+}");
                let (mut e, events, ring) = if tempo {
                    tempo_engine(1.5)
                } else {
                    test_engine()
                };
                let mut cb = crate::audio::output::test_callback(e.shared.clone(), ring, 48000);
                let shared = e.shared.clone();
                let mut heard: Vec<f32> = Vec::new();
                // Plays one buffer and returns it with the frame it starts at.
                let mut play = |heard: &mut Vec<f32>, frames: usize| {
                    let mut data = vec![1.0f32; frames * 2];
                    let before = shared.consumed.load(Ordering::Acquire);
                    cb(&mut data);
                    let n = (shared.consumed.load(Ordering::Acquire) - before) as usize;
                    heard.extend(data.iter().step_by(2).take(n));
                    (before as i64, data)
                };
                e.load(a.clone(), true, ReplayGain::default(), 1);
                prefetch_now(&mut e, b.clone());
                for _ in 0..1000 {
                    e.fill();
                    if !e.transitions.is_empty() {
                        break;
                    }
                    e.check_progress();
                    play(&mut heard, 1024);
                }
                let mark = e.transitions.front().map(|&(m, ..)| m).expect(&case);
                let at = mark + offset;
                assert!(e.consumed() < at, "{case}: already at {}", e.consumed());
                for _ in 0..1000 {
                    let left = at - e.consumed();
                    if left == 0 {
                        break;
                    }
                    e.fill();
                    play(&mut heard, left.min(1024) as usize);
                }
                assert_eq!(e.consumed(), at, "{case}: position not reached");
                e.handle(Command::PrefetchNext(None));

                let late = offset > 0;
                let last = if late { 2 } else { 1 };
                let mut advanced = 0;
                let mut ended = false;
                for _ in 0..2000 {
                    e.fill();
                    e.check_progress();
                    for ev in events.try_iter() {
                        match ev {
                            Event::Advanced { token, .. } => {
                                assert!(late, "{case}: Advanced");
                                assert_eq!(token, 2, "{case}: Advanced token");
                                advanced += 1;
                            }
                            Event::TrackEnded { token } => {
                                assert_eq!(token, last, "{case}: TrackEnded token");
                                ended = true;
                            }
                            _ => {}
                        }
                    }
                    if ended {
                        break;
                    }
                    let (before, data) = play(&mut heard, 1024);
                    if !late {
                        let consumed = e.consumed();
                        assert!(consumed <= mark, "{case}: consumed {consumed}, mark {mark}");
                        let past = (mark - before).max(0) as usize * 2;
                        assert!(
                            data.iter().skip(past).all(|&s| s == 0.0),
                            "{case}: audio past mark {mark}"
                        );
                    }
                }
                assert!(ended, "{case}: no TrackEnded, consumed {}", e.consumed());
                if late {
                    assert_eq!(advanced, 1, "{case}: Advanced count");
                    let mut silent = 0;
                    let around = mark as usize - 2400..mark as usize + 2400;
                    for (i, s) in heard[around.clone()].iter().enumerate() {
                        silent = if s.abs() < 1e-4 { silent + 1 } else { 0 };
                        assert!(silent <= 240, "{case}: silence at {}", around.start + i);
                    }
                    assert_eq!(e.shared.play_limit(), None, "{case}: limit left");
                } else {
                    let consumed = e.consumed();
                    assert!(
                        (mark - 2..=mark).contains(&consumed),
                        "{case}: consumed {consumed}, mark {mark}"
                    );
                    for _ in 0..10 {
                        e.check_progress();
                        let (_, data) = play(&mut heard, 1024);
                        assert!(
                            data.iter().all(|&s| s == 0.0),
                            "{case}: audio after TrackEnded"
                        );
                    }
                }
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn resampled_joins_keep_marks_clock_and_length() {
        let dir = crate::config::test_dir("engine-resampled-joins");
        // Non-empty tracks outlast the ring, so each successor is prefetched in time.
        let lens = [30011u32, 44107, 22051, 30013, 0];
        let files: Vec<PathBuf> = (0..lens.len())
            .map(|i| dir.join(format!("{i}.wav")))
            .collect();
        for (path, len) in files.iter().zip(lens) {
            write_tone_wav(path, 44100, 0, len, 440.0);
        }
        for speed in [1.0f32, 1.25] {
            let at = |tracks: usize| {
                let frames: u32 = lens[..tracks].iter().sum();
                (frames as f64 * 48000.0 / (44100.0 * speed as f64)).round() as i64
            };
            let (mut e, events, mut ring) = test_engine();
            e.handle(Command::SetSpeed(speed));
            e.load(files[0].clone(), true, ReplayGain::default(), 0);
            consume(&e, &mut ring, 0);
            events.try_iter().for_each(drop);
            let (mut prefetched, mut advanced, mut ended) = (1, 0, Vec::new());
            for _ in 0..2000 {
                if prefetched < lens.len()
                    && e.cur
                        .as_ref()
                        .is_some_and(|c| c.decoder.info.path == files[prefetched - 1])
                {
                    let next = files[prefetched].clone();
                    e.prefetch(Some((next, ReplayGain::default(), prefetched as LoadToken)));
                    let r = recv_prefetch(&e);
                    e.prefetched(r);
                    prefetched += 1;
                }
                e.fill();
                assert!(e.cur.as_ref().is_none_or(|c| !c.chain.held()), "{speed}");
                for &(mark, _, _, token) in &e.transitions {
                    assert_eq!(mark, at(token as usize), "{speed}: mark {token}");
                }
                e.check_progress();
                for ev in events.try_iter() {
                    match ev {
                        Event::Advanced { token, .. } => {
                            advanced += 1;
                            assert_eq!(token, advanced as LoadToken, "{speed}");
                            assert!(e.consumed() >= at(advanced), "{speed}: early {token}");
                            let start = e.shared.track_start.load(Ordering::Acquire);
                            assert_eq!(start, at(advanced), "{speed}: start {token}");
                        }
                        Event::TrackEnded { token } => ended.push(token),
                        Event::Error { msg, .. } => panic!("{speed}: {msg}"),
                        _ => {}
                    }
                }
                let due = e.transitions.front().is_some_and(|t| t.0 <= e.consumed());
                assert!(!due, "{speed}: Advanced late at {}", e.consumed());
                consume(&e, &mut ring, 777);
            }
            assert_eq!(advanced, 3, "{speed}");
            assert_eq!(ended, [3], "{speed}");
            assert_eq!(e.consumed(), at(lens.len()), "{speed}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn revoke_drains_the_carried_resampler_up_to_the_mark() {
        let dir = crate::config::test_dir("engine-revoke-carried");
        let [a, b] = ["a.wav", "b.wav"].map(|n| dir.join(n));
        write_tone_wav(&a, 44100, 0, 44904, 440.0);
        write_tone_wav(&b, 44100, 0, 44100, 440.0);
        let (mut e, events, mut ring) = test_engine();
        e.load(a, true, ReplayGain::default(), 1);
        consume(&e, &mut ring, 0);
        prefetch_now(&mut e, b);
        let mut heard = Vec::new();
        for _ in 0..2000 {
            e.fill();
            if !e.transitions.is_empty() {
                break;
            }
            take_left(&e, &mut ring, 64, &mut heard);
        }
        let mark = e.transitions.front().expect("no gapless switch").0;
        // Part of A is still inside the resampler.
        let buffered = e.pushed_total + ((e.buf.len() - e.buf_pos) / 2) as i64;
        assert!(buffered < mark, "buffered {buffered}, mark {mark}");
        e.handle(Command::PrefetchNext(None));
        heard.extend(play_all(&mut e, events, &mut ring));
        assert_eq!(mark, 48875);
        assert_eq!(e.consumed(), mark);
        for (n, &got) in heard.iter().enumerate().take(48775).skip(47375) {
            let want = 0.5 * (std::f64::consts::TAU * 440.0 * n as f64 / 48000.0).sin() as f32;
            assert!((got - want).abs() < 2e-3, "frame {n}: {got}, want {want}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn commands_in_a_resampled_window_leave_no_old_audio() {
        let dir = crate::config::test_dir("engine-window-commands");
        for (case, token, frames) in [
            ("seek", 2, 48000),
            ("speed", 2, 38400),
            ("mode", 2, 38400),
            ("output", 2, 44100),
            ("load", 7, 96000),
            ("seek after the join", 2, 48000),
        ] {
            let (mut e, events, mut ring) = test_engine();
            if case == "mode" {
                // At 1.0x a mode change is only stored and leaves the chain alone.
                e.handle(Command::SetSpeed(1.25));
            }
            let [a, _] = into_gapless_window(&mut e, &events, &mut ring, &dir);
            let before = e.consumed();
            match case {
                "seek" => {
                    e.handle(Command::Seek(Duration::from_millis(500)));
                    let r = recv_prefetch(&e);
                    e.prefetched(r);
                }
                "speed" => {
                    e.handle(Command::SetSpeed(1.25));
                }
                "mode" => {
                    e.handle(Command::SetSpeedMode(SpeedMode::Tempo));
                }
                "output" => {
                    let (new_ring, rx) = rtrb::RingBuffer::new(TEST_RING);
                    ring = rx;
                    e.handle(Command::SetOutput {
                        ring: new_ring,
                        rate: 44100,
                        generation: 0,
                    });
                }
                "load" => e.load(a, true, ReplayGain::default(), 7),
                _ => {
                    for _ in 0..1000 {
                        if e.transitions.is_empty() {
                            break;
                        }
                        e.fill();
                        e.check_progress();
                        consume(&e, &mut ring, 777);
                    }
                    assert!(e.transitions.is_empty(), "{case}: join not reached");
                    e.handle(Command::Seek(Duration::from_millis(250)));
                }
            }
            let evs = run_to_end(&mut e, &events, &mut ring);
            let ended = evs.iter().find_map(|ev| match ev {
                Event::TrackEnded { token } => Some(*token),
                _ => None,
            });
            assert_eq!(ended, Some(token), "{case}");
            let played = e.consumed() - e.shared.track_start.load(Ordering::Acquire);
            assert!((played - frames).abs() <= 1, "{case}: {played} frames");
            if case == "mode" {
                // Old audio kept in the ring or the chain would be heard before the restart.
                let heard = e.consumed() - before;
                assert!((heard - frames).abs() <= 1, "{case}: {heard} frames heard");
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn late_revoke_cuts_only_the_uncrossed_successor() {
        let dir = crate::config::test_dir("engine-late-revoke-chain");
        let [a, b, c] = ["a.wav", "b.wav", "c.wav"].map(|n| dir.join(n));
        write_tone_wav(&a, 48000, 0, 24000, 440.0);
        write_tone_wav(&b, 48000, 0, 4000, 440.0);
        write_tone_wav(&c, 48000, 0, 48000, 440.0);
        let (mut e, events, ring) = test_engine();
        let mut cb = crate::audio::output::test_callback(e.shared.clone(), ring, 48000);
        let mut data = vec![0.0f32; 1024 * 2];
        e.load(a, true, ReplayGain::default(), 1);
        prefetch_now(&mut e, b);
        for _ in 0..1000 {
            e.fill();
            if !e.transitions.is_empty() {
                break;
            }
            e.check_progress();
            cb(&mut data);
        }
        assert_eq!(e.transitions.len(), 1, "B not queued");
        e.prefetch(Some((c, ReplayGain::default(), 3)));
        let r = recv_prefetch(&e);
        e.prefetched(r);
        for _ in 0..1000 {
            e.fill();
            if e.transitions.len() == 2 {
                break;
            }
            cb(&mut data);
        }
        let marks: Vec<i64> = e.transitions.iter().map(|&(m, ..)| m).collect();
        assert_eq!(marks, [24000, 28000]);
        for _ in 0..1000 {
            if e.consumed() > marks[0] {
                break;
            }
            e.fill();
            cb(&mut data);
        }
        let consumed = e.consumed();
        assert!(
            consumed > marks[0] && consumed < marks[1],
            "consumed {consumed} not between the marks"
        );
        e.handle(Command::PrefetchNext(None));

        let mut advanced = Vec::new();
        let mut ended = false;
        for _ in 0..2000 {
            e.fill();
            e.check_progress();
            for ev in events.try_iter() {
                match ev {
                    Event::Advanced { token, .. } => advanced.push(token),
                    Event::TrackEnded { token } => {
                        assert_eq!(token, 2, "TrackEnded token");
                        ended = true;
                    }
                    _ => {}
                }
            }
            if ended {
                break;
            }
            cb(&mut data);
        }
        assert_eq!(advanced, [2], "Advanced tokens");
        assert!(ended, "no TrackEnded, consumed {}", e.consumed());
        assert_eq!(e.consumed(), 28000);
        for _ in 0..10 {
            e.check_progress();
            data.fill(1.0);
            cb(&mut data);
            assert!(data.iter().all(|&s| s == 0.0), "audio after TrackEnded");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn mark_crossed_after_announce_does_not_end_the_predecessor() {
        let dir = crate::config::test_dir("engine-mark-after-announce");
        let [a, b] = ["a.wav", "b.wav"].map(|n| dir.join(n));
        write_tone_wav(&a, 48000, 0, 24000, 440.0);
        write_tone_wav(&b, 48000, 0, 500, 440.0);
        let (mut e, events, ring) = test_engine();
        let mut cb = crate::audio::output::test_callback(e.shared.clone(), ring, 48000);
        let mut data = vec![0.0f32; 1024 * 2];
        e.load(a, true, ReplayGain::default(), 1);
        prefetch_now(&mut e, b);
        for _ in 0..1000 {
            e.fill();
            if !e.transitions.is_empty() && e.eof && e.buf.is_empty() {
                break;
            }
            e.check_progress();
            cb(&mut data);
        }
        let mark = e.transitions.front().map(|&(m, ..)| m).expect("mark");
        assert_eq!(e.pushed_total, mark + 500, "B not fully pushed");
        while e.consumed() + 1024 < mark {
            cb(&mut data);
        }
        assert!(e.consumed() < mark, "mark {mark} already crossed");
        events.try_iter().for_each(drop);
        let shared = e.shared.clone();
        let end = e.pushed_total as u64;
        e.after_announce = Some(Box::new(move || {
            for _ in 0..4 {
                if shared.consumed.load(Ordering::Acquire) < end {
                    cb(&mut data);
                }
            }
            assert_eq!(shared.consumed.load(Ordering::Acquire), end);
        }));
        e.check_progress();
        e.after_announce = None;
        e.check_progress();
        e.check_progress();
        let seen: Vec<(&str, LoadToken)> = events
            .try_iter()
            .filter_map(|ev| match ev {
                Event::Advanced { token, .. } => Some(("Advanced", token)),
                Event::TrackEnded { token } => Some(("TrackEnded", token)),
                _ => None,
            })
            .collect();
        assert_eq!(seen, [("Advanced", 2), ("TrackEnded", 2)]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn second_revoke_keeps_the_committed_successor() {
        let dir = crate::config::test_dir("engine-second-revoke");
        let [a, b, c] = ["a.wav", "b.wav", "c.wav"].map(|n| dir.join(n));
        write_tone_wav(&a, 48000, 0, 24000, 440.0);
        write_tone_wav(&b, 48000, 0, 4000, 440.0);
        write_tone_wav(&c, 48000, 0, 48000, 440.0);
        let (mut e, events, ring) = test_engine();
        // Once armed, the callback stops between its commit and the
        // `consumed` update until the revokes are done.
        let armed = Arc::new(AtomicBool::new(false));
        let (paused_tx, paused_rx) = crossbeam_channel::bounded::<()>(1);
        let (resume_tx, resume_rx) = crossbeam_channel::bounded::<()>(1);
        let pause = armed.clone();
        let mut cb = crate::audio::output::test_callback_after_commit(
            e.shared.clone(),
            ring,
            48000,
            move |_| {
                if pause.swap(false, Ordering::SeqCst) {
                    paused_tx.send(()).unwrap();
                    resume_rx.recv_timeout(Duration::from_secs(5)).unwrap();
                }
            },
        );
        let mut data = vec![0.0f32; 1024 * 2];
        let shared = e.shared.clone();
        let mut heard: Vec<f32> = Vec::new();
        let mut play = |heard: &mut Vec<f32>| {
            let before = shared.consumed.load(Ordering::Acquire);
            cb(&mut data);
            let n = (shared.consumed.load(Ordering::Acquire) - before) as usize;
            heard.extend(data.iter().step_by(2).take(n));
        };
        e.load(a, true, ReplayGain::default(), 1);
        prefetch_now(&mut e, b);
        for _ in 0..1000 {
            e.fill();
            if !e.transitions.is_empty() {
                break;
            }
            e.check_progress();
            play(&mut heard);
        }
        assert_eq!(e.transitions.len(), 1, "B not queued");
        e.prefetch(Some((c, ReplayGain::default(), 3)));
        let r = recv_prefetch(&e);
        e.prefetched(r);
        for _ in 0..1000 {
            e.fill();
            if e.transitions.len() == 2 {
                break;
            }
            play(&mut heard);
        }
        let marks: Vec<i64> = e.transitions.iter().map(|&(m, ..)| m).collect();
        assert_eq!(marks, [24000, 28000]);
        while e.consumed() + 1024 <= marks[0] {
            e.fill();
            play(&mut heard);
        }
        e.fill();
        armed.store(true, Ordering::SeqCst);
        std::thread::scope(|s| {
            s.spawn(|| play(&mut heard));
            paused_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            assert!(e.consumed() <= marks[0], "consumed already moved");
            e.handle(Command::PrefetchNext(None));
            e.handle(Command::PrefetchNext(None));
            resume_tx.send(()).unwrap();
        });
        assert!(e.consumed() > marks[0], "mark not crossed");

        let mut seen: Vec<(&str, LoadToken)> = Vec::new();
        for _ in 0..2000 {
            e.fill();
            e.check_progress();
            seen.extend(events.try_iter().filter_map(|ev| match ev {
                Event::Advanced { token, .. } => Some(("Advanced", token)),
                Event::TrackEnded { token } => Some(("TrackEnded", token)),
                _ => None,
            }));
            if seen.iter().any(|&(name, _)| name == "TrackEnded") {
                break;
            }
            play(&mut heard);
        }
        assert_eq!(seen, [("Advanced", 2), ("TrackEnded", 2)]);
        assert_eq!(e.consumed(), 28000);
        let mut silent = 0;
        for (i, s) in heard[marks[0] as usize - 2400..].iter().enumerate() {
            silent = if s.abs() < 1e-4 { silent + 1 } else { 0 };
            assert!(
                silent <= 240,
                "silence at frame {}",
                marks[0] - 2400 + i as i64
            );
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn short_successor_past_the_last_frame_still_ends() {
        let dir = crate::config::test_dir("engine-short-successor");
        let [a, b] = ["a.wav", "b.wav"].map(|n| dir.join(n));
        // At this length and speed the carried mark is one frame past the last
        // frame the chain ever puts out.
        write_tone_wav(&a, 44100, 0, 30011, 440.0);
        write_tone_wav(&b, 44100, 0, 1, 440.0);
        let (mut e, events, ring) = tempo_engine(1.5);
        let mut cb = crate::audio::output::test_callback(e.shared.clone(), ring, 48000);
        let mut data = vec![0.0f32; 1024 * 2];
        e.load(a, true, ReplayGain::default(), 1);
        prefetch_now(&mut e, b);
        let mut past_the_end = false;
        let mut seen: Vec<(&str, LoadToken)> = Vec::new();
        for _ in 0..1000 {
            e.fill();
            past_the_end |= e.transitions.iter().any(|&(m, ..)| m > e.pushed_total);
            e.check_progress();
            seen.extend(events.try_iter().filter_map(|ev| match ev {
                Event::Advanced { token, .. } => Some(("Advanced", token)),
                Event::TrackEnded { token } => Some(("TrackEnded", token)),
                _ => None,
            }));
            if seen.iter().any(|&(name, _)| name == "TrackEnded") {
                break;
            }
            cb(&mut data);
        }
        assert!(past_the_end, "no mark past the last frame");
        assert_eq!(seen, [("Advanced", 2), ("TrackEnded", 2)]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn gapless_pair_through_the_real_callback_is_continuous() {
        let dir = crate::config::test_dir("engine-gapless-pair-callback");
        let [a, b] = ["a.wav", "b.wav"].map(|n| dir.join(n));
        // 480 and 240 Hz at 48 kHz are whole cycles per file: A ends on a whole
        // cycle and B starts at phase 0, so the join is smooth, while the two
        // tracks remain distinguishable by waveform.
        write_tone_wav(&a, 48000, 0, 48000, 480.0);
        write_tone_wav(&b, 48000, 0, 48000, 240.0);
        let (mut e, events, ring) = test_engine();
        let mut cb = crate::audio::output::test_callback(e.shared.clone(), ring, 48000);
        let mut data = vec![0.0f32; 1024 * 2];
        e.load(a, true, ReplayGain::default(), 1);
        // The load's flush waits for the first callback to acknowledge it.
        cb(&mut data);
        assert!(data.iter().all(|&s| s == 0.0), "audio during load flush");
        prefetch_now(&mut e, b);

        let mut heard: Vec<f32> = Vec::with_capacity(96000);
        let mut advanced = Vec::new();
        let mut crossed_at = None;
        let mut ended = false;
        for _ in 0..1000 {
            e.fill();
            e.check_progress();
            let consumed = e.consumed();
            let mut advanced_now = false;
            for ev in events.try_iter() {
                match ev {
                    Event::Advanced { info, token } => {
                        assert_eq!(token, 2);
                        assert_eq!(info.path, dir.join("b.wav"));
                        advanced_now = true;
                        advanced.push(consumed);
                    }
                    Event::TrackEnded { token } => {
                        assert_eq!(token, 2);
                        ended = true;
                    }
                    _ => {}
                }
            }
            if consumed >= 48000 && crossed_at.is_none() {
                crossed_at = Some(consumed);
                assert!(
                    advanced_now,
                    "Advanced missing on the first check_progress at/after mark 48000 (consumed {consumed})"
                );
            }
            assert_eq!(
                e.shared.play_limit(),
                None,
                "play_until set during a normal gapless transition"
            );
            if ended {
                break;
            }
            let before = e.shared.consumed.load(Ordering::Acquire);
            cb(&mut data);
            let after = e.shared.consumed.load(Ordering::Acquire);
            let want = (96000usize.saturating_sub(before as usize)).min(1024);
            assert_eq!(
                (after - before) as usize,
                want,
                "callback underrun at frame {before}"
            );
            for i in 0..(after - before) as usize {
                heard.push(data[i * 2]);
            }
            assert_eq!(e.shared.play_limit(), None);
        }
        assert_eq!(heard.len(), 96000, "missing or extra frames at the join");
        assert!(ended, "no TrackEnded");
        assert_eq!(advanced.len(), 1, "Advanced seen at {advanced:?}");
        assert_eq!(
            Some(advanced[0]),
            crossed_at,
            "Advanced not reported on the first check_progress at/after mark 48000"
        );

        let sample = |freq: f32, n: usize| {
            0.5 * (2.0 * std::f32::consts::PI * freq * n as f32 / 48000.0).sin()
        };
        for (&s, n) in heard[2000..48000].iter().zip(2000..48000) {
            assert!(
                (s - sample(480.0, n)).abs() < 2e-3,
                "A frame {n}: {s} vs {}",
                sample(480.0, n)
            );
        }
        for (&s, n) in heard[48000..96000].iter().zip(48000..96000) {
            let b = n - 48000;
            assert!(
                (s - sample(240.0, b)).abs() < 2e-3,
                "B frame {b}: {s} vs {}",
                sample(240.0, b)
            );
        }
        for w in heard[1000..95000].windows(3) {
            assert!(
                !w.iter().all(|s| s.abs() < 1e-3),
                "silent gap in the gapless output at {:?}",
                w
            );
        }
        let join_max = (47900..48100)
            .map(|k| (heard[k + 1] - heard[k]).abs())
            .fold(0.0f32, f32::max);
        let ref_max = (10000..20000)
            .map(|k| (heard[k + 1] - heard[k]).abs())
            .fold(0.0f32, f32::max);
        assert!(
            join_max <= 1.5 * ref_max,
            "click at the join: delta {join_max}, reference max {ref_max}"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn successor_survives_speed_mode_and_output_changes_gaplessly() {
        let dir = crate::config::test_dir("engine-survives-gapless");
        let [a, b] = ["a.wav", "b.wav"].map(|n| dir.join(n));
        // A is 1.5 s: with 1 s it is already in the gapless window at the third
        // command (the ring alone holds 0.45 s of track at 1.5x).
        write_tone_wav(&a, 48000, 0, 72000, 480.0);
        write_tone_wav(&b, 48000, 0, 48000, 480.0);
        let (mut e, events, ring) = test_engine();
        let mut cb = crate::audio::output::test_callback(e.shared.clone(), ring, 48000);
        let mut data = vec![0.0f32; 1024 * 2];
        e.load(a, true, ReplayGain::default(), 1);
        prefetch_now(&mut e, b.clone());

        // Left channel of every frame the callback wrote, silence included.
        let mut heard: Vec<f32> = Vec::new();
        // `heard` index just past the last frame taken from the ring: whatever
        // follows is the final padding.
        let mut audio_end = 0;
        let mut advanced = Vec::new();
        let mut mark = None;
        let mut sent = 0;
        let mut switched_at = None;
        let mut ended = false;
        for _ in 0..2000 {
            e.fill();
            if mark.is_none() {
                mark = e.transitions.front().map(|&(m, ..)| m);
            }
            let crossed = mark.is_some_and(|m| e.consumed() >= m);
            e.check_progress();
            for ev in events.try_iter() {
                match ev {
                    Event::Advanced { info, token } => {
                        assert_eq!(token, 2);
                        assert_eq!(info.path, b, "advanced to the wrong track");
                        advanced.push(e.consumed());
                    }
                    Event::TrackEnded { token } => {
                        assert_eq!(token, 2, "the predecessor ended without its successor");
                        ended = true;
                    }
                    Event::Error { path, msg } => panic!("error for {path:?}: {msg}"),
                    _ => {}
                }
            }
            assert!(
                !crossed || !advanced.is_empty(),
                "no Advanced on the first progress check past the mark {mark:?}, consumed {}",
                e.consumed()
            );
            if ended {
                break;
            }
            if sent < 3 && e.consumed() >= [9600, 14400, 19200][sent] {
                assert!(
                    e.transitions.is_empty(),
                    "command {sent}: already in the gapless window"
                );
                match sent {
                    0 => {
                        e.handle(Command::SetSpeed(1.5));
                    }
                    1 => {
                        e.handle(Command::SetSpeedMode(SpeedMode::Tempo));
                    }
                    _ => {
                        let (new_ring, new_rx) = rtrb::RingBuffer::new(TEST_RING);
                        cb = crate::audio::output::test_callback(e.shared.clone(), new_rx, 48000);
                        switched_at = Some(heard.len());
                        e.handle(Command::SetOutput {
                            ring: new_ring,
                            rate: 48000,
                            generation: 0,
                        });
                    }
                }
                assert!(
                    e.next.as_ref().is_some_and(|n| n.0 == b && n.3 == 2),
                    "command {sent}: prefetched successor dropped"
                );
                sent += 1;
            }
            let before = e.consumed();
            cb(&mut data);
            let n = (e.consumed() - before) as usize;
            if n > 0 {
                audio_end = heard.len() + n;
            }
            heard.extend(data.iter().step_by(2).copied());
        }
        assert_eq!(sent, 3, "not every command was sent");
        assert!(ended, "no TrackEnded");
        let mark = mark.expect("no gapless transition");
        assert_eq!(advanced.len(), 1, "Advanced seen at {advanced:?}");
        assert!(advanced[0] >= mark, "Advanced at {advanced:?}, mark {mark}");
        // All of B, one second at 1.5x, is consumed from its mark.
        let b_frames = e.consumed() - mark;
        assert!(
            (b_frames - 32000).abs() <= 480,
            "{b_frames} frames heard from the mark"
        );
        // No gap once the last change settled: no silent run over 5 ms.
        let from = switched_at.expect("output switched") + 4800;
        let mut run = 0;
        let mut worst = 0;
        for s in &heard[from..audio_end - 4800] {
            if s.abs() < 0.01 {
                run += 1;
                worst = worst.max(run);
            } else {
                run = 0;
            }
        }
        assert!(worst <= 240, "silent run of {worst} frames");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn load_after_revoke_is_audible() {
        let dir = crate::config::test_dir("engine-load-after-revoke");
        let [a, b, c] = ["a.wav", "b.wav", "c.wav"].map(|n| dir.join(n));
        write_tone_wav(&a, 48000, 0, 24000, 440.0);
        write_tone_wav(&b, 48000, 0, 48000, 440.0);
        write_tone_wav(&c, 48000, 0, 48000, 440.0);
        let (mut e, events, ring) = test_engine();
        let mut cb = crate::audio::output::test_callback(e.shared.clone(), ring, 48000);
        let mut data = vec![0.0f32; 1024 * 2];
        e.load(a, true, ReplayGain::default(), 1);
        prefetch_now(&mut e, b);
        for _ in 0..1000 {
            e.fill();
            if !e.transitions.is_empty() {
                break;
            }
            e.check_progress();
            cb(&mut data);
        }
        assert!(!e.transitions.is_empty(), "no gapless switch");
        e.handle(Command::PrefetchNext(None));

        let mut ended = false;
        for _ in 0..2000 {
            e.fill();
            e.check_progress();
            for ev in events.try_iter() {
                match ev {
                    Event::TrackEnded { token } => {
                        assert_eq!(token, 1);
                        ended = true;
                    }
                    Event::Advanced { .. } => panic!("Advanced after revoke"),
                    _ => {}
                }
            }
            if ended {
                break;
            }
            cb(&mut data);
        }
        assert!(ended, "no TrackEnded for the revoked successor");

        e.load(c, true, ReplayGain::default(), 3);
        let mut loud = 0;
        for _ in 0..24 {
            e.fill();
            e.check_progress();
            cb(&mut data);
            for i in 0..data.len() / 2 {
                if data[i * 2].abs() > 0.01 {
                    loud += 1;
                }
            }
        }
        assert!(loud >= 20000, "only {loud} audible frames after load");
        assert_eq!(
            e.shared.play_limit(),
            None,
            "play_until not cleared after the revoke flush"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn repeated_prefetch_updates_gain_without_reopening() {
        let dir = crate::config::test_dir("engine-gain-reprefetch");
        let b = dir.join("b.wav");
        crate::library::scanner::tests::write_wav(&b, 800);
        let (mut e, _events, _ring) = test_engine();
        // In flight.
        e.prefetch(Some((b.clone(), gain_db(-1.0), 2)));
        e.prefetch(Some((b.clone(), gain_db(-2.0), 3)));
        assert_eq!(e.pending.as_ref(), Some(&b));
        detach_prefetch_tx(&mut e);
        let r = recv_prefetch(&e);
        e.prefetched(r);
        assert_no_more_prefetch(&e);
        assert_eq!(e.next.as_ref().map(|n| n.2), Some(gain_db(-2.0)));
        assert_eq!(e.next.as_ref().map(|n| n.3), Some(3));
        // Arrived.
        e.prefetch(Some((b.clone(), gain_db(-4.0), 4)));
        assert!(e.pending.is_none());
        assert_eq!(e.next.as_ref().map(|n| n.2), Some(gain_db(-4.0)));
        assert_eq!(e.next.as_ref().map(|n| n.3), Some(4));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn gapless_across_rates_pushes_every_frame_and_advances_on_the_mark() {
        let dir = crate::config::test_dir("engine-gapless-rates");
        let [a, b] = ["a.wav", "b.wav"].map(|n| dir.join(n));
        // 8000 frames each at different rates: 1 s and 0.5 s.
        crate::library::scanner::tests::write_wav_rate(&a, 8000, 8000);
        crate::library::scanner::tests::write_wav_rate(&b, 8000, 16000);
        let (mut e, events, mut ring) = test_engine();
        assert_eq!(e.out_rate, 48000);
        e.load(a, true, ReplayGain::default(), 1);
        // No callback ran during the load: ack its flush now, on an empty ring.
        consume(&e, &mut ring, 0);
        prefetch_now(&mut e, b.clone());
        events.try_iter().for_each(drop);

        let mut mark = None;
        let mut advanced_at = None;
        let mut ended = 0;
        // A step that does not divide the mark, so it falls inside one.
        for _ in 0..1000 {
            e.fill();
            if mark.is_none() {
                mark = e.transitions.front().map(|&(m, ..)| m);
            }
            let consumed = e.consumed();
            e.check_progress();
            for ev in events.try_iter() {
                match ev {
                    Event::Advanced { info, token } => {
                        assert_eq!(info.path, b);
                        assert_eq!(token, 2);
                        assert!(advanced_at.is_none(), "Advanced twice");
                        advanced_at = Some(consumed);
                    }
                    Event::TrackEnded { token } => {
                        assert_eq!(token, 2);
                        ended += 1;
                    }
                    _ => {}
                }
            }
            if let Some(m) = mark {
                // Fires on the first check at or past the mark, never before.
                assert_eq!(
                    advanced_at.is_some(),
                    consumed >= m,
                    "consumed {consumed}, mark {m}"
                );
            }
            if ended > 0 {
                break;
            }
            consume(&e, &mut ring, 777);
        }
        let mark = mark.expect("no gapless transition");
        let advanced_at = advanced_at.expect("no Advanced");
        assert!(advanced_at >= mark && advanced_at < mark + 777);
        assert_eq!(ended, 1);
        // Everything decoded was pushed and played, A and B resampled to 48 kHz.
        assert!((mark - 48000).abs() <= 2, "A pushed {mark} frames");
        assert!(
            (e.pushed_total - mark - 24000).abs() <= 2,
            "B pushed {} frames",
            e.pushed_total - mark
        );
        assert!(
            (e.pushed_total - 72000).abs() <= 4,
            "pushed {}",
            e.pushed_total
        );
        assert_eq!(e.consumed(), e.pushed_total);
        assert_eq!(ring.slots(), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn track_ends_once_after_the_ring_drains() {
        let dir = crate::config::test_dir("engine-track-ended");
        let path = dir.join("t.wav");
        crate::library::scanner::tests::write_wav(&path, 8000);
        let (mut e, events, mut ring) = test_engine();
        e.load(path, true, ReplayGain::default(), 1);
        // No callback ran during the load: ack its flush now, on an empty ring.
        consume(&e, &mut ring, 0);
        events.try_iter().for_each(drop);

        // Decode to the end while the ring is drained in steps.
        loop {
            e.fill();
            e.check_progress();
            if e.eof && e.buf.is_empty() {
                break;
            }
            consume(&e, &mut ring, 4096);
        }
        assert!(
            ring.slots() > 2,
            "ring drained already, the test proves nothing"
        );
        // Decoding is done but the ring still plays: not ended yet. Leave one frame.
        while ring.slots() > 2 {
            e.check_progress();
            assert!(
                !events
                    .try_iter()
                    .any(|ev| matches!(ev, Event::TrackEnded { .. }))
            );
            let step = (ring.slots() / 2 - 1).min(1000);
            consume(&e, &mut ring, step);
        }
        // One frame left: still playing.
        e.check_progress();
        assert!(
            !events
                .try_iter()
                .any(|ev| matches!(ev, Event::TrackEnded { .. }))
        );
        assert_eq!(consume(&e, &mut ring, 1000), 1);
        for _ in 0..3 {
            e.fill();
            e.check_progress();
        }
        let ended = events
            .try_iter()
            .filter(|ev| matches!(ev, Event::TrackEnded { token: 1 }))
            .count();
        assert_eq!(ended, 1);
        assert_eq!(e.state, PlayerState::Stopped);
        assert!(e.cur.is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A relative seek past the end clamps half a second short of it. An MPRIS
    /// Seek past the end never gets here: the app turns it into Next (A24).
    #[test]
    fn seek_rel_past_end_clamps_before_the_end() {
        let dir = crate::config::test_dir("engine-seek-rel");
        let path = dir.join("t.wav");
        crate::library::scanner::tests::write_wav(&path, 8000 * 4);
        let (mut e, events, _ring) = test_engine();
        e.load(path, true, ReplayGain::default(), 1);
        events.try_iter().for_each(drop);

        e.handle(Command::SeekRelMs(60_000));
        let seeked: Vec<Duration> = events
            .try_iter()
            .filter_map(|ev| match ev {
                Event::Seeked { pos: d, token } => {
                    assert_eq!(token, 1);
                    Some(d)
                }
                _ => None,
            })
            .collect();
        assert_eq!(seeked, [Duration::from_millis(3500)]);
        assert_eq!(e.position(), Duration::from_millis(3500));
        assert_eq!(e.state, PlayerState::Playing);

        // And before the start, to zero.
        e.handle(Command::SeekRelMs(-60_000));
        assert!(
            events
                .try_iter()
                .any(|ev| matches!(ev, Event::Seeked { pos: d, .. } if d.is_zero()))
        );
        assert_eq!(e.position(), Duration::ZERO);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Needs a chained Ogg of two or more streams, ideally at different rates
    /// (`cat a.ogg b.ogg > chained.ogg`):
    /// `KHZ_TEST_CHAINED_OGG=/path/chained.ogg cargo test chained_ogg -- --ignored`.
    #[test]
    #[ignore]
    fn chained_ogg_real_file() {
        let path =
            PathBuf::from(std::env::var("KHZ_TEST_CHAINED_OGG").expect("KHZ_TEST_CHAINED_OGG"));
        // The decoder runs through every stream; record (rate, frames) runs.
        let mut d = Decoder::open(&path).unwrap();
        let first = d.info.duration.expect("duration").as_secs_f64();
        let mut runs: Vec<(u32, u64)> = Vec::new();
        let mut frames = Vec::new();
        loop {
            frames.clear();
            if !d.next_frames(&mut frames).unwrap() {
                break;
            }
            let (rate, n) = (d.info.sample_rate.unwrap(), frames.len() as u64 / 2);
            match runs.last_mut() {
                Some((r, f)) if *r == rate => *f += n,
                _ => runs.push((rate, n)),
            }
        }
        let secs: f64 = runs.iter().map(|&(r, f)| f as f64 / r as f64).sum();
        println!("first stream {first:.3} s, decoded {secs:.3} s, runs {runs:?}");
        assert!(secs > first + 0.5, "stopped after the first stream");

        // The engine resamples each run to the output rate without losing frames.
        let (mut e, _events, mut ring) = test_engine();
        e.load(path, true, ReplayGain::default(), 1);
        consume(&e, &mut ring, 0);
        loop {
            e.fill();
            while ring.pop().is_ok() {}
            if e.eof && e.buf.is_empty() {
                break;
            }
        }
        let out = e.out_rate as f64;
        let expected: f64 = runs
            .iter()
            .map(|&(r, f)| (f as f64 * out / r as f64).round())
            .sum();
        let slack = 2 * runs.len() as i64;
        assert!(
            (e.pushed_total - expected as i64).abs() <= slack,
            "pushed {} frames, expected {expected}",
            e.pushed_total
        );
    }

    /// Needs a real file: `KHZ_TEST_FILE=/path/song.mp3 cargo test engine_real -- --ignored`.
    #[test]
    #[ignore]
    fn engine_real_file() {
        let path = PathBuf::from(std::env::var("KHZ_TEST_FILE").expect("KHZ_TEST_FILE"));
        let t = spawn_engine();

        t.tx.send(Command::Load {
            path: path.clone(),
            play: true,
            gain: ReplayGain::default(),
            token: 1,
        })
        .unwrap();
        let Event::Loaded { info, .. } =
            wait_for(&t.events, |e| matches!(e, Event::Loaded { .. }), 5)
        else {
            unreachable!()
        };
        let dur = info.duration.expect("duration");
        println!("loaded {info:?}");
        std::thread::sleep(Duration::from_millis(500));
        assert!(
            t.pos() > Duration::from_millis(200),
            "position does not advance: {:?}",
            t.pos()
        );

        // Accurate seek.
        let target = dur / 2;
        t.tx.send(Command::Seek(target)).unwrap();
        let Event::Seeked { pos: reached, .. } =
            wait_for(&t.events, |e| matches!(e, Event::Seeked { .. }), 5)
        else {
            unreachable!()
        };
        let diff = reached.as_secs_f64() - target.as_secs_f64();
        assert!(diff.abs() < 0.1, "seek reached {reached:?} for {target:?}");
        assert!((t.pos().as_secs_f64() - target.as_secs_f64()).abs() < 0.2);

        // Pause holds the position.
        t.tx.send(Command::Pause).unwrap();
        std::thread::sleep(Duration::from_millis(100));
        let p1 = t.pos();
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(p1, t.pos());
        t.tx.send(Command::Play).unwrap();

        // Gapless: prefetch the same file and run into the end.
        t.tx.send(Command::PrefetchNext(Some((
            path.clone(),
            ReplayGain::default(),
            2,
        ))))
        .unwrap();
        t.tx.send(Command::Seek(dur.saturating_sub(Duration::from_secs(2))))
            .unwrap();
        wait_for(&t.events, |e| matches!(e, Event::Advanced { .. }), 10);
        assert!(
            t.pos() < Duration::from_secs(2),
            "position not reset: {:?}",
            t.pos()
        );

        // Without prefetch the track ends and the engine stops.
        t.tx.send(Command::Seek(dur.saturating_sub(Duration::from_secs(1))))
            .unwrap();
        wait_for(&t.events, |e| matches!(e, Event::TrackEnded { .. }), 10);

        t.finish(true);
    }

    /// The tags of the file that plays, or of the one prefetched, are written: playback goes
    /// on, and the file opens again by its path.
    #[test]
    fn a_tag_write_does_not_stop_the_playing_or_the_next_file() {
        use crate::library::tag_write::{self, Change, TagEdit};

        let dir = crate::config::test_dir("engine-tag-write");
        let (first, path, next) = (dir.join("a.wav"), dir.join("b.wav"), dir.join("c.wav"));
        for file in [&path, &next] {
            crate::library::scanner::tests::write_wav(file, 8000 * 4);
        }
        crate::library::scanner::tests::write_wav(&first, 8000);
        // No padding holds it, so the whole file is written anew.
        let long = TagEdit {
            title: Change::Set("long ".repeat(4000)),
            ..Default::default()
        };

        for prefetched in [false, true] {
            let file = if prefetched { &next } else { &path };
            let t = spawn_engine();
            let wait = |pred: &dyn Fn(&Event) -> bool| {
                wait_for(
                    &t.events,
                    |e| {
                        assert!(
                            !matches!(e, Event::Error { .. } | Event::LoadFailed { .. }),
                            "{e:?}"
                        );
                        pred(e)
                    },
                    10,
                );
            };
            t.tx.send(Command::Load {
                path: if prefetched {
                    first.clone()
                } else {
                    path.clone()
                },
                play: true,
                gain: ReplayGain::default(),
                token: 1,
            })
            .unwrap();
            wait(&|e| matches!(e, Event::Loaded { .. }));
            if prefetched {
                t.tx.send(Command::PrefetchNext(Some((
                    next.clone(),
                    ReplayGain::default(),
                    2,
                ))))
                .unwrap();
                // Written only once the next file is open: no handle but the engine's is on it.
                let real = std::fs::canonicalize(&next).unwrap();
                wait_until(
                    || {
                        let mut open = std::fs::read_dir("/proc/self/fd").unwrap().flatten();
                        open.any(|fd| std::fs::read_link(fd.path()).is_ok_and(|p| p == real))
                    },
                    5,
                );
            } else {
                wait_until(|| t.pos() > Duration::from_millis(200), 5);
            }
            let written = tag_write::write(file, &long).unwrap();
            assert!(written.track.title.is_some_and(|t| t.len() > 10_000));
            if prefetched {
                wait(&|e| matches!(e, Event::Advanced { token: 2, .. }));
            }

            t.tx.send(Command::Seek(Duration::from_secs(1))).unwrap();
            wait(&|e| matches!(e, Event::Seeked { .. }));
            wait_until(|| t.pos() > Duration::from_millis(1500), 5);
            t.tx.send(Command::Stop).unwrap();
            wait(&|e| matches!(e, Event::StateChanged(PlayerState::Stopped)));
            t.tx.send(Command::Play).unwrap();
            wait(&|e| matches!(e, Event::StateChanged(PlayerState::Playing)));
            wait_until(|| t.pos() > Duration::from_millis(500), 5);
            wait(&|e| matches!(e, Event::TrackEnded { .. }));
            // Opens the written file again, by its path.
            t.tx.send(Command::Load {
                path: file.clone(),
                play: true,
                gain: ReplayGain::default(),
                token: 3,
            })
            .unwrap();
            wait(&|e| matches!(e, Event::Loaded { token: 3, .. }));
            wait_until(|| t.pos() > Duration::from_millis(500), 5);
            t.finish(true);
        }
    }

    /// Runs the fill / progress / consume loop until `TrackEnded`; returns all events seen.
    fn run_to_end(
        e: &mut Engine,
        events: &Receiver<Event>,
        ring: &mut rtrb::Consumer<f32>,
    ) -> Vec<Event> {
        let _guard = Watchdog::new(events.clone());
        let mut seen = Vec::new();
        for _ in 0..5000 {
            e.fill();
            e.check_progress();
            seen.extend(events.try_iter());
            if seen.iter().any(|ev| matches!(ev, Event::TrackEnded { .. })) {
                // A duplicate TrackEnded would come a pass or two later.
                for _ in 0..20 {
                    consume(e, ring, 777);
                    e.fill();
                    e.check_progress();
                    seen.extend(events.try_iter());
                }
                return seen;
            }
            consume(e, ring, 777);
        }
        panic!("no TrackEnded within the loop bound: {seen:?}");
    }

    /// `fill` can spin forever on a broken engine (an error that never sets
    /// eof, one event per round). Aborts the run with a message instead of
    /// hanging or eating memory; dropped when the test code returns.
    struct Watchdog(Arc<AtomicBool>);

    impl Watchdog {
        fn new(events: Receiver<Event>) -> Watchdog {
            let done = Arc::new(AtomicBool::new(false));
            let flag = done.clone();
            std::thread::spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(30);
                while !flag.load(Ordering::Acquire) {
                    if events.len() > 10_000 || Instant::now() > deadline {
                        // Raw stderr: the test harness would swallow `eprintln!` on abort.
                        let msg = format!(
                            "watchdog: engine loop does not return ({} events queued)\n",
                            events.len()
                        );
                        let _ = std::io::Write::write_all(&mut std::io::stderr(), msg.as_bytes());
                        std::process::abort();
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            });
            Watchdog(done)
        }
    }

    impl Drop for Watchdog {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }

    fn count_ended(evs: &[Event]) -> usize {
        evs.iter()
            .filter(|ev| matches!(ev, Event::TrackEnded { .. }))
            .count()
    }

    #[test]
    fn truncated_wav_ends_once() {
        let dir = crate::config::test_dir("engine-truncated");
        let p = dir.join("t.wav");
        crate::library::scanner::tests::write_wav(&p, 8000);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&p)
            .unwrap()
            .set_len(44 + 5001)
            .unwrap();
        let (mut e, events, mut ring) = test_engine();
        e.load(p, true, ReplayGain::default(), 1);
        consume(&e, &mut ring, 0);
        events.try_iter().for_each(drop);
        let evs = run_to_end(&mut e, &events, &mut ring);
        assert_eq!(
            evs.iter()
                .filter(|ev| matches!(ev, Event::TrackEnded { token: 1 }))
                .count(),
            1,
            "{evs:?}"
        );
        assert_eq!(count_ended(&evs), 1);
        assert_eq!(e.state, PlayerState::Stopped);
        assert_eq!(e.pushed_total, e.consumed());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn empty_and_garbage_files_fail_to_load() {
        let dir = crate::config::test_dir("engine-bad-files");
        let a = dir.join("a.wav");
        let b = dir.join("b.wav");
        std::fs::write(&a, []).unwrap();
        std::fs::write(&b, vec![0xA5u8; 4096]).unwrap();
        let (mut e, events, _ring) = test_engine();
        for p in [a, b] {
            e.load(p.clone(), true, ReplayGain::default(), 1);
            let evs: Vec<Event> = events.try_iter().collect();
            let failed: Vec<_> = evs
                .iter()
                .filter(|ev| matches!(ev, Event::LoadFailed { path, play: true, .. } if *path == p))
                .collect();
            assert_eq!(failed.len(), 1, "{evs:?}");
            assert_eq!(e.state, PlayerState::Stopped);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn read_error_emits_error_then_ends_once() {
        use crate::audio::decoder::fixtures::TestSource;
        let dir = crate::config::test_dir("engine-read-error");
        let p = dir.join("r.wav");
        crate::library::scanner::tests::write_wav(&p, 8000 * 8);
        let bytes = std::fs::read(&p).unwrap();
        let (mut e, events, mut ring) = test_engine();
        e.load(p.clone(), true, ReplayGain::default(), 1);
        e.cur.as_mut().unwrap().decoder = lent_source(
            &e.released,
            &p,
            Box::new(TestSource::new(bytes, Some(65536), false)),
        )
        .unwrap();
        consume(&e, &mut ring, 0);
        events.try_iter().for_each(drop);
        let evs = run_to_end(&mut e, &events, &mut ring);
        let err = evs.iter().position(|ev| {
            matches!(ev, Event::Error { path: Some(q), msg } if *q == p && msg == "The file cannot be read")
        });
        let end = evs
            .iter()
            .position(|ev| matches!(ev, Event::TrackEnded { .. }));
        assert!(err.is_some() && err < end, "{evs:?}");
        assert_eq!(
            evs.iter()
                .filter(|ev| matches!(ev, Event::Error { .. }))
                .count(),
            1
        );
        assert_eq!(count_ended(&evs), 1);
        assert_eq!(e.pushed_total, e.consumed());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn successor_read_error_keeps_the_resampled_tail() {
        use crate::audio::decoder::fixtures::TestSource;
        let dir = crate::config::test_dir("engine-successor-read-error");
        let [a, b] = ["a.wav", "b.wav"].map(|n| dir.join(n));
        for p in [&a, &b] {
            write_tone_wav(p, 44100, 0, 44100, 440.0);
        }
        let failing = || {
            let bytes = std::fs::read(&b).unwrap();
            Decoder::open_source(&b, Box::new(TestSource::new(bytes, Some(65536), false))).unwrap()
        };
        let mut probe = failing();
        let mut scratch = Vec::new();
        while let Ok(true) = probe.next_frames(&mut scratch) {}
        let readable = scratch.len() / 2;
        assert!(readable > 0 && readable < 44100, "{readable}");

        let (mut e, events, mut ring) = test_engine();
        e.load(a.clone(), true, ReplayGain::default(), 1);
        consume(&e, &mut ring, 0);
        prefetch_now(&mut e, b.clone());
        e.next.as_mut().unwrap().1 = Reader::spawn(failing(), &e.released);
        events.try_iter().for_each(drop);
        let evs = run_to_end(&mut e, &events, &mut ring);
        let errors = evs.iter().filter(|ev| matches!(ev, Event::Error { .. }));
        assert_eq!(errors.count(), 1, "{evs:?}");
        let want = ((44100 + readable) as f64 * 48000.0 / 44100.0).round() as i64;
        assert_eq!(e.consumed(), want);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_failed_load_names_its_cause_in_plain_words() {
        let path = crate::config::test_dir("engine-plain-load").join("empty.mp3");
        std::fs::write(&path, []).unwrap();
        let (mut e, events, _ring) = test_engine();
        e.load(path.clone(), true, ReplayGain::default(), 1);
        let msgs: Vec<String> = events
            .try_iter()
            .filter_map(|ev| match ev {
                Event::LoadFailed { msg, .. } => Some(msg),
                _ => None,
            })
            .collect();
        assert_eq!(msgs, ["The file is empty"]);
    }

    #[test]
    fn a_seek_past_the_end_of_a_file_without_a_length_says_so() {
        use crate::audio::decoder::fixtures::ffmpeg_fixture;
        let args = [
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000:duration=6",
            "-c:a",
            "libopus",
            "-f",
            "webm",
            "-live",
            "1",
        ];
        let Some(path) = ffmpeg_fixture(&args, "engine-no-length.webm") else {
            return;
        };
        let (mut e, events, mut ring) = test_engine();
        e.load(path, true, ReplayGain::default(), 1);
        assert_eq!(e.cur.as_ref().unwrap().decoder.info.duration, None);
        let errors = |events: &Receiver<Event>| -> Vec<(Option<PathBuf>, String)> {
            events
                .try_iter()
                .filter_map(|ev| match ev {
                    Event::Error { path, msg } => Some((path, msg)),
                    _ => None,
                })
                .collect()
        };
        e.handle(Command::Seek(Duration::from_secs(3)));
        consume(&e, &mut ring, 0);
        assert_eq!(errors(&events), []);
        let before = e.position();
        assert!(before >= Duration::from_millis(2900), "{before:?}");
        e.handle(Command::Seek(Duration::from_secs(30)));
        assert_eq!(
            errors(&events),
            [(None, "Cannot go there: the file ends earlier".to_string())]
        );
        assert_eq!(e.position(), before);
    }

    #[test]
    fn guard_turns_panic_into_error() {
        let e = guard(|| -> anyhow::Result<()> { panic!("boom") }).unwrap_err();
        assert!(format!("{e:#}").contains("decoder panicked: boom"), "{e:#}");
        let e = guard(|| -> anyhow::Result<()> { panic!("{}", String::from("x1")) }).unwrap_err();
        assert!(format!("{e:#}").contains("decoder panicked: x1"), "{e:#}");
        assert_eq!(guard(|| Ok(7)).unwrap(), 7);
    }

    struct PanicSource {
        cur: std::io::Cursor<Vec<u8>>,
        panic_at: u64,
    }

    impl std::io::Read for PanicSource {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.cur.position() >= self.panic_at {
                panic!("injected decoder panic");
            }
            self.cur.read(buf)
        }
    }

    impl std::io::Seek for PanicSource {
        fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
            self.cur.seek(pos)
        }
    }

    impl symphonia::core::io::MediaSource for PanicSource {
        // Not seekable: probing a seekable source jumps to the end for trailing tags and would panic in open.
        fn is_seekable(&self) -> bool {
            false
        }
        fn byte_len(&self) -> Option<u64> {
            Some(self.cur.get_ref().len() as u64)
        }
    }

    #[test]
    fn decoder_panic_becomes_error_and_engine_lives() {
        let dir = crate::config::test_dir("engine-decoder-panic");
        let p = dir.join("p.wav");
        crate::library::scanner::tests::write_wav(&p, 8000 * 30);
        let bytes = std::fs::read(&p).unwrap();
        let (mut e, events, mut ring) = test_engine();
        e.load(p.clone(), true, ReplayGain::default(), 1);
        e.cur.as_mut().unwrap().decoder = lent_source(
            &e.released,
            &p,
            Box::new(PanicSource {
                cur: std::io::Cursor::new(bytes),
                panic_at: 200_000,
            }),
        )
        .unwrap();
        consume(&e, &mut ring, 0);
        events.try_iter().for_each(drop);
        let evs = run_to_end(&mut e, &events, &mut ring);
        let errs: Vec<usize> = evs
            .iter()
            .enumerate()
            .filter(|(_, ev)| {
                matches!(ev, Event::Error { path: Some(q), msg } if *q == p && msg == "The file is damaged")
            })
            .map(|(i, _)| i)
            .collect();
        let end = evs
            .iter()
            .position(|ev| matches!(ev, Event::TrackEnded { .. }));
        assert_eq!(errs.len(), 1, "{evs:?}");
        assert!(Some(errs[0]) < end, "{evs:?}");
        assert_eq!(count_ended(&evs), 1);
        assert_eq!(e.pushed_total, e.consumed());
        let more = e.handle(Command::Load {
            path: p,
            play: false,
            gain: ReplayGain::default(),
            token: 2,
        });
        assert!(more);
        settle_load(&mut e);
        let evs: Vec<Event> = events.try_iter().collect();
        assert!(
            evs.iter()
                .any(|ev| matches!(ev, Event::Loaded { token: 2, .. })),
            "{evs:?}"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn gapless_mono_to_stereo_with_rate_change_pushes_every_frame() {
        use crate::audio::decoder::fixtures::write_wav_ch;
        let dir = crate::config::test_dir("engine-gapless-channels");
        let [a, b] = ["a.wav", "b.wav"].map(|n| dir.join(n));
        crate::library::scanner::tests::write_wav_rate(&a, 8000, 8000);
        write_wav_ch(&b, 8000, 16000, 2);
        let (mut e, events, mut ring) = test_engine();
        e.load(a, true, ReplayGain::default(), 1);
        consume(&e, &mut ring, 0);
        e.fill();
        consume(&e, &mut ring, 777);
        // Mid-track rate change: the next packet is at 8000 Hz, the resampler still at 16000.
        let out_rate = e.out_rate;
        let cur = e.cur.as_mut().unwrap();
        cur.chain.drain(&mut e.buf).unwrap();
        cur.chain = Chain::new(16000, out_rate, 1.0, SpeedMode::Varispeed).unwrap();
        assert_eq!(cur.chain.in_rate(), 16000);
        prefetch_now(&mut e, b.clone());
        events.try_iter().for_each(drop);
        // A full ring stops `fill` before it decodes: drain until the next packet is read.
        for _ in 0..1000 {
            e.fill();
            if e.cur.as_ref().unwrap().chain.in_rate() == 8000 {
                break;
            }
            consume(&e, &mut ring, 777);
        }
        assert_eq!(e.cur.as_ref().unwrap().chain.in_rate(), 8000);
        assert_eq!(
            e.cur
                .as_ref()
                .unwrap()
                .decoder
                .info
                .path
                .file_name()
                .unwrap(),
            "a.wav"
        );
        let mut evs: Vec<Event> = events.try_iter().collect();
        consume(&e, &mut ring, 777);
        evs.extend(run_to_end(&mut e, &events, &mut ring));
        let adv: Vec<_> = evs
            .iter()
            .filter_map(|ev| match ev {
                Event::Advanced { info, token } => Some((info.channels, *token)),
                _ => None,
            })
            .collect();
        assert_eq!(adv, [(Some(2), 2)], "{evs:?}");
        assert_eq!(count_ended(&evs), 1);
        assert!(
            (e.pushed_total - 72000).abs() <= 4,
            "pushed {}",
            e.pushed_total
        );
        assert_eq!(e.consumed(), e.pushed_total);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Plays like the callback but never touches `flush`: a callback that has not acked yet.
    fn play_unacked(e: &Engine, ring: &mut rtrb::Consumer<f32>, frames: usize) {
        let n = ring.slots().min(frames * 2) & !1;
        ring.read_chunk(n).unwrap().commit_all();
        e.shared.consumed.fetch_add(n as u64 / 2, Ordering::AcqRel);
    }

    #[test]
    fn late_flush_ack_ends_once_without_device_lost() {
        let dir = crate::config::test_dir("engine-late-ack");
        let p = dir.join("t.wav");
        crate::library::scanner::tests::write_wav(&p, 8000);
        let (mut e, events, mut ring) = test_engine();
        e.load(p, true, ReplayGain::default(), 1);
        consume(&e, &mut ring, 0);
        e.fill();
        consume(&e, &mut ring, 4800);
        events.try_iter().for_each(drop);

        // The flush times out: no callback acks it.
        e.handle(Command::Seek(Duration::from_millis(500)));
        assert!(e.shared.flush.load(Ordering::Acquire));
        let slots = ring.slots();
        e.fill();
        assert_eq!(ring.slots(), slots, "pushed before the ack");
        assert!(e.pushed_total <= e.consumed());

        // Old audio keeps playing until the ack.
        play_unacked(&e, &mut ring, 960);
        let t0 = Instant::now();
        e.check_stall(ms(t0, 0));
        play_unacked(&e, &mut ring, 960);
        e.check_stall(ms(t0, 2000));
        assert!(!e.shared.device_lost.load(Ordering::Acquire));

        consume(&e, &mut ring, 0);
        e.fill();
        let pos = e.position().as_secs_f64();
        assert!(
            (pos - 0.5).abs() <= 1.0 / e.out_rate as f64,
            "position {pos}"
        );
        events.try_iter().for_each(drop);

        let evs = run_to_end(&mut e, &events, &mut ring);
        assert_eq!(
            evs.iter()
                .filter(|ev| matches!(ev, Event::TrackEnded { token: 1 }))
                .count(),
            1,
            "{evs:?}"
        );
        assert_eq!(count_ended(&evs), 1);
        assert_eq!(e.pushed_total, e.consumed());
        assert!(!e.shared.device_lost.load(Ordering::Acquire));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// 4 s WAV with an unseekable decoder (a backward seek fails), acked and
    /// played for 1 s.
    fn unseekable_engine(
        name: &str,
        played: i64,
    ) -> (Engine, Receiver<Event>, rtrb::Consumer<f32>, PathBuf) {
        use crate::audio::decoder::fixtures::TestSource;
        let dir = crate::config::test_dir(name);
        let p = dir.join("t.wav");
        crate::library::scanner::tests::write_wav(&p, 8000 * 4);
        let bytes = std::fs::read(&p).unwrap();
        let (mut e, events, mut ring) = test_engine();
        e.load(p.clone(), true, ReplayGain::default(), 1);
        e.cur.as_mut().unwrap().decoder = lent_source(
            &e.released,
            &p,
            Box::new(TestSource::new(bytes, None, false)),
        )
        .unwrap();
        consume(&e, &mut ring, 0);
        for _ in 0..5000 {
            if e.consumed() >= played {
                break;
            }
            e.fill();
            consume(&e, &mut ring, 777);
        }
        assert!(
            e.consumed() >= played,
            "consumed {} of {played}",
            e.consumed()
        );
        events.try_iter().for_each(drop);
        (e, events, ring, dir)
    }

    #[test]
    fn failed_seek_flushes_nothing_and_keeps_the_clock() {
        let (mut e, events, mut ring, dir) = unseekable_engine("engine-failed-seek", 48000);
        let (slots, pushed, pos) = (ring.slots(), e.pushed_total, e.position());
        e.handle(Command::Seek(Duration::ZERO));
        let evs: Vec<Event> = events.try_iter().collect();
        assert!(
            matches!(evs.as_slice(), [Event::Error { path: None, .. }]),
            "{evs:?}"
        );
        assert!(!e.shared.flush.load(Ordering::Acquire));
        assert_eq!(ring.slots(), slots);
        assert_eq!(e.pushed_total, pushed);
        assert_eq!(e.position(), pos);

        let mut seen = Vec::new();
        let mut last = None;
        for _ in 0..5000 {
            e.fill();
            let before = e.consumed() - e.shared.track_start.load(Ordering::Acquire);
            e.check_progress();
            seen.extend(events.try_iter());
            if count_ended(&seen) > 0 {
                last = Some(before);
                // A duplicate TrackEnded would come a pass or two later.
                for _ in 0..20 {
                    consume(&e, &mut ring, 777);
                    e.fill();
                    e.check_progress();
                    seen.extend(events.try_iter());
                }
                break;
            }
            consume(&e, &mut ring, 777);
        }
        assert_eq!(count_ended(&seen), 1, "{seen:?}");
        let before = last.expect("track ended");
        assert!(
            (before - 192_000).abs() <= 4,
            "position before the end: {before}"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn seek_targets_past_the_end_are_clamped() {
        let dir = crate::config::test_dir("engine-seek-clamp");
        let path = dir.join("t.wav");
        crate::library::scanner::tests::write_wav(&path, 8000 * 4);
        let (mut e, events, _ring) = test_engine();
        let seeked = |events: &Receiver<Event>| -> Vec<Duration> {
            events
                .try_iter()
                .filter_map(|ev| match ev {
                    Event::Seeked { pos, .. } => Some(pos),
                    Event::Error { .. } => panic!("unexpected error: {ev:?}"),
                    _ => None,
                })
                .collect()
        };
        e.handle(Command::Resume {
            path: path.clone(),
            at: Duration::from_secs(3600),
            gain: ReplayGain::default(),
            token: 1,
        });
        settle_load(&mut e);
        assert_eq!(seeked(&events), [Duration::from_millis(3500)]);
        assert_eq!(e.state, PlayerState::Paused);

        e.handle(Command::Play);
        e.handle(Command::Seek(Duration::from_secs(3600)));
        assert_eq!(seeked(&events), [Duration::from_millis(3500)]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn set_output_after_failed_seek_resumes_at_decoder_position() {
        let (mut e, events, mut ring, dir) = unseekable_engine("engine-output-failed-seek", 0);
        e.fill();
        consume(&e, &mut ring, 4800);
        // The decoder stands at everything it produced, heard or lost with the old ring.
        let decoded = (e.pushed_total + ((e.buf.len() - e.buf_pos) / 2) as i64) as f64 / 48000.0;
        assert!(decoded > 0.1);
        let (new_ring, _new_rx) = rtrb::RingBuffer::new(44100 * 2 * 3 / 10);
        e.handle(Command::SetOutput {
            ring: new_ring,
            rate: 44100,
            generation: 0,
        });
        let evs: Vec<Event> = events.try_iter().collect();
        assert_eq!(
            evs.iter()
                .filter(|ev| matches!(ev, Event::Error { path: None, .. }))
                .count(),
            1,
            "{evs:?}"
        );
        let pos = e.position().as_secs_f64();
        assert!(
            (pos - decoded).abs() <= 0.001,
            "position {pos}, decoder {decoded}"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn set_output_after_failed_seek_announces_pending_successor() {
        let (mut e, events, mut ring, dir) =
            unseekable_engine("engine-output-failed-seek-gapless", 0);
        e.fill();
        consume(&e, &mut ring, 4800);
        // The unseekable decoder is a gapless successor, 2400 frames in.
        let info = e.cur.as_ref().unwrap().decoder.info.clone();
        let mark = e.pushed_total - 2400;
        e.transitions
            .push_back((mark, info.clone(), ReplayGain::default(), 2));
        let decoded = (2400 + (e.buf.len() - e.buf_pos) / 2) as f64 / 48000.0;
        let (new_ring, _new_rx) = rtrb::RingBuffer::new(44100 * 2 * 3 / 10);
        e.handle(Command::SetOutput {
            ring: new_ring,
            rate: 44100,
            generation: 0,
        });
        let evs: Vec<Event> = events.try_iter().collect();
        assert_eq!(
            evs.iter()
                .filter(|ev| matches!(ev, Event::Advanced { token: 2, .. }))
                .count(),
            1,
            "{evs:?}"
        );
        assert!(e.transitions.is_empty());
        let pos = e.position().as_secs_f64();
        assert!((pos - decoded).abs() <= 0.001, "position {pos}");
        // No stale mark fires later.
        e.shared.consumed.fetch_add(10_000, Ordering::AcqRel);
        e.check_progress();
        assert!(
            !events
                .try_iter()
                .any(|ev| matches!(ev, Event::Advanced { .. }))
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn unacked_flush_still_arms_the_stall_detector() {
        let (mut e, _events, mut ring, dir) = unseekable_engine("engine-stall-flush", 4800);
        // The seek succeeds on a seekable decoder: reload one.
        let p = dir.join("t.wav");
        e.load(p, true, ReplayGain::default(), 1);
        consume(&e, &mut ring, 0);
        e.fill();
        e.handle(Command::Seek(Duration::from_millis(500)));
        assert!(e.flush_pending && e.shared.flush.load(Ordering::Acquire));
        assert!(e.pushed_total <= e.consumed());
        let t0 = Instant::now();
        e.check_stall(ms(t0, 0));
        assert!(!e.shared.device_lost.load(Ordering::Acquire));
        e.check_stall(ms(t0, 2000));
        assert!(e.shared.device_lost.load(Ordering::Acquire));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn seek_rel_during_pending_flush_counts_from_the_last_target() {
        let dir = crate::config::test_dir("engine-seekrel-pending");
        let p = dir.join("t.wav");
        crate::library::scanner::tests::write_wav(&p, 8000 * 4);
        let (mut e, events, mut ring) = test_engine();
        e.load(p, true, ReplayGain::default(), 1);
        consume(&e, &mut ring, 0);
        e.fill();
        consume(&e, &mut ring, 4800);
        // No callback acks the flush; old audio keeps playing.
        e.handle(Command::Seek(Duration::from_secs(1)));
        assert!(e.shared.flush.load(Ordering::Acquire));
        play_unacked(&e, &mut ring, 4800);
        events.try_iter().for_each(drop);
        e.handle(Command::SeekRelMs(500));
        let seeked: Vec<Duration> = events
            .try_iter()
            .filter_map(|ev| match ev {
                Event::Seeked { pos, .. } => Some(pos),
                _ => None,
            })
            .collect();
        assert_eq!(seeked.len(), 1);
        let got = seeked[0].as_secs_f64();
        assert!((got - 1.5).abs() <= 0.005, "relative seek reached {got}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Mono float WAV: a 0.5-amplitude sine at `freq`, with `bad` samples
    /// overwriting the given frames.
    fn write_float_tone_wav(
        path: &std::path::Path,
        rate: u32,
        frames: usize,
        freq: f32,
        bad: &[(usize, f32)],
    ) {
        let mut samples: Vec<f32> = (0..frames)
            .map(|n| 0.5 * (2.0 * std::f32::consts::PI * freq * n as f32 / rate as f32).sin())
            .collect();
        for &(i, v) in bad {
            samples[i] = v;
        }
        crate::audio::decoder::fixtures::write_float_wav(path, rate, &samples);
    }

    /// Plays the loaded track to `TrackEnded`, collecting the left channel.
    fn float_wav_to_end(
        e: &mut Engine,
        events: &Receiver<Event>,
        ring: &mut rtrb::Consumer<f32>,
        min_frames: usize,
    ) -> Vec<f32> {
        let mut out = Vec::new();
        let mut ended = false;
        for _ in 0..5000 {
            e.fill();
            e.check_progress();
            for ev in events.try_iter() {
                match ev {
                    Event::TrackEnded { token } => {
                        assert_eq!(token, 1);
                        ended = true;
                    }
                    Event::Error { path, msg } => {
                        panic!("playback error for {path:?}: {msg}")
                    }
                    Event::LoadFailed { path, msg, .. } => {
                        panic!("load failed for {}: {msg}", path.display())
                    }
                    _ => {}
                }
            }
            if ended {
                break;
            }
            take_left(e, ring, 777, &mut out);
        }
        assert!(ended, "no TrackEnded");
        assert!(
            out.len() >= min_frames,
            "only {} frames, need at least {min_frames}",
            out.len()
        );
        out
    }

    #[test]
    fn nan_in_float_wav_keeps_the_engine_alive() {
        let dir = crate::config::test_dir("engine-nan-float");
        let p = dir.join("nan.wav");
        write_float_tone_wav(
            &p,
            44100,
            44100 * 2,
            440.0,
            &[(22050, f32::NAN), (22060, f32::INFINITY)],
        );
        let (mut e, events, mut ring) = test_engine();
        e.load(p, true, ReplayGain::default(), 1);
        let out = float_wav_to_end(&mut e, &events, &mut ring, 96000);
        std::fs::remove_dir_all(dir).unwrap();
        assert!(
            out.iter().all(|s| s.is_finite()),
            "non-finite sample in the ring"
        );
    }

    #[test]
    fn huge_sample_in_float_wav_stays_finite() {
        let dir = crate::config::test_dir("engine-huge-float");
        let p = dir.join("huge.wav");
        write_float_tone_wav(&p, 44100, 44100 * 2, 440.0, &[(22050, 1e20)]);
        let (mut e, events, mut ring) = test_engine();
        e.load(p, true, ReplayGain::default(), 1);
        let out = float_wav_to_end(&mut e, &events, &mut ring, 96000);
        std::fs::remove_dir_all(dir).unwrap();
        assert!(
            out.iter()
                .all(|s| s.is_finite() && (-1.0..=1.0).contains(s)),
            "out-of-range or non-finite sample in the ring"
        );
    }

    #[test]
    fn nan_in_float_wav_stays_finite_in_tempo() {
        let dir = crate::config::test_dir("engine-nan-tempo");
        let p = dir.join("nan.wav");
        write_float_tone_wav(
            &p,
            48000,
            48000 * 2,
            440.0,
            &[(22050, f32::NAN), (22060, f32::INFINITY)],
        );
        let (mut e, events, mut ring) = tempo_engine(1.5);
        e.load(p, true, ReplayGain::default(), 1);
        let out = float_wav_to_end(&mut e, &events, &mut ring, 64000);
        std::fs::remove_dir_all(dir).unwrap();
        assert!(
            out.iter().all(|s| s.is_finite()),
            "non-finite sample in Tempo output"
        );
    }

    #[test]
    fn aac_gapless_pair_has_no_gap() {
        use crate::audio::decoder::fixtures::ffmpeg_fixture;
        let args = [
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000:duration=1",
            "-c:a",
            "aac",
            "-ac",
            "2",
        ];
        let Some(a) = ffmpeg_fixture(&args, "engine-gapless-a.m4a") else {
            return;
        };
        let Some(b) = ffmpeg_fixture(&args, "engine-gapless-b.m4a") else {
            return;
        };
        let (mut e, events, mut ring) = test_engine();
        e.load(a.clone(), true, ReplayGain::default(), 1);
        // No callback ran during the load: ack its flush now, on an empty ring.
        consume(&e, &mut ring, 0);
        prefetch_now(&mut e, b.clone());
        events.try_iter().for_each(drop);

        let mut out = Vec::new();
        let mut mark = None;
        let mut ended = false;
        for _ in 0..2000 {
            e.fill();
            if mark.is_none() {
                mark = e.transitions.front().map(|&(m, ..)| m);
            }
            e.check_progress();
            ended |= events
                .try_iter()
                .any(|ev| matches!(ev, Event::TrackEnded { token: 2 }));
            if ended {
                break;
            }
            take_left(&e, &mut ring, 777, &mut out);
        }
        for p in [a, b] {
            let _ = std::fs::remove_file(p);
        }
        assert!(ended, "no TrackEnded");

        // A pushes exactly its own samples before B's mark, then B all of its own.
        let mark = mark.expect("no gapless transition");
        assert!((mark - 48000).abs() <= 2, "A pushed {mark} frames");
        assert!(
            (e.pushed_total - 96000).abs() <= 2,
            "pushed {}",
            e.pushed_total
        );
        // No silence at the seam: the sine only crosses zero for a few frames.
        let seam = mark as usize;
        let mut run = 0;
        let mut worst = 0;
        for s in &out[seam - 4800..seam + 4800] {
            if s.abs() < 0.01 {
                run += 1;
                worst = worst.max(run);
            } else {
                run = 0;
            }
        }
        assert!(worst <= 48, "silent run of {worst} frames");
    }

    /// The decoder of the last track is done while the ring still plays.
    #[test]
    fn a_seek_back_after_the_end_of_an_m4a_plays_on() {
        use crate::audio::decoder::fixtures::ffmpeg_fixture;
        let src = "sine=frequency=440:sample_rate=48000:duration=2";
        let args = ["-f", "lavfi", "-i", src, "-c:a", "aac", "-ac", "2"];
        let Some(p) = ffmpeg_fixture(&args, "engine-seek-end.m4a") else {
            return;
        };
        let (mut e, events, mut ring) = test_engine();
        e.load(p, true, ReplayGain::default(), 1);
        consume(&e, &mut ring, 0);
        for _ in 0..2000 {
            e.fill();
            if e.eof {
                break;
            }
            consume(&e, &mut ring, 777);
        }
        assert!(e.eof && ring.slots() > 0, "the end is not heard yet");
        events.try_iter().for_each(drop);
        e.handle(Command::Seek(Duration::from_secs(1)));
        consume(&e, &mut ring, 0);
        let from = e.consumed();
        let evs = run_to_end(&mut e, &events, &mut ring);
        let failed = evs.iter().any(|ev| matches!(ev, Event::Error { .. }));
        assert!(!failed, "{evs:?}");
        assert_eq!(count_ended(&evs), 1);
        let played = e.consumed() - from;
        assert!((played - 48000).abs() <= 4, "played {played}");
    }
}
