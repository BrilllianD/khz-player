mod chain;
pub mod loop_spike;
pub mod decoder;
pub mod dsp;
pub mod engine;
mod lent;
mod mp4;
pub mod output;
pub mod resample;
mod shared;
mod sink_pin;
pub mod sink_watch;
pub mod spectrum;
pub mod stretch;

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender};
use serde::{Deserialize, Serialize};

pub use decoder::TrackInfo;
pub(crate) use shared::Shared;
#[cfg(test)]
pub(crate) use shared::replay_gain_factor;
pub use shared::{RG_ALBUM, RG_OFF, RG_TRACK};
use sink_watch::{Follow, Gate};

use crate::library::ReplayGain;

/// Minimum time between attempts to reopen a lost audio output.
const REOPEN_INTERVAL: Duration = Duration::from_secs(2);

/// What happened to the output, for the app to show and apply; `AudioHandle::tick` hands
/// these out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OutputNotice {
    /// `start` opened no output.
    Unavailable(String),
    /// `start` opened the default because the configured device is missing.
    Fallback,
    /// A reopen failed; at most once per failing streak.
    Lost,
    /// A reopen succeeded. `restored`: it was not asked for, or it ends a failing streak.
    Opened {
        rate: u32,
        fallback: bool,
        restored: bool,
    },
}

/// Opens an output stream; `output::open` outside tests.
pub(crate) type Opener = Box<
    dyn FnMut(Arc<Shared>, egui::Context, Option<&str>) -> anyhow::Result<output::OutputParts>
        + Send,
>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlayerState {
    #[default]
    Stopped,
    Playing,
    Paused,
}

/// App-assigned identity of a load; the engine only stores and echoes it.
pub type LoadToken = u64;

/// Slowest playback speed.
pub const SPEED_MIN: f32 = 0.5;
/// Fastest playback speed.
pub const SPEED_MAX: f32 = 2.0;
/// Distance between playback speeds from `SPEED_MIN` to `SPEED_MAX`.
pub const SPEED_STEP: f32 = 0.05;

/// Snaps `x` to a playback speed: non-finite gives 1.0, otherwise it is
/// clamped to `[SPEED_MIN, SPEED_MAX]` and rounded to the nearest `SPEED_STEP`.
pub fn snap_speed(x: f32) -> f32 {
    if !x.is_finite() {
        return 1.0;
    }
    let x = x.clamp(SPEED_MIN, SPEED_MAX);
    (x * 20.0).round() / 20.0
}

/// Track time of `frames` output frames played at `speed`; negative frames give zero.
pub(crate) fn frames_to_time(frames: i64, rate: u32, speed: f32) -> Duration {
    Duration::from_secs_f64(frames.max(0) as f64 * speed as f64 / rate.max(1) as f64)
}

/// Output frames that play `t` of track time at `speed` (truncated, like today's casts).
pub(crate) fn time_to_frames(t: Duration, rate: u32, speed: f32) -> i64 {
    (t.as_secs_f64() * rate as f64 / speed as f64) as i64
}

/// How a non-unit speed affects pitch: varispeed resamples, so the pitch
/// follows; tempo time-stretches at the decoder rate, so the pitch stays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpeedMode {
    #[default]
    Varispeed,
    Tempo,
}

#[derive(Debug)]
pub enum Command {
    /// Silences the current track and opens `path` in the background; `Loaded`
    /// or `LoadFailed` follows unless a newer pick or `Stop` drops this one.
    /// Until then `Play`, `Pause` and seeks act on this file.
    Load {
        path: PathBuf,
        play: bool,
        gain: ReplayGain,
        token: LoadToken,
    },
    /// Loads `path` paused at `at`; restores the previous session.
    Resume {
        path: PathBuf,
        at: Duration,
        gain: ReplayGain,
        token: LoadToken,
    },
    Play,
    Pause,
    Stop,
    Seek(Duration),
    /// Relative seek in milliseconds.
    SeekRelMs(i64),
    /// Opens the next track ahead of time for gapless playback.
    PrefetchNext(Option<(PathBuf, ReplayGain, LoadToken)>),
    /// The output was reopened: feed `ring` at `rate` from now on.
    SetOutput {
        ring: rtrb::Producer<f32>,
        rate: u32,
        generation: u64,
    },
    /// Re-anchors at the heard position and plays at this speed; the engine snaps it.
    SetSpeed(f32),
    /// Plays through the time-stretcher in Tempo; re-anchors like SetSpeed when the chain changes.
    SetSpeedMode(SpeedMode),
    Shutdown,
}

