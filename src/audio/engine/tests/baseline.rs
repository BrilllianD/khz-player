//! What a healthy file sounds like: every sample and every event of the engine, pinned
//! against values made here, so that a change of the thread that reads cannot alter them.
//!
//! Where the audio passes unchanged (48 kHz file, speed 1) the expectation is the input
//! itself; elsewhere `want` calls `Decoder` and `Chain` directly.

use super::stall::{Op, Stall, StallGuard, open_in_pieces, open_stalling, stall};
use super::*;
use crate::audio::lent::{CALLS, REOPENS};
use std::cell::Cell;

/// Makes a decoder for the engine.
type Open = fn(&Path) -> anyhow::Result<Decoder>;

const RATE: u32 = 48000;
/// Frames the ring holds.
const RING: usize = TEST_RING / 2;
/// Frames of the two tracks.
const A: usize = 96_000;
const B: usize = 48_000;
/// File rates of a predecessor and its successor.
const PAIRS: [(u32, u32); 3] = [(44100, 44100), (44100, 48000), (48000, 44100)];
/// Settings that do not pass the audio unchanged.
const SETTINGS: [(SpeedMode, f32); 4] = [
    (SpeedMode::Varispeed, 1.0),
    (SpeedMode::Varispeed, 1.5),
    (SpeedMode::Tempo, 0.75),
    (SpeedMode::Tempo, 1.5),
];

const SEC: Duration = Duration::from_secs(1);
const HALF: Duration = Duration::from_millis(500);

/// A step of an xorshift generator; `x` must not be zero.
pub(super) fn xorshift(x: &mut u64) -> u64 {
    *x ^= *x << 13;
    *x ^= *x >> 7;
    *x ^= *x << 17;
    *x
}

/// Stereo noise at half scale: a lost or moved frame shows and nothing clips.
pub(super) fn noise(seed: u64, frames: usize) -> Vec<i16> {
    let mut x = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    (0..frames * 2)
        .map(|_| (xorshift(&mut x) >> 48) as i16 / 2)
        .collect()
}

/// Writes interleaved stereo samples as a 16-bit WAV.
pub(super) fn write_pcm(path: &Path, rate: u32, samples: &[i16]) {
    let frames = (samples.len() / 2) as u32;
    crate::audio::decoder::fixtures::write_wav_ch(path, frames, rate, 2);
    let mut bytes = std::fs::read(path).unwrap();
    bytes.truncate(44);
    bytes.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
    std::fs::write(path, bytes).unwrap();
}

/// The two tracks of `dir` at the rates of `pair`.
fn tracks(dir: &Path, pair: (u32, u32)) -> [PathBuf; 2] {
    let a = dir.join(format!("a{}.wav", pair.0));
    let b = dir.join(format!("b{}.wav", pair.1));
    write_pcm(&a, pair.0, &noise(1, A));
    write_pcm(&b, pair.1, &noise(2, B));
    [a, b]
}

/// The samples a 16-bit track decodes to.
pub(super) fn input(seed: u64, frames: usize) -> Vec<f32> {
    noise(seed, frames)
        .iter()
        .map(|&s| f32::from(s) / 32768.0)
        .collect()
}

struct Want {
    samples: Vec<f32>,
    /// Output frame at which each track after the first takes over.
    marks: Vec<usize>,
}

impl Want {
    fn frames(&self) -> usize {
        self.samples.len() / 2
    }
}

/// The reference: `tracks`, each from its start position, decoded and processed in the
/// engine's order of calls. `change` is a tempo change in place, made before the first
/// packet read once more than that many frames were made.
fn want(
    mode: SpeedMode,
    speed: f32,
    tracks: &[(&Path, Duration)],
    mut change: Option<(usize, f32)>,
) -> Want {
    let new_chain = |rate, speed| Chain::new(rate, RATE, speed, mode).unwrap();
    let mut speed = speed;
    let mut samples = Vec::new();
    let mut marks = Vec::new();
    let mut scratch = Vec::new();
    let mut held: Option<Chain> = None;
    for (i, &(path, at)) in tracks.iter().enumerate() {
        let mut d = Decoder::open(path).unwrap();
        if !at.is_zero() {
            d.seek(at).unwrap();
        }
        let rate = d.info.sample_rate.unwrap();
        let mut chain = match held.take() {
            Some(mut c) if c.can_carry(rate) => {
                let mark = (samples.len() / 2) as i64 + c.carry();
                marks.push(mark as usize);
                c
            }
            old => {
                if let Some(mut c) = old.filter(Chain::held) {
                    c.drain(&mut samples).unwrap();
                }
                if i > 0 {
                    marks.push(samples.len() / 2);
                }
                new_chain(rate, speed)
            }
        };
        loop {
            if let Some((after, to)) = change
                && samples.len() / 2 > after
            {
                assert!(chain.change_speed(to).is_some(), "no change in place");
                speed = to;
                change = None;
            }
            scratch.clear();
            if !d.next_frames(&mut scratch).unwrap() {
                break;
            }
            if d.info.sample_rate.unwrap() != chain.in_rate() {
                chain.drain(&mut samples).unwrap();
                chain = new_chain(d.info.sample_rate.unwrap(), speed);
            }
            chain.process(&mut scratch, 1.0, &mut samples).unwrap();
        }
        chain.finish();
        held = Some(chain);
    }
    if let Some(mut c) = held.filter(Chain::held) {
        c.drain(&mut samples).unwrap();
    }
    assert!(change.is_none(), "the change was never reached");
    Want { samples, marks }
}

