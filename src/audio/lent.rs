//! One thread per open file. The decoder never leaves it: the engine sends jobs and waits
//! for each answer only for a bounded time, so a file that stops answering holds its own
//! thread and not the engine (yman 262).

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::{Duration, Instant};

use anyhow::anyhow;
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, bounded};

use crate::audio::decoder::{Decoder, TrackInfo};
use crate::audio::engine::guard;

const ENDED: &str = "the thread of the file ended";

enum Job {
    /// Decodes the next packet into the buffer, which comes back with the answer.
    Read(Vec<f32>),
    Seek(Duration),
}

/// What a file's thread answers. The rate and channels are those after the job: a chained
/// file changes them.
pub(super) enum Answer {
    Read {
        frames: Vec<f32>,
        more: anyhow::Result<bool>,
        rate: u32,
        channels: usize,
    },
    Sought(anyhow::Result<Duration>, u32, usize),
}

/// The kind of call that is out.
#[derive(Debug, Clone, Copy)]
pub(super) enum Call {
    Read,
}

/// A thread whose `Reader` was dropped: its path, since when, and whether it still runs.
struct Gone(PathBuf, Instant, Weak<()>);

/// The threads that were let go and may not have ended.
#[derive(Clone, Default)]
pub(super) struct Released(Arc<Mutex<Vec<Gone>>>);

impl Released {
    fn threads(&self) -> std::sync::MutexGuard<'_, Vec<Gone>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The files of the threads that have not ended `grace` after they were let go.
    pub(super) fn stuck(&self, grace: Duration) -> Vec<PathBuf> {
        let mut threads = self.threads();
        threads.retain(|g| g.2.strong_count() > 0);
        threads
            .iter()
            .filter(|g| g.1.elapsed() >= grace)
            .map(|g| g.0.clone())
            .collect()
    }
}

/// Lists the thread in `Released` when its `Reader` is dropped.
struct Tether {
    path: PathBuf,
    alive: Weak<()>,
    released: Released,
}

impl Drop for Tether {
    fn drop(&mut self) {
        let mut threads = self.released.threads();
        threads.retain(|g| g.2.strong_count() > 0);
        if self.alive.strong_count() > 0 {
            let path = std::mem::take(&mut self.path);
            threads.push(Gone(path, Instant::now(), self.alive.clone()));
        }
    }
}

/// The engine's end of a file's thread. Dropping it drops only channel ends: the thread
/// closes the file when its current call returns. An answer to a dropped `Reader` has no
/// receiver, so it cannot be taken for another file's.
pub(super) struct Reader {
    /// As of the last answer.
    pub(super) info: TrackInfo,
    jobs: Sender<Job>,
    answers: Receiver<Answer>,
    /// The call that has no answer yet, and when it went out.
    out: Option<(Call, Instant)>,
    _tether: Tether,
}

impl Reader {
    /// Decodes the next packet; `None` when no answer came within `wait`.
    pub(super) fn read(&mut self, frames: Vec<f32>, wait: Duration) -> Option<Answer> {
        // There is one decoder: a second call cannot be served before the first returns.
        debug_assert!(self.out.is_none(), "a second call");
        if self.out.is_some() {
            return None;
        }
        self.out = Some((Call::Read, Instant::now()));
        if self.jobs.send(Job::Read(frames)).is_err() {
            return Some(self.returned(None));
        }
        match self.answers.recv_timeout(wait) {
            Ok(a) => Some(self.returned(Some(a))),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => Some(self.returned(None)),
        }
    }

    /// Seeks and waits for as long as it takes.
    pub(super) fn seek(&mut self, target: Duration) -> anyhow::Result<Duration> {
        debug_assert!(self.out.is_none(), "a second call");
        if self.jobs.send(Job::Seek(target)).is_err() {
            return Err(anyhow!(ENDED));
        }
        match self.answers.recv() {
            Ok(Answer::Sought(reached, rate, channels)) => {
                (self.info.sample_rate, self.info.channels) = (rate, channels);
                reached
            }
            _ => Err(anyhow!(ENDED)),
        }
    }

    pub(super) fn out(&self) -> Option<(Call, Instant)> {
        self.out
    }

    /// Where a late answer arrives; disconnected once the thread is gone.
    pub(super) fn answers(&self) -> &Receiver<Answer> {
        &self.answers
    }

    /// Ends the call that is out with its answer; `None` means the thread is gone.
    pub(super) fn returned(&mut self, a: Option<Answer>) -> Answer {
        self.out = None;
        let a = a.unwrap_or_else(|| Answer::Read {
            frames: Vec::new(),
            more: Err(anyhow!(ENDED)),
            rate: self.info.sample_rate,
            channels: self.info.channels,
        });
        let (Answer::Read { rate, channels, .. } | Answer::Sought(_, rate, channels)) = &a;
        (self.info.sample_rate, self.info.channels) = (*rate, *channels);
        a
    }

    #[cfg(test)]
    pub(super) fn spawn(d: Decoder, released: &Released) -> Reader {
        let (reader, serve) = pair(d, released);
        std::thread::spawn(move || serve.run());
        reader
    }
}

/// The thread's end: owns the decoder.
pub(super) struct Serve {
    decoder: Decoder,
    jobs: Receiver<Job>,
    answers: Sender<Answer>,
    /// Declared after `decoder`, so that it drops later: the thread counts as running
    /// until the file is closed.
    _alive: Arc<()>,
}

impl Serve {
    /// Serves until the `Reader` is gone.
    pub(super) fn run(mut self) {
        while let Ok(job) = self.jobs.recv() {
            let d = &mut self.decoder;
            let answer = match job {
                Job::Read(mut frames) => {
                    let more = guard(|| d.next_frames(&mut frames));
                    Answer::Read {
                        frames,
                        more,
                        rate: d.info.sample_rate,
                        channels: d.info.channels,
                    }
                }
                Job::Seek(target) => {
                    let reached = guard(|| d.seek(target));
                    Answer::Sought(reached, d.info.sample_rate, d.info.channels)
                }
            };
            if self.answers.send(answer).is_err() {
                return;
            }
        }
    }
}

/// The two ends for `d`; the caller runs `Serve` on a thread of its own.
pub(super) fn pair(d: Decoder, released: &Released) -> (Reader, Serve) {
    // One call is out at a time, so neither side ever waits to send.
    let (jobs_tx, jobs_rx) = bounded(1);
    let (answers_tx, answers_rx) = bounded(1);
    let alive = Arc::new(());
    let reader = Reader {
        info: d.info.clone(),
        jobs: jobs_tx,
        answers: answers_rx,
        out: None,
        _tether: Tether {
            path: d.info.path.clone(),
            alive: Arc::downgrade(&alive),
            released: released.clone(),
        },
    };
    let serve = Serve {
        decoder: d,
        jobs: jobs_rx,
        answers: answers_tx,
        _alive: alive,
    };
    (reader, serve)
}

/// Opens `path`, hands the result to `done` and then serves the file on this thread.
pub(super) fn open_and_serve(
    path: PathBuf,
    released: &Released,
    done: impl FnOnce(PathBuf, anyhow::Result<Reader>),
) {
    match guard(|| Decoder::open(&path)) {
        Ok(d) => {
            let (reader, serve) = pair(d, released);
            done(path, Ok(reader));
            serve.run();
        }
        Err(e) => done(path, Err(e)),
    }
}