#[derive(Debug, Clone)]
pub enum Event {
    /// A track was loaded explicitly and is now current.
    Loaded {
        info: TrackInfo,
        token: LoadToken,
    },
    /// Gapless transition: the prefetched track became audible. `token` is
    /// the one its `PrefetchNext` carried.
    Advanced {
        info: TrackInfo,
        token: LoadToken,
    },
    StateChanged(PlayerState),
    /// Current track finished and nothing was prefetched. `token` belongs to
    /// the track whose last frame was heard, never to a successor.
    TrackEnded {
        token: LoadToken,
    },
    /// `token` belongs to the track the seek landed in.
    Seeked {
        pos: Duration,
        token: LoadToken,
    },
    /// `Load`/`Resume` could not open the file, or got no answer in time;
    /// `play` is whether to go on with the next track: the load asked to play
    /// (a `Pause` or `Play` sent while the file was opening counts) and the
    /// file answered.
    LoadFailed {
        path: PathBuf,
        msg: String,
        play: bool,
        token: LoadToken,
    },
    Error {
        path: Option<PathBuf>,
        msg: String,
    },
}

pub struct AudioHandle {
    pub tx: Sender<Command>,
    pub events: Receiver<Event>,
    shared: Arc<Shared>,
    pub tap: Option<rtrb::Consumer<f32>>,
    /// The device last given to `start` or `switch_output`; None is the default.
    device: Option<String>,
    /// The opened stream's PulseAudio sink name; None when there is no stream.
    opened_sink: Option<String>,
    /// Not yet returned by `tick`.
    notices: VecDeque<OutputNotice>,
    /// The last reopen attempt.
    last_reopen: Option<Instant>,
    /// The output is down and that was reported; ends with the next successful open.
    failing: bool,
    retry: Duration,
    open: Opener,
    _output: Option<output::Output>,
    repaint: egui::Context,
    thread: Option<std::thread::JoinHandle<()>>,
    /// Set by `RepaintOnExit` before its repaint, or when `reopen`'s send finds
    /// the command channel closed (`send()` ignores that error);
    /// `JoinHandle::is_finished()` can lag behind both.
    exited: Arc<AtomicBool>,
}

impl AudioHandle {
    pub fn start(volume: f32, balance: f32, device: Option<&str>, repaint: egui::Context) -> Self {
        Self::start_with(Box::new(output::open), volume, balance, device, repaint)
    }

    /// `start` with the opener of the first and every later output.
    fn start_with(
        mut open: Opener,
        volume: f32,
        balance: f32,
        device: Option<&str>,
        repaint: egui::Context,
    ) -> Self {
        let shared = Arc::new(Shared::new(volume, balance));
        let opened = open(shared.clone(), repaint.clone(), device);
        let (ring, tap, out, first, sink) = match opened {
            Ok(p) => {
                shared.out_rate.store(p.rate, Ordering::Relaxed);
                let first = p.fell_back.then_some(OutputNotice::Fallback);
                (p.ring, Some(p.tap), Some(p.output), first, p.sink)
            }
            Err(e) => {
                tracing::error!("audio output unavailable: {e:#}");
                // Keep the engine alive with a ring nobody reads so commands
                // still work; flushes must not wait for a callback that never runs.
                shared.device_lost.store(true, Ordering::Release);
                let (ring, _) = rtrb::RingBuffer::new(2);
                let first = Some(OutputNotice::Unavailable(format!("{e:#}")));
                (ring, None, None, first, None)
            }
        };
        let mut handle = Self::assemble(shared, ring, tap, out, repaint);
        handle.open = open;
        handle.device = device.map(str::to_owned);
        handle.opened_sink = sink;
        handle.failing = matches!(first, Some(OutputNotice::Unavailable(_)));
        handle.notices.extend(first);
        handle
    }