/// How many frames `play` takes at a time.
#[derive(Clone, Copy, Debug)]
enum Steps {
    Fixed,
    /// 1 to 2,000 frames, from this seed.
    Random(u64),
}

/// When the answers to the calls of a rig come.
#[derive(Clone, Copy)]
enum Late {
    /// As the file thread gets to them.
    AsItComes,
    /// Every one late, or every one in time.
    Always(bool),
    /// Each late or in time, drawn from this seed.
    Drawn(u64),
}

thread_local! {
    /// What the rigs of this test do.
    static LATE: Cell<Late> = const { Cell::new(Late::AsItComes) };
}

/// Runs `case` again with late answers, from two seeds: answers must come both in time
/// and late.
#[track_caller]
fn with_late_answers(case: fn(Open, &Path), dir: &Path) {
    for seed in [1, 2] {
        LATE.set(Late::Drawn(seed));
        CALLS.set((0, 0));
        case(open_in_pieces, dir);
        let (calls, late) = CALLS.get();
        assert!(0 < late && late < calls, "{late} late of {calls} calls");
    }
    LATE.set(Late::AsItComes);
}

/// An engine driven by hand. It takes frames, sends commands and notes events only once
/// the engine has settled, so nothing depends on which thread reads the file.
struct Rig {
    e: Engine,
    events: Receiver<Event>,
    ring: rtrb::Consumer<f32>,
    /// Makes every decoder.
    open: Open,
    heard: Vec<f32>,
    /// (frames heard, event)
    log: Vec<(usize, String)>,
    /// Frames heard at the last load, seek or join, and the clock there; `None` once the
    /// clock is only corrected at the next mark.
    clock: Option<(usize, i64)>,
    steps: Steps,
    /// A read that is held on purpose: `settle` does not wait for its answer.
    held: Option<Stall>,
    late: Late,
    /// The switch of every file this rig opens, unless answers come as they come.
    gate: Stall,
    guards: Vec<StallGuard>,
}

impl Rig {
    /// Loads `a` to play.
    fn new(open: Open, mode: SpeedMode, speed: f32, a: &Path) -> Rig {
        let late = LATE.get();
        let gate = Stall::default();
        let guards = match late {
            Late::AsItComes => Vec::new(),
            _ => vec![gate.also(a)],
        };
        let (mut e, events, ring) = test_engine();
        e.reopen = open;
        e.handle(Command::SetSpeedMode(mode));
        e.handle(Command::SetSpeed(speed));
        e.load(a.to_path_buf(), true, ReplayGain::default(), 1);
        e.cur.as_mut().expect("loaded").decoder = Reader::spawn(open(a).unwrap(), &e.released);
        let mut rig = Rig {
            e,
            events,
            ring,
            open,
            heard: Vec::new(),
            log: Vec::new(),
            clock: Some((0, 0)),
            steps: Steps::Fixed,
            held: None,
            late,
            gate,
            guards,
        };
        rig.settle();
        rig.note();
        rig
    }

    fn frames(&self) -> usize {
        self.heard.len() / 2
    }

    /// Runs `f`, which may send a call to a file, with the answer late or in time as
    /// `late` says. A late one comes from a source that is held until `f` has returned,
    /// so that the load of the machine decides nothing. `f` must not open a file on this
    /// thread.
    fn choose(&mut self, f: impl FnOnce(&mut Engine)) {
        let late = match &mut self.late {
            Late::AsItComes => return f(&mut self.e),
            Late::Always(late) => *late,
            Late::Drawn(seed) => xorshift(seed) & 1 == 0,
        };
        if late {
            self.gate.cut(Op::Read);
            self.e.call_wait = Duration::ZERO;
        } else {
            self.e.call_wait = Duration::from_secs(10);
        }
        f(&mut self.e);
        self.gate.mend();
    }

