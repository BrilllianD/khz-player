pub mod decoder;
pub mod dsp;
pub mod engine;
mod mp4;
pub mod output;
pub mod resample;
mod shared;
pub mod sink_watch;
pub mod spectrum;
pub mod stretch;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender};
use serde::{Deserialize, Serialize};

pub use decoder::TrackInfo;
pub(crate) use shared::Shared;
pub use shared::{RG_ALBUM, RG_OFF, RG_TRACK};

use crate::library::ReplayGain;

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
    /// `Load`/`Resume` could not open the file; `play` is whether playback
    /// was requested.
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
    pub init_error: Option<String>,
    /// The configured device was not found and the default is in use.
    pub device_fallback: bool,
    /// The opened stream's PulseAudio sink name; None when there is no stream.
    pub opened_sink: Option<String>,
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
        let shared = Arc::new(Shared::new(volume, balance));
        let opened = output::open(shared.clone(), repaint.clone(), device);
        let (ring, tap, out, init_error, device_fallback, opened_sink) = match opened {
            Ok(p) => {
                shared.out_rate.store(p.rate, Ordering::Relaxed);
                (
                    p.ring,
                    Some(p.tap),
                    Some(p.output),
                    None,
                    p.fell_back,
                    p.sink,
                )
            }
            Err(e) => {
                tracing::error!("audio output unavailable: {e:#}");
                // Keep the engine alive with a ring nobody reads so commands
                // still work; flushes must not wait for a callback that never runs.
                shared.device_lost.store(true, Ordering::Release);
                let (ring, _) = rtrb::RingBuffer::new(2);
                (ring, None, None, Some(format!("{e:#}")), false, None)
            }
        };
        let mut handle =
            Self::assemble(shared, ring, tap, out, init_error, device_fallback, repaint);
        handle.opened_sink = opened_sink;
        handle
    }

    /// Starts the one engine thread and builds the handle around it.
    fn assemble(
        shared: Arc<Shared>,
        ring: rtrb::Producer<f32>,
        tap: Option<rtrb::Consumer<f32>>,
        output: Option<output::Output>,
        init_error: Option<String>,
        device_fallback: bool,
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
            init_error,
            device_fallback,
            opened_sink: None,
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
        Self::assemble(shared, ring, None, None, None, false, repaint)
    }

    /// A handle with no output and no engine thread; the test owns the command receiver,
    /// sets the clock through the `Shared`, and replaces `events` if it feeds engine events.
    #[cfg(test)]
    pub(crate) fn for_test(
        repaint: egui::Context,
    ) -> (Self, Receiver<Command>, Arc<Shared>) {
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
                init_error: None,
                device_fallback: false,
                opened_sink: None,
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
        self.exited.load(Ordering::Acquire)
            || self.thread.as_ref().is_some_and(|t| t.is_finished())
    }

    /// Opens `device`, or the default, again after a device loss or a failed start
    /// and hands the new ring to the engine. Returns the new output rate.
    pub fn reopen(&mut self, device: Option<&str>) -> anyhow::Result<u32> {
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
        let p = match output::open(self.shared.clone(), self.repaint.clone(), device) {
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
        self.init_error = None;
        self.device_fallback = p.fell_back;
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
        Ok(p.rate)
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
    pub fn device_lost(&self) -> bool {
        self.shared.device_lost.load(Ordering::Acquire)
    }

    /// True while `reopen` is between retiring the old stream and handing the new one to the engine.
    pub fn reopening(&self) -> bool {
        self.shared.reopening.load(Ordering::Acquire)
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