    /// Starts the one engine thread and builds the handle around it.
    fn assemble(
        shared: Arc<Shared>,
        ring: rtrb::Producer<f32>,
        tap: Option<rtrb::Consumer<f32>>,
        output: Option<output::Output>,
        repaint: egui::Context,
    ) -> Self {
        let (tx, rx) = crossbeam_channel::unbounded();
        let (ev_tx, ev_rx) = crossbeam_channel::unbounded();
        let (eng_shared, eng_repaint) = (shared.clone(), repaint.clone());
        let exited = Arc::new(AtomicBool::new(false));
        let eng_exited = exited.clone();
        let thread = std::thread::Builder::new()
            .name("audio-engine".into())
            .spawn(move || {
                // Wakes the UI when the thread ends, normally or by unwinding.
                let _repaint = RepaintOnExit {
                    ctx: eng_repaint.clone(),
                    exited: eng_exited,
                };
                engine::run(rx, ev_tx, eng_shared, ring, eng_repaint)
            })
            .expect("spawn audio engine");
        Self {
            tx,
            events: ev_rx,
            shared,
            tap,
            device: None,
            opened_sink: None,
            notices: VecDeque::new(),
            last_reopen: None,
            failing: false,
            retry: REOPEN_INTERVAL,
            open: Box::new(output::open),
            _output: output,
            repaint,
            thread: Some(thread),
            exited,
        }
    }

    /// A handle with no output device, as after a failed `output::open`.
    #[cfg(test)]
    pub(crate) fn without_output(repaint: egui::Context) -> Self {
        let shared = Arc::new(Shared::new(1.0, 0.0));
        shared.device_lost.store(true, Ordering::Release);
        let (ring, _) = rtrb::RingBuffer::new(2);
        Self::assemble(shared, ring, None, None, repaint)
    }

    /// A handle with no output and no engine thread; the test owns the command receiver,
    /// sets the clock through the `Shared`, and replaces `events` if it feeds engine events.
    #[cfg(test)]
    pub(crate) fn for_test(repaint: egui::Context) -> (Self, Receiver<Command>, Arc<Shared>) {
        let shared = Arc::new(Shared::new(1.0, 0.0));
        let (tx, rx) = crossbeam_channel::unbounded();
        let (ev_tx, ev_rx) = crossbeam_channel::unbounded();
        drop(ev_tx);
        (
            Self {
                tx,
                events: ev_rx,
                shared: shared.clone(),
                tap: None,
                device: None,
                opened_sink: None,
                notices: VecDeque::new(),
                last_reopen: None,
                failing: false,
                retry: REOPEN_INTERVAL,
                open: Box::new(output::open),
                _output: None,
                repaint,
                thread: None,
                exited: Arc::new(AtomicBool::new(false)),
            },
            rx,
            shared,
        )
    }

    /// True once the engine thread has ended (shutdown or panic); commands sent after that are lost.
    /// A handle without an engine thread (tests) only stops through `exited`; production has
    /// `None` only inside `Drop`.
    pub fn engine_stopped(&self) -> bool {
        self.exited.load(Ordering::Acquire) || self.thread.as_ref().is_some_and(|t| t.is_finished())
    }

    /// Call once a frame: the next pending notice, else, while the output is lost, a reopen
    /// attempt at most every `REOPEN_INTERVAL`. The engine keeps its track and state.
    pub fn tick(&mut self) -> Option<OutputNotice> {
        self.tick_at(Instant::now())
    }

    fn tick_at(&mut self, now: Instant) -> Option<OutputNotice> {
        let lost = self.device_lost() && !self.engine_stopped();
        if lost {
            // Nothing else may repaint while paused or stopped.
            self.repaint.request_repaint_after(self.retry);
        }
        let recent = self
            .last_reopen
            .is_some_and(|t| now.duration_since(t) < self.retry);
        if let Some(n) = self.notices.pop_front() {
            // This frame's work waits: the next notice, or a reopen that is due.
            if !self.notices.is_empty() || (lost && !recent) {
                self.repaint.request_repaint();
            }
            return Some(n);
        }
        if !lost || recent {
            return None;
        }
        self.reopen(false, now)
    }