    /// The only place that waits for data or an answer.
    fn settle(&mut self) {
        let start = Instant::now();
        loop {
            // As the callback acknowledges a flush.
            callback(&self.e.shared, &mut self.ring, 0);
            while self.e.pending.is_some() {
                let (generation, path, result) = recv_prefetch(&self.e);
                if !matches!(self.late, Late::AsItComes) {
                    self.guards.push(self.gate.also(&path));
                }
                let result = result
                    .and_then(|_| (self.open)(&path))
                    .map(|d| Reader::spawn(d, &self.e.released));
                self.e.prefetched((generation, path, result));
            }
            if self.e.state != PlayerState::Playing {
                return;
            }
            if self.e.waiting() {
                if self.held.as_ref().is_some_and(|s| s.stuck()) {
                    return;
                }
                let a = self.e.answers().recv_timeout(Duration::from_secs(10));
                self.e.answered(a.ok());
            }
            self.choose(Engine::fill);
            // A late seek flushes here, after the flush was acknowledged above.
            let flushing = self.e.shared.flush.load(Ordering::Acquire);
            if !flushing && (self.e.ring.slots() < 2 || self.e.drained()) {
                return;
            }
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "the engine did not settle"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Notes the events sent so far and checks the clock.
    fn note(&mut self) {
        let at = self.frames();
        let name = |p: &Path| p.file_name().unwrap().to_string_lossy().into_owned();
        for event in self.events.try_iter() {
            let text = match event {
                Event::Loaded { info, token } => {
                    self.clock = self.clock.map(|_| (at, 0));
                    format!("Loaded {} {token}", name(&info.path))
                }
                Event::Advanced { info, token } => {
                    self.clock = self.clock.map(|_| (at, 0));
                    format!("Advanced {} {token}", name(&info.path))
                }
                Event::Seeked { pos, token } => {
                    let frames = time_to_frames(pos, RATE, self.e.speed);
                    self.clock = self.clock.map(|_| (at, frames));
                    format!("Seeked {pos:?} {token}")
                }
                Event::StateChanged(s) => format!("StateChanged {s:?}"),
                Event::TrackEnded { token } => format!("TrackEnded {token}"),
                other => format!("{other:?}"),
            };
            self.log.push((at, text));
        }
        if let Some((from, pos)) = self.clock
            && self.e.state == PlayerState::Playing
        {
            assert_eq!(
                self.e.shared.position_frames() as i64,
                pos + (at - from) as i64,
                "clock at frame {at}"
            );
        }
    }

    /// Takes up to `n` frames, as one callback does.
    fn take(&mut self, n: usize) -> usize {
        let heard = callback(&self.e.shared, &mut self.ring, n);
        self.heard.extend_from_slice(&heard);
        heard.len() / 2
    }

    /// Plays until `end` frames were heard, or until the track ends.
    fn play(&mut self, end: usize) {
        let mut idle = 0;
        loop {
            self.settle();
            self.e.check_progress();
            self.note();
            let at = self.frames();
            if at >= end || self.log.iter().any(|(_, l)| l.starts_with("TrackEnded")) {
                return;
            }
            let step = match &mut self.steps {
                Steps::Fixed => 777,
                Steps::Random(seed) => 1 + (xorshift(seed) % 2000) as usize,
            };
            // Never past a mark, so that its event is noted exactly there.
            let n = self
                .e
                .transitions
                .iter()
                .map(|t| t.0)
                .chain(self.e.speed_marks.iter().map(|m| m.mark))
                .filter(|&mark| mark > at as i64)
                .fold(step.min(end - at), |n, mark| n.min(mark as usize - at));
            idle = if self.take(n) == 0 { idle + 1 } else { 0 };
            assert!(idle < 3, "nothing to hear at frame {at}");
        }
    }

    fn send(&mut self, c: Command) {
        self.choose(|e| assert!(e.handle(c)));
    }

    /// Prefetches `b` under token 2.
    fn next(&mut self, b: &Path) {
        self.send(Command::PrefetchNext(Some((
            b.to_path_buf(),
            ReplayGain::default(),
            2,
        ))));
    }

    /// Compares every sample put out, their number and the log.
    #[track_caller]
    fn check(&self, case: &str, samples: &[f32], log: &[(usize, String)]) {
        if let Some(i) = self
            .heard
            .iter()
            .zip(samples)
            .position(|(a, b)| a.to_bits() != b.to_bits())
        {
            panic!(
                "{case}: frame {} channel {}: {} instead of {}",
                i / 2,
                i % 2,
                self.heard[i],
                samples[i]
            );
        }
        assert_eq!(self.frames(), samples.len() / 2, "{case}: frames");
        assert_eq!(self.log, log, "{case}");
    }
}

/// The log of a track loaded to play.
fn loaded(a: &Path) -> Vec<(usize, String)> {
    let name = a.file_name().unwrap().to_string_lossy();
    vec![
        (0, format!("Loaded {name} 1")),
        (0, "StateChanged Playing".into()),
    ]
}

fn seeked(at: usize, pos: Duration) -> (usize, String) {
    (at, format!("Seeked {pos:?} 1"))
}

fn advanced(at: usize, b: &Path) -> (usize, String) {
    let name = b.file_name().unwrap().to_string_lossy();
    (at, format!("Advanced {name} 2"))
}

fn ended(at: usize, token: LoadToken) -> [(usize, String); 2] {
    [
        (at, "StateChanged Stopped".into()),
        (at, format!("TrackEnded {token}")),
    ]
}

/// Interleaved frames `range` of `samples`.
fn frames(samples: &[f32], range: std::ops::Range<usize>) -> &[f32] {
    &samples[range.start * 2..range.end * 2]
}

fn case_one_track(open: Open, dir: &Path) {
    let [a, _] = tracks(dir, (RATE, RATE));
    let mut rig = Rig::new(open, SpeedMode::Varispeed, 1.0, &a);
    rig.play(usize::MAX);
    let mut log = loaded(&a);
    log.extend(ended(A, 1));
    rig.check("one track", &input(1, A), &log);
}

fn case_seek(open: Open, dir: &Path) {
    let [a, _] = tracks(dir, (RATE, RATE));
    let src = input(1, A);
    let samples = [frames(&src, 0..10_000), frames(&src, RATE as usize..A)].concat();
    let mut log = loaded(&a);
    log.push(seeked(10_000, SEC));
    log.extend(ended(10_000 + A - RATE as usize, 1));
    for steps in [Steps::Fixed, Steps::Random(7)] {
        let mut rig = Rig::new(open, SpeedMode::Varispeed, 1.0, &a);
        rig.steps = steps;
        rig.play(10_000);
        rig.send(Command::Seek(SEC));
        rig.play(usize::MAX);
        rig.check(&format!("seek, {steps:?}"), &samples, &log);
    }
}

/// The second of two seeks with nothing played between them counts.
fn case_two_seeks(open: Open, dir: &Path) {
    let [a, _] = tracks(dir, (RATE, RATE));
    let src = input(1, A);
    let mut rig = Rig::new(open, SpeedMode::Varispeed, 1.0, &a);
    rig.play(10_000);
    rig.send(Command::Seek(HALF));
    rig.send(Command::Seek(SEC));
    rig.play(usize::MAX);
    let samples = [frames(&src, 0..10_000), frames(&src, RATE as usize..A)].concat();
    let mut log = loaded(&a);
    log.extend([seeked(10_000, HALF), seeked(10_000, SEC)]);
    log.extend(ended(10_000 + A - RATE as usize, 1));
    rig.check("two seeks", &samples, &log);
}

fn case_pause(open: Open, dir: &Path) {
    let [a, _] = tracks(dir, (RATE, RATE));
    let mut rig = Rig::new(open, SpeedMode::Varispeed, 1.0, &a);
    rig.play(10_000);
    rig.send(Command::Pause);
    rig.settle();
    rig.note();
    rig.send(Command::Play);
    rig.play(usize::MAX);
    let mut log = loaded(&a);
    log.push((10_000, "StateChanged Paused".into()));
    log.push((10_000, "StateChanged Playing".into()));
    log.extend(ended(A, 1));
    rig.check("pause", &input(1, A), &log);
}

fn case_join(open: Open, dir: &Path) {
    let [a, b] = tracks(dir, (RATE, RATE));
    let samples = [input(1, A), input(2, B)].concat();
    let mut log = loaded(&a);
    log.push(advanced(A, &b));
    log.extend(ended(A + B, 2));
    for steps in [Steps::Fixed, Steps::Random(11)] {
        let mut rig = Rig::new(open, SpeedMode::Varispeed, 1.0, &a);
        rig.steps = steps;
        rig.next(&b);
        rig.play(usize::MAX);
        rig.check(&format!("join, {steps:?}"), &samples, &log);
    }
}

fn case_seek_in_join(open: Open, dir: &Path) {
    let [a, b] = tracks(dir, (RATE, RATE));
    let (src_a, src_b) = (input(1, A), input(2, B));
    let mut rig = Rig::new(open, SpeedMode::Varispeed, 1.0, &a);
    rig.next(&b);
    rig.play(90_000);
    assert!(!rig.e.transitions.is_empty(), "not inside the join");
    rig.send(Command::Seek(HALF));
    rig.play(usize::MAX);
    let from = RATE as usize / 2;
    let samples = [frames(&src_a, 0..90_000), frames(&src_a, from..A), &src_b].concat();
    let mark = 90_000 + A - from;
    let mut log = loaded(&a);
    log.push(seeked(90_000, HALF));
    log.push(advanced(mark, &b));
    log.extend(ended(mark + B, 2));
    rig.check("seek in join", &samples, &log);
}

fn case_revoke(open: Open, dir: &Path) {
    let [a, b] = tracks(dir, (RATE, RATE));
    let mut rig = Rig::new(open, SpeedMode::Varispeed, 1.0, &a);
    rig.next(&b);
    rig.play(90_000);
    assert!(!rig.e.transitions.is_empty(), "not inside the join");
    rig.send(Command::PrefetchNext(None));
    rig.play(usize::MAX);
    let mut log = loaded(&a);
    log.extend(ended(A, 1));
    rig.check("revoke", &input(1, A), &log);
}

/// A revoke after the callback has taken frames of the successor: it stays.
fn case_late_revoke(open: Open, dir: &Path) {
    let [a, b] = tracks(dir, (RATE, RATE));
    let mut rig = Rig::new(open, SpeedMode::Varispeed, 1.0, &a);
    rig.next(&b);
    rig.play(A - 100);
    // Straight from the ring: the engine does not see the mark pass.
    assert_eq!(rig.take(777), 777);
    rig.clock = None;
    rig.send(Command::PrefetchNext(None));
    rig.play(usize::MAX);
    let mut log = loaded(&a);
    log.push(advanced(A - 100 + 777, &b));
    log.extend(ended(A + B, 2));
    rig.check("late revoke", &[input(1, A), input(2, B)].concat(), &log);
}

/// A name, the maker of decoders, the setting, the two tracks, the reference of their
/// join and a rig that has the second one prefetched.
type Case = fn(&str, Open, (SpeedMode, f32), [&Path; 2], &Want, Rig);

/// Runs `case` for every setting and pair of rates that does not pass the audio unchanged.
fn resampled(open: Open, dir: &Path, case: Case) {
    for pair in PAIRS {
        let [a, b] = tracks(dir, pair);
        for (mode, speed) in SETTINGS {
            let name = format!("{mode:?} {speed}, {pair:?}");
            let join = want(
                mode,
                speed,
                &[(&a, Duration::ZERO), (&b, Duration::ZERO)],
                None,
            );
            let mut rig = Rig::new(open, mode, speed, &a);
            rig.next(&b);
            case(&name, open, (mode, speed), [&a, &b], &join, rig);
        }
    }
}

fn case_resampled_join(open: Open, dir: &Path) {
    resampled(open, dir, |name, _, _, [a, b], join, mut rig| {
        rig.play(usize::MAX);
        let mut log = loaded(a);
        log.push(advanced(join.marks[0], b));
        log.extend(ended(join.frames(), 2));
        rig.check(name, &join.samples, &log);
    });
}

/// A seek to `pos` once `at` frames of the join were heard.
fn seek_resampled(
    name: &str,
    (mode, speed): (SpeedMode, f32),
    [a, b]: [&Path; 2],
    join: &Want,
    mut rig: Rig,
    at: usize,
    pos: Duration,
) {
    rig.play(at);
    rig.send(Command::Seek(pos));
    rig.play(usize::MAX);
    let rest = want(mode, speed, &[(a, pos), (b, Duration::ZERO)], None);
    let samples = [frames(&join.samples, 0..at), &rest.samples].concat();
    let mut log = loaded(a);
    log.push(seeked(at, pos));
    log.push(advanced(at + rest.marks[0], b));
    log.extend(ended(at + rest.frames(), 2));
    rig.check(name, &samples, &log);
}

fn case_resampled_seek(open: Open, dir: &Path) {
    resampled(open, dir, |name, _, setting, paths, join, rig| {
        seek_resampled(name, setting, paths, join, rig, 10_000, SEC);
    });
}

fn case_resampled_seek_in_join(open: Open, dir: &Path) {
    resampled(open, dir, |name, _, setting, paths, join, mut rig| {
        let at = join.marks[0] - 4000;
        rig.play(at);
        assert!(!rig.e.transitions.is_empty(), "{name}: not inside the join");
        seek_resampled(name, setting, paths, join, rig, at, HALF);
    });
}

fn case_resampled_revoke(open: Open, dir: &Path) {
    resampled(
        open,
        dir,
        |name, open, (mode, speed), [a, b], join, mut rig| {
            let mark = join.marks[0];
            let mut log = loaded(a);
            log.extend(ended(mark, 1));
            // As the engine asks at the end of A: only a finished chain can be carried.
            let [rate_a, rate_b] =
                [a, b].map(|p| Decoder::open(p).unwrap().info.sample_rate.unwrap());
            let mut chain = Chain::new(rate_a, RATE, speed, mode).unwrap();
            chain.finish();
            let carried = chain.can_carry(rate_b);
            // Well inside the join, the ring holding all of A.
            rig.play(mark - 1000);
            rig.send(Command::PrefetchNext(None));
            rig.play(usize::MAX);
            rig.check(name, frames(&join.samples, 0..mark), &log);
            // With the last frame of A not yet in the ring: a carried chain has switched
            // to B by then, and that frame waits in `buf`.
            let mut rig = Rig::new(open, mode, speed, a);
            rig.next(b);
            rig.play(mark - RING - 1);
            if carried {
                assert!(
                    !rig.e.transitions.is_empty(),
                    "{name}, early: not inside the join"
                );
            }
            rig.send(Command::PrefetchNext(None));
            rig.play(usize::MAX);
            rig.check(
                &format!("{name}, early"),
                frames(&join.samples, 0..mark),
                &log,
            );
        },
    );
}

fn case_tempo_change(open: Open, dir: &Path) {
    let [a, _] = tracks(dir, (44100, 44100));
    let mut rig = Rig::new(open, SpeedMode::Tempo, 1.5, &a);
    rig.play(9_000);
    rig.clock = None;
    rig.send(Command::SetSpeed(1.25));
    rig.play(usize::MAX);
    let w = want(
        SpeedMode::Tempo,
        1.5,
        &[(&a, Duration::ZERO)],
        Some((9_000 + RING, 1.25)),
    );
    let mut log = loaded(&a);
    log.extend(ended(w.frames(), 1));
    rig.check("tempo change", &w.samples, &log);
}

/// In Varispeed a change of speed restarts from the position heard.
fn case_varispeed_change(open: Open, dir: &Path) {
    let [a, _] = tracks(dir, (44100, 44100));
    let mut rig = Rig::new(open, SpeedMode::Varispeed, 1.5, &a);
    rig.play(9_600);
    rig.send(Command::SetSpeed(1.25));
    rig.play(usize::MAX);
    // 9,600 frames at 1.5 and 48 kHz.
    let pos = Duration::from_millis(300);
    let before = want(SpeedMode::Varispeed, 1.5, &[(&a, Duration::ZERO)], None);
    let after = want(SpeedMode::Varispeed, 1.25, &[(&a, pos)], None);
    let samples = [frames(&before.samples, 0..9_600), &after.samples].concat();
    let mut log = loaded(&a);
    log.push(seeked(9_600, pos));
    log.extend(ended(9_600 + after.frames(), 1));
    rig.check("varispeed change", &samples, &log);
}

/// The samples of `a` when its successor `b` is revoked with one packet of `b` read, and
/// the mark between them: a carried chain that has not put out all of `a` by then is
/// drained.
fn revoked_after_a_packet(mode: SpeedMode, speed: f32, [a, b]: [&Path; 2]) -> (Vec<f32>, usize) {
    let mut a = Decoder::open(a).unwrap();
    let mut b = Decoder::open(b).unwrap();
    let mut chain = Chain::new(a.info.sample_rate.unwrap(), RATE, speed, mode).unwrap();
    let mut samples = Vec::new();
    let mut scratch = Vec::new();
    while a.next_frames(&mut scratch).unwrap() {
        chain.process(&mut scratch, 1.0, &mut samples).unwrap();
        scratch.clear();
    }
    chain.finish();
    let mark = if chain.can_carry(b.info.sample_rate.unwrap()) {
        let mark = (samples.len() / 2) as i64 + chain.carry();
        assert!(b.next_frames(&mut scratch).unwrap());
        chain.process(&mut scratch, 1.0, &mut samples).unwrap();
        if ((samples.len() / 2) as i64) < mark {
            chain.drain(&mut samples).unwrap();
        }
        mark as usize
    } else {
        chain.drain(&mut samples).unwrap();
        samples.len() / 2
    };
    samples.truncate(mark * 2);
    (samples, mark)
}

/// A revoke while the first read of the successor is out: it is held, and once the answer
/// has come the successor goes, with the one packet that was read.
#[test]
fn a_revoke_while_the_first_read_of_the_successor_is_out() {
    let dir = crate::config::test_dir("engine-base-revoke-late-read");
    let open: Open = |p| open_stalling(p).or_else(|_| Decoder::open(p));
    let settings = [(SpeedMode::Varispeed, 1.0)].into_iter().chain(SETTINGS);
    for (mode, speed) in settings {
        for pair in PAIRS {
            let name = format!("{mode:?} {speed}, {pair:?}");
            let [a, b] = tracks(&dir, pair);
            let (samples, mark) = revoked_after_a_packet(mode, speed, [&a, &b]);
            let (stall, _guard) = stall(&b);
            let mut rig = Rig::new(open, mode, speed, &a);
            rig.next(&b);
            // The successor is open and nothing of it was read.
            rig.settle();
            assert!(rig.e.next.is_some(), "{name}: no successor");
            stall.cut(Op::Read);
            rig.held = Some(stall.clone());
            rig.e.call_wait = CALL_WAIT;
            while !(rig.e.waiting() && stall.stuck()) {
                rig.play(rig.frames() + 777);
                assert!(rig.frames() < mark, "{name}: the read was never held");
            }
            assert!(!rig.e.transitions.is_empty(), "{name}: not the successor");
            rig.send(Command::PrefetchNext(None));
            assert!(!rig.e.transitions.is_empty(), "{name}: not held");
            stall.mend();
            rig.held = None;
            rig.play(usize::MAX);
            let mut log = loaded(&a);
            log.extend(ended(mark, 1));
            rig.check(&name, &samples, &log);
        }
    }
}

/// Two Vorbis links of 8 s and 1 s, at 44.1 and then 48 kHz; `None` without ffmpeg. The
/// first is long enough that the open does not read it whole, so its reads can be held.
fn chained_ogg() -> Option<PathBuf> {
    crate::audio::decoder::fixtures::chained_fixture(
        &[("libvorbis", 44100, "8"), ("libvorbis", 48000, "1")],
        "chain.ogg",
    )
}

fn case_chained(open: Open, _dir: &Path) {
    let Some(path) = chained_ogg() else {
        return;
    };
    let mut rig = Rig::new(open, SpeedMode::Varispeed, 1.0, &path);
    rig.play(usize::MAX);
    let w = want(SpeedMode::Varispeed, 1.0, &[(&path, Duration::ZERO)], None);
    let mut log = loaded(&path);
    log.extend(ended(w.frames(), 1));
    rig.check("chained", &w.samples, &log);
}

/// From the second link back into the first, which opens the file again.
fn case_chained_seek_back(open: Open, _dir: &Path) {
    let Some(path) = chained_ogg() else {
        return;
    };
    let pos = Duration::from_millis(200);
    let mut rig = Rig::new(open, SpeedMode::Varispeed, 1.0, &path);
    rig.play(396_000);
    rig.send(Command::Seek(pos));
    rig.play(usize::MAX);
    let whole = want(SpeedMode::Varispeed, 1.0, &[(&path, Duration::ZERO)], None);
    let rest = want(SpeedMode::Varispeed, 1.0, &[(&path, pos)], None);
    let samples = [frames(&whole.samples, 0..396_000), &rest.samples].concat();
    let mut log = loaded(&path);
    log.push(seeked(396_000, pos));
    log.extend(ended(396_000 + rest.frames(), 1));
    rig.check("chained seek back", &samples, &log);
}

#[test]
fn a_reference_at_speed_1_is_the_input() {
    let dir = crate::config::test_dir("engine-base-reference");
    let [a, _] = tracks(&dir, (RATE, RATE));
    let w = want(SpeedMode::Varispeed, 1.0, &[(&a, Duration::ZERO)], None);
    assert_eq!(w.samples.len(), A * 2);
    assert!(w.samples == input(1, A), "the reference altered the input");
}

#[test]
fn one_track() {
    let dir = crate::config::test_dir("engine-base-one-track");
    case_one_track(Decoder::open, &dir);
    with_late_answers(case_one_track, &dir);
}

#[test]
fn a_seek_forward() {
    let dir = crate::config::test_dir("engine-base-seek");
    case_seek(Decoder::open, &dir);
    with_late_answers(case_seek, &dir);
}

#[test]
fn the_second_of_two_seeks_counts() {
    let dir = crate::config::test_dir("engine-base-two-seeks");
    case_two_seeks(Decoder::open, &dir);
    with_late_answers(case_two_seeks, &dir);
}

#[test]
fn pause_and_resume() {
    let dir = crate::config::test_dir("engine-base-pause");
    case_pause(Decoder::open, &dir);
    with_late_answers(case_pause, &dir);
}

#[test]
fn a_join() {
    let dir = crate::config::test_dir("engine-base-join");
    case_join(Decoder::open, &dir);
    with_late_answers(case_join, &dir);
}

#[test]
fn a_seek_inside_the_join() {
    let dir = crate::config::test_dir("engine-base-seek-in-join");
    case_seek_in_join(Decoder::open, &dir);
    with_late_answers(case_seek_in_join, &dir);
    // The one reopen, in time and late.
    for late in [false, true] {
        LATE.set(Late::Always(late));
        REOPENS.set((0, 0));
        case_seek_in_join(open_in_pieces, &dir);
        assert_eq!(
            REOPENS.get(),
            (1, usize::from(late)),
            "reopens, late {late}"
        );
    }
    LATE.set(Late::AsItComes);
}

#[test]
fn a_revoke_before_the_mark() {
    let dir = crate::config::test_dir("engine-base-revoke");
    case_revoke(Decoder::open, &dir);
    with_late_answers(case_revoke, &dir);
}

#[test]
fn a_late_revoke() {
    let dir = crate::config::test_dir("engine-base-late-revoke");
    case_late_revoke(Decoder::open, &dir);
    with_late_answers(case_late_revoke, &dir);
}

#[test]
fn resampled_joins() {
    let dir = crate::config::test_dir("engine-base-resampled-join");
    case_resampled_join(Decoder::open, &dir);
    with_late_answers(case_resampled_join, &dir);
}

#[test]
fn resampled_seeks() {
    let dir = crate::config::test_dir("engine-base-resampled-seek");
    case_resampled_seek(Decoder::open, &dir);
    with_late_answers(case_resampled_seek, &dir);
}

#[test]
fn resampled_seeks_inside_the_join() {
    let dir = crate::config::test_dir("engine-base-resampled-seek-in-join");
    case_resampled_seek_in_join(Decoder::open, &dir);
    with_late_answers(case_resampled_seek_in_join, &dir);
}

#[test]
fn resampled_revokes() {
    let dir = crate::config::test_dir("engine-base-resampled-revoke");
    case_resampled_revoke(Decoder::open, &dir);
    with_late_answers(case_resampled_revoke, &dir);
}

#[test]
fn a_tempo_change_in_place() {
    let dir = crate::config::test_dir("engine-base-tempo-change");
    case_tempo_change(Decoder::open, &dir);
    with_late_answers(case_tempo_change, &dir);
}

#[test]
fn a_varispeed_change() {
    let dir = crate::config::test_dir("engine-base-varispeed-change");
    case_varispeed_change(Decoder::open, &dir);
    with_late_answers(case_varispeed_change, &dir);
}

#[test]
fn a_chained_ogg() {
    let dir = crate::config::test_dir("engine-base-chained");
    case_chained(Decoder::open, &dir);
    // Without ffmpeg there is no file, and no call to count.
    if chained_ogg().is_some() {
        with_late_answers(case_chained, &dir);
    }
}

#[test]
fn a_seek_back_over_a_link() {
    let dir = crate::config::test_dir("engine-base-chained-seek");
    case_chained_seek_back(Decoder::open, &dir);
    // Without ffmpeg there is no file, and no call to count.
    if chained_ogg().is_some() {
        with_late_answers(case_chained_seek_back, &dir);
    }
}

/// The key check of the gain: with an unchanged gain a track is its input times that gain,
/// at 1.0 the input itself, and a join has no frame too many or too few. Both files pass
/// unchanged otherwise, so every sample is compared bit for bit.
#[test]
fn gain_and_joins_are_exact() {
    use crate::audio::{RG_OFF, RG_TRACK};

    /// Frames a changed gain takes to arrive: 10 ms.
    const RAMP: usize = RATE as usize / 100;
    /// Frames heard before the mode changes.
    const CHANGE: usize = 20_000;

    let dir = crate::config::test_dir("engine-baseline-gain");
    let [a, b] = tracks(&dir, (RATE, RATE));
    let want = [input(1, A), input(2, B)].concat();
    // Mode at the start, mode from `CHANGE` on, gains of the two tracks in dB.
    let rows = [
        (RG_OFF, RG_OFF, [-6.0, -3.0]),
        (RG_TRACK, RG_TRACK, [0.0, 0.0]),
        (RG_TRACK, RG_TRACK, [0.0, -6.0]),
        (RG_TRACK, RG_TRACK, [-6.0, 0.0]),
        (RG_TRACK, RG_TRACK, [-6.0, -6.0]),
        (RG_TRACK, RG_OFF, [-6.0, -3.0]),
        (RG_OFF, RG_TRACK, [-6.0, -3.0]),
    ];
    for step in [1, 777, 2000] {
        for (start, later, db) in rows {
            let case = format!("modes {start} then {later}, {db:?} dB, {step} a callback");
            let (mut e, events, mut ring) = test_engine();
            // Every answer is waited for, so no callback finds the ring empty by chance.
            e.call_wait = Duration::from_secs(10);
            e.shared.rg_mode.store(start, Ordering::Relaxed);
            e.load(a.clone(), true, gain_db(db[0]), 1);
            callback(&e.shared, &mut ring, 0);
            prefetch_now_gain(&mut e, b.clone(), gain_db(db[1]));
            let mut heard = Vec::new();
            // Frames made when the mode changed.
            let mut changed = None;
            let mut idle = 0;
            loop {
                e.fill();
                e.check_progress();
                if events
                    .try_iter()
                    .any(|ev| matches!(ev, Event::TrackEnded { .. }))
                {
                    break;
                }
                let got = callback(&e.shared, &mut ring, step);
                idle = if got.is_empty() { idle + 1 } else { 0 };
                assert!(idle < 3, "{case}: nothing to hear");
                heard.extend(got);
                if changed.is_none() && heard.len() / 2 >= CHANGE {
                    changed = Some(e.pushed_total as usize + (e.buf.len() - e.buf_pos) / 2);
                    e.shared.rg_mode.store(later, Ordering::Relaxed);
                }
            }
            let changed = changed.expect("the track ended before the change");
            assert!(changed + RAMP <= A, "{case}: the ramp reaches the join");
            assert_eq!(heard.len() / 2, A + B, "{case}: frames");
            for (i, (got, &input)) in heard.iter().zip(&want).enumerate() {
                let frame = i / 2;
                if start != later && (changed..changed + RAMP).contains(&frame) {
                    continue;
                }
                let mode = if frame < changed { start } else { later };
                let db: f32 = db[usize::from(frame >= A)];
                let sample = if mode == RG_OFF {
                    input
                } else {
                    input * 10f32.powf(db / 20.0)
                };
                assert!(
                    got.to_bits() == sample.to_bits(),
                    "{case}: frame {frame} channel {}: {got} instead of {sample}",
                    i % 2
                );
            }
        }
    }
    std::fs::remove_dir_all(dir).unwrap();
}
