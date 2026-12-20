pub mod decoder;
pub mod dsp;
pub mod engine;
mod mp4;
pub mod output;
pub mod resample;
pub mod shared;
pub mod spectrum;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender};

pub use decoder::TrackInfo;
use shared::Shared;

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
    pub shared: Arc<Shared>,
    pub tap: Option<rtrb::Consumer<f32>>,
    pub init_error: Option<String>,
    /// The configured device was not found and the default is in use.
    pub device_fallback: bool,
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
        let (ring, tap, out, init_error, device_fallback) = match opened {
            Ok(p) => {
                shared.out_rate.store(p.rate, Ordering::Relaxed);
                (p.ring, Some(p.tap), Some(p.output), None, p.fell_back)
            }
            Err(e) => {
                tracing::error!("audio output unavailable: {e:#}");
                // Keep the engine alive with a ring nobody reads so commands
                // still work; flushes must not wait for a callback that never runs.
                shared.device_lost.store(true, Ordering::Release);
                let (ring, _) = rtrb::RingBuffer::new(2);
                (ring, None, None, Some(format!("{e:#}")), false)
            }
        };
        Self::assemble(shared, ring, tap, out, init_error, device_fallback, repaint)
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

    /// True once the engine thread has ended (shutdown or panic); commands sent after that are lost.
    pub fn engine_stopped(&self) -> bool {
        self.exited.load(Ordering::Acquire) || self.thread.as_ref().is_none_or(|t| t.is_finished())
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
        let rate = self.shared.out_rate().max(1) as f64;
        Duration::from_secs_f64(self.shared.position_frames() as f64 / rate)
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
    fn engine_stopped_follows_the_flag_while_the_thread_lives() {
        let h = AudioHandle::without_output(egui::Context::default());
        assert!(!h.engine_stopped());
        h.exited.store(true, Ordering::Release);
        assert!(h.engine_stopped());
    }
}