    /// Moves playback to `device`, or the default; `tick` reports the outcome.
    pub fn switch_output(&mut self, device: Option<&str>) {
        self.device = device.map(str::to_owned);
        self.reopen_asked();
    }

    /// Follows a default-sink change made in a mixer while "System default" is
    /// selected. `Follow` bounds it to one reopen per observed change; true when
    /// it reopened.
    pub fn follow_sink(
        &mut self,
        follow: &mut Follow,
        seen: Option<&str>,
        system_default: bool,
        video_owns: bool,
    ) -> bool {
        let gate = Gate {
            system_default,
            video_owns,
            reopening: self.reopening() || self.device_lost(),
        };
        if !follow.step(seen, self.opened_sink.as_deref(), gate) {
            return false;
        }
        tracing::info!("default sink changed to {seen:?}; reopening the output");
        self.reopen_asked();
        true
    }

    /// A reopen nobody lost the device for.
    fn reopen_asked(&mut self) {
        if self.engine_stopped() {
            return;
        }
        let notice = self.reopen(true, Instant::now());
        self.notices.extend(notice);
        self.repaint.request_repaint();
    }

    /// Opens the device again and hands the new ring to the engine. `manual`: asked for,
    /// not a loss.
    fn reopen(&mut self, manual: bool, now: Instant) -> Option<OutputNotice> {
        self.last_reopen = Some(now);
        match self.open_again() {
            Ok((rate, fallback)) => {
                let was_failing = std::mem::take(&mut self.failing);
                Some(OutputNotice::Opened {
                    rate,
                    fallback,
                    restored: !manual || was_failing,
                })
            }
            Err(e) => {
                tracing::debug!("reopen audio output: {e:#}");
                // The engine died during the call: the app reports that instead.
                if self.engine_stopped() || self.failing {
                    return None;
                }
                self.failing = true;
                Some(OutputNotice::Lost)
            }
        }
    }

    /// Returns the new output rate and whether the default stands in for the device.
    fn open_again(&mut self) -> anyhow::Result<(u32, bool)> {
        // Close the old stream first: a device that is still there may not
        // allow a second stream, and its callback must stop counting `consumed`
        // before the engine resyncs to the new ring.
        // A stalled stream may never close; `retire` leaks it after a timeout.
        if let Some(old) = self._output.take() {
            output::retire(old);
        }
        self.tap = None;
        self.opened_sink = None;
        // `reopening` keeps the stall watch and flush waits off the old ring
        // until `SetOutput` arrives, however long `open` takes. `device_lost`
        // is cleared before `open`, so an error of the new stream stays set.
        let generation = self.shared.reopen_gen.fetch_add(1, Ordering::AcqRel) + 1;
        self.shared.reopening.store(true, Ordering::Release);
        self.shared.device_lost.store(false, Ordering::Release);
        let device = self.device.as_deref();
        let p = match (self.open)(self.shared.clone(), self.repaint.clone(), device) {
            Ok(p) => p,
            Err(e) => {
                self.shared.device_lost.store(true, Ordering::Release);
                self.shared.reopening.store(false, Ordering::Release);
                return Err(e);
            }
        };
        self._output = Some(p.output);
        self.tap = Some(p.tap);
        self.opened_sink = p.sink;
        let sent = self.tx.send(Command::SetOutput {
            ring: p.ring,
            rate: p.rate,
            generation,
        });
        if sent.is_err() {
            // The engine thread is gone (its receiver dropped while `run`
            // unwinds, before `RepaintOnExit`): nobody will take the ring.
            self.exited.store(true, Ordering::Release);
            self.shared.reopening.store(false, Ordering::Release);
            self.shared.device_lost.store(true, Ordering::Release);
            anyhow::bail!("audio engine stopped");
        }
        Ok((p.rate, p.fell_back))
    }

    pub fn send(&self, cmd: Command) {
        let _ = self.tx.send(cmd);
    }

    pub fn position(&self) -> Duration {
        frames_to_time(
            self.shared.position_frames() as i64,
            self.shared.out_rate(),
            self.shared.speed(),
        )
    }

    /// Sends a new playback speed; the engine snaps it and re-anchors the clock.
    pub fn set_speed(&self, speed: f32) {
        self.send(Command::SetSpeed(speed));
    }

    /// Sends a new speed mode; the engine re-anchors when that changes the chain.
    pub fn set_speed_mode(&self, mode: SpeedMode) {
        self.send(Command::SetSpeedMode(mode));
    }

    /// Playback speed currently in effect.
    pub fn speed(&self) -> f32 {
        self.shared.speed()
    }

    /// Stores the output volume; the callback applies it on the next fill.
    pub fn set_volume(&self, v: f32) {
        self.shared.volume.store(v);
    }

    /// Stores the stereo balance; the callback applies it on the next fill.
    pub fn set_balance(&self, b: f32) {
        self.shared.balance.store(b);
    }

    /// Stores the sleep-timer fade multiplied into the volume target.
    pub fn set_sleep_gain(&self, g: f32) {
        self.shared.sleep_gain.store(g);
    }

    /// Hands the EQ curve to the callback.
    pub fn set_eq(&self, p: &dsp::EqParams) {
        self.shared.set_eq(p);
    }

    /// Hands the ReplayGain mode and gains to the engine.
    pub fn set_replay_gain(&self, mode: u8, preamp_db: f32, untagged_db: f32) {
        self.shared.rg_mode.store(mode, Ordering::Relaxed);
        self.shared.rg_preamp_db.store(preamp_db);
        self.shared.rg_untagged_db.store(untagged_db);
    }

    /// Output sample rate of the current stream.
    pub fn out_rate(&self) -> u32 {
        self.shared.out_rate()
    }

    /// True when the stream reported a fatal error or never opened.
    fn device_lost(&self) -> bool {
        self.shared.device_lost.load(Ordering::Acquire)
    }

    /// True while a reopen is between retiring the old stream and handing the new one to the engine.
    fn reopening(&self) -> bool {
        self.shared.reopening.load(Ordering::Acquire)
    }

    #[cfg(test)]
    pub(crate) fn set_opener(&mut self, f: Opener) {
        self.open = f;
    }

    #[cfg(test)]
    pub(crate) fn set_retry(&mut self, d: Duration) {
        self.retry = d;
    }

    /// Marks the device lost, as the stream's error callback would.
    #[cfg(test)]
    pub(crate) fn simulate_loss(&self) {
        self.shared.device_lost.store(true, Ordering::Release);
    }
}

struct RepaintOnExit {
    ctx: egui::Context,
    exited: Arc<AtomicBool>,
}

impl Drop for RepaintOnExit {
    fn drop(&mut self) {
        self.exited.store(true, Ordering::Release);
        self.ctx.request_repaint();
        // `exited` is stored before the repaint, so the next frame sees it even
        // while `JoinHandle::is_finished()` still reads false. No timed repaint
        // fallback is needed.
    }
}

/// How long dropping the handle waits for the engine thread to stop.
const ENGINE_JOIN_TIMEOUT: Duration = Duration::from_secs(1);

/// Joins `t` when it finishes within `timeout`; otherwise detaches it and returns false.
fn join_bounded(t: std::thread::JoinHandle<()>, timeout: Duration) -> bool {
    let start = std::time::Instant::now();
    while !t.is_finished() {
        if start.elapsed() >= timeout {
            return false;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let _ = t.join();
    true
}

impl Drop for AudioHandle {
    fn drop(&mut self) {
        let _ = self.tx.send(Command::Shutdown);
        if let Some(t) = self.thread.take()
            && !join_bounded(t, ENGINE_JOIN_TIMEOUT)
        {
            tracing::warn!(
                "audio engine did not stop within {ENGINE_JOIN_TIMEOUT:?}; detaching it"
            );
        }
        if let Some(old) = self._output.take() {
            output::retire(old);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    /// Makes `h` open fake outputs at 44.1 kHz after `failures` failed attempts; returns
    /// the number of attempts.
    fn script_opener(h: &mut AudioHandle, failures: usize) -> Arc<AtomicUsize> {
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = calls.clone();
        h.set_opener(Box::new(move |_, _, _| {
            if seen.fetch_add(1, Ordering::Relaxed) < failures {
                anyhow::bail!("gone");
            }
            Ok(output::test_parts(44100, None, false))
        }));
        calls
    }

    #[test]
    fn tick_retries_at_the_interval_and_reports_loss_once() {
        let (mut h, commands, _shared) = AudioHandle::for_test(egui::Context::default());
        let calls = script_opener(&mut h, 2);
        h.set_retry(Duration::from_secs(2));
        h.simulate_loss();
        let t0 = Instant::now();
        let at = |s| t0 + Duration::from_secs(s);
        let n = || calls.load(Ordering::Relaxed);

        assert_eq!(h.tick_at(t0), Some(OutputNotice::Lost));
        assert_eq!(h.tick_at(at(1)), None);
        assert_eq!(n(), 1);
        assert_eq!(h.tick_at(at(2)), None);
        assert_eq!(n(), 2);
        let opened = OutputNotice::Opened {
            rate: 44100,
            fallback: false,
            restored: true,
        };
        assert_eq!(h.tick_at(at(4)), Some(opened));
        assert!(matches!(
            commands.try_recv(),
            Ok(Command::SetOutput { rate: 44100, .. })
        ));
        assert!(commands.try_recv().is_err());
        assert_eq!(h.tick_at(at(10)), None);
        assert_eq!(n(), 3);
    }

    #[test]
    fn start_without_output_reports_unavailable_once_and_retries() {
        let calls = Arc::new(AtomicUsize::new(0));
        let seen = calls.clone();
        let open: Opener = Box::new(move |_, _, _| {
            seen.fetch_add(1, Ordering::Relaxed);
            anyhow::bail!("gone")
        });
        let mut h = AudioHandle::start_with(open, 1.0, 0.0, None, egui::Context::default());
        let t0 = Instant::now();

        assert_eq!(
            h.tick_at(t0),
            Some(OutputNotice::Unavailable("gone".into()))
        );
        // The retry goes through the same opener, and the loss is already reported.
        assert_eq!(h.tick_at(t0), None);
        assert_eq!(calls.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn start_on_the_default_device_reports_the_fallback() {
        let open: Opener = Box::new(|_, _, _| Ok(output::test_parts(44100, None, true)));
        let mut h = AudioHandle::start_with(open, 1.0, 0.0, Some("gone"), egui::Context::default());
        assert_eq!(h.tick(), Some(OutputNotice::Fallback));
        assert_eq!(h.tick(), None);
    }

    #[test]
    fn notice_that_delays_a_due_retry_repaints_at_once() {
        let ctx = egui::Context::default();
        let delays = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = delays.clone();
        ctx.set_request_repaint_callback(move |info| seen.lock().unwrap().push(info.delay));
        let (mut h, _commands, _shared) = AudioHandle::for_test(ctx);
        h.simulate_loss();
        h.notices.push_back(OutputNotice::Fallback);

        assert_eq!(h.tick(), Some(OutputNotice::Fallback));
        assert!(delays.lock().unwrap().contains(&Duration::ZERO));
    }

    #[test]
    fn manual_switch_without_loss_is_not_restored() {
        let (mut h, _commands, _shared) = AudioHandle::for_test(egui::Context::default());
        script_opener(&mut h, 0);
        h.switch_output(None);
        assert_eq!(
            h.tick(),
            Some(OutputNotice::Opened {
                rate: 44100,
                fallback: false,
                restored: false,
            })
        );
        assert_eq!(h.tick(), None);
    }

    #[test]
    fn follow_waits_while_lost() {
        let (mut h, _commands, _shared) = AudioHandle::for_test(egui::Context::default());
        let calls = script_opener(&mut h, 0);
        let mut follow = Follow::default();
        assert!(!h.follow_sink(&mut follow, Some("a"), true, false));
        h.simulate_loss();
        assert!(!h.follow_sink(&mut follow, Some("b"), true, false));
        assert_eq!(calls.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn snap_speed_clamps_rounds_and_rejects_non_finite() {
        assert_eq!(snap_speed(3.0), 2.0);
        assert_eq!(snap_speed(0.1), 0.5);
        // Below the minimum the clamp wins over rounding (C2).
        assert_eq!(snap_speed(0.37), 0.5);
        assert_eq!(snap_speed(1.27), 1.25);
        assert_eq!(snap_speed(1.0 + SPEED_STEP), 1.05);
        assert_eq!(snap_speed(1.0), 1.0);
        for x in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(snap_speed(x), 1.0);
        }
    }

    #[test]
    fn frames_and_time_round_trip() {
        assert_eq!(
            frames_to_time(48000, 48000, 1.5),
            Duration::from_millis(1500)
        );
        assert_eq!(
            time_to_frames(Duration::from_millis(1500), 48000, 1.5),
            48000
        );
        assert_eq!(frames_to_time(-5, 48000, 1.5), Duration::ZERO);
    }

    #[test]
    fn position_is_track_time_at_speed() {
        let h = AudioHandle::without_output(egui::Context::default());
        h.shared.out_rate.store(48000, Ordering::Relaxed);
        h.shared.speed.store(1.5);
        h.shared.consumed.store(48000, Ordering::Release);
        h.shared.track_start.store(0, Ordering::Release);
        let pos = h.position().as_secs_f64();
        assert!((pos - 1.5).abs() <= 1e-6, "position {pos}");
        assert_eq!(h.speed(), 1.5);
    }

    #[test]
    fn set_speed_reaches_the_engine() {
        let h = AudioHandle::without_output(egui::Context::default());
        h.set_speed(1.27);
        let start = std::time::Instant::now();
        while h.speed() != 1.25 {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "speed not applied"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn engine_stopped_after_the_thread_ends() {
        let h = AudioHandle::without_output(egui::Context::default());
        assert!(!h.engine_stopped());
        h.tx.send(Command::Shutdown).unwrap();
        let start = std::time::Instant::now();
        while !h.engine_stopped() {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "engine thread did not end"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(h.engine_stopped());
    }

    #[test]
    fn join_bounded_gives_up_on_a_hung_thread() {
        let (tx, rx) = crossbeam_channel::unbounded::<()>();
        let h = std::thread::spawn(move || {
            let _ = rx.recv();
        });
        // Frees the hung thread after the check, and ends a wrong unbounded join.
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(3));
            let _ = tx.send(());
        });
        let t0 = std::time::Instant::now();
        assert!(!join_bounded(h, Duration::from_millis(50)));
        assert!(
            t0.elapsed() < Duration::from_secs(1),
            "waited {:?}",
            t0.elapsed()
        );

        let quick = std::thread::spawn(|| {});
        assert!(join_bounded(quick, Duration::from_secs(5)));
    }

    #[test]
    fn dropping_repaint_on_exit_sets_the_flag() {
        let exited = Arc::new(AtomicBool::new(false));
        let guard = RepaintOnExit {
            ctx: egui::Context::default(),
            exited: exited.clone(),
        };
        assert!(!exited.load(Ordering::Acquire));
        drop(guard);
        assert!(exited.load(Ordering::Acquire));
    }

    #[test]
    fn setters_write_the_engine_atomics() {
        let h = AudioHandle::without_output(egui::Context::default());
        h.set_volume(0.25);
        h.set_balance(-0.5);
        h.set_sleep_gain(0.75);
        h.set_replay_gain(shared::RG_ALBUM, 3.0, -2.0);
        let eq = dsp::EqParams {
            enabled: true,
            preamp_db: 1.5,
            bands_db: [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0],
        };
        h.set_eq(&eq);

        assert_eq!(h.shared.volume.load(), 0.25);
        assert_eq!(h.shared.balance.load(), -0.5);
        assert_eq!(h.shared.sleep_gain.load(), 0.75);
        assert_eq!(h.shared.rg_mode.load(Ordering::Relaxed), shared::RG_ALBUM);
        assert_eq!(h.shared.rg_preamp_db.load(), 3.0);
        assert_eq!(h.shared.rg_untagged_db.load(), -2.0);
        assert_eq!(h.shared.eq_params(), eq);

        assert!(h.device_lost());
        assert_eq!(h.out_rate(), 48000);
        assert_eq!(h.speed(), 1.0);
    }

    #[test]
    fn engine_stopped_follows_the_flag_while_the_thread_lives() {
        let h = AudioHandle::without_output(egui::Context::default());
        assert!(!h.engine_stopped());
        h.exited.store(true, Ordering::Release);
        assert!(h.engine_stopped());
    }
}
