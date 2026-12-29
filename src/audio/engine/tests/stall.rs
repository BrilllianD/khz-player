//! A source that stops answering on demand, as a file on a dead mount does (yman 262).

use super::baseline::{input, noise, write_pcm, xorshift};
use super::*;
use crate::library::scanner::tests::write_wav;
use std::collections::BTreeMap;
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::sync::{Condvar, Mutex};
use symphonia::core::io::MediaSource;

/// A kind of call on the source.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Op {
    Read,
    Seek,
    /// The source is dropped, as the file is closed.
    Close,
}

#[derive(Default)]
struct StallState {
    /// The kind of call that does not return.
    cut: Option<Op>,
    /// The kind of call that returns an error, once it returns.
    fail: Option<Op>,
    /// The guard is gone: no later cut holds anything.
    retired: bool,
    /// Calls held right now.
    held: usize,
    reads: usize,
    seeks: usize,
    opens: usize,
    /// Set for a delaying source: the generator state and the longest delay.
    delay: Option<(u64, Duration)>,
}

/// The switch of one registered file.
#[derive(Clone, Default)]
pub(super) struct Stall(Arc<(Mutex<StallState>, Condvar)>);

impl Stall {
    /// This kind of call no longer returns.
    pub(super) fn cut(&self, op: Op) {
        let mut s = self.0.0.lock().unwrap();
        if !s.retired {
            s.cut = Some(op);
        }
    }

    /// This kind of call returns an error from now on. Not for `Close`.
    pub(super) fn fail(&self, op: Op) {
        self.0.0.lock().unwrap().fail = Some(op);
    }

    pub(super) fn mend(&self) {
        self.0.0.lock().unwrap().cut = None;
        self.0.1.notify_all();
    }

    /// True while a call is held.
    pub(super) fn stuck(&self) -> bool {
        self.0.0.lock().unwrap().held > 0
    }

    /// Sleeps before a read or seek of a delaying source; true for such a source.
    fn delay(&self, op: Op) -> bool {
        let wait = {
            let mut s = self.0.0.lock().unwrap();
            let Some((x, max)) = s.delay.as_mut() else {
                return false;
            };
            if op == Op::Close {
                return true;
            }
            Duration::from_micros(xorshift(x) % (max.as_micros() as u64 + 1))
        };
        std::thread::sleep(wait);
        true
    }

    /// Every read, seek and close goes through here.
    fn pass(&self, op: Op) -> std::io::Result<()> {
        self.delay(op);
        let (state, mended) = &*self.0;
        let mut s = state.lock().unwrap();
        match op {
            Op::Read => s.reads += 1,
            Op::Seek => s.seeks += 1,
            Op::Close => {}
        }
        if s.cut == Some(op) {
            s.held += 1;
            s = mended.wait_while(s, |s| s.cut == Some(op)).unwrap();
            s.held -= 1;
        }
        if s.fail == Some(op) {
            return Err(std::io::Error::other("the source failed"));
        }
        Ok(())
    }

    /// How often the call that `during` is about reached this file.
    fn count(&self, during: During) -> usize {
        let s = self.0.0.lock().unwrap();
        match during {
            During::Fill => s.reads,
            During::Seek => s.seeks,
            During::Reopen => s.opens,
        }
    }
}

static REGISTRY: Mutex<BTreeMap<PathBuf, Stall>> = Mutex::new(BTreeMap::new());

/// Mends and unregisters on drop, so a failing test leaves no call held.
pub(super) struct StallGuard(PathBuf, Stall);

impl Drop for StallGuard {
    fn drop(&mut self) {
        // Before mending: the engine thread may still be on its way to `cut`.
        self.1.0.0.lock().unwrap().retired = true;
        self.1.mend();
        REGISTRY.lock().unwrap().remove(&self.0);
    }
}

/// Registers `path`; the guard mends on drop.
pub(super) fn stall(path: &Path) -> (Stall, StallGuard) {
    let stall = Stall::default();
    REGISTRY
        .lock()
        .unwrap()
        .insert(path.to_path_buf(), stall.clone());
    (stall.clone(), StallGuard(path.to_path_buf(), stall))
}

/// The whole file in memory, behind the switch.
struct StallSource {
    cur: Cursor<Vec<u8>>,
    stall: Stall,
}

impl Drop for StallSource {
    fn drop(&mut self) {
        let _ = self.stall.pass(Op::Close);
    }
}

impl Read for StallSource {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.stall.pass(Op::Read)?;
        // A delaying source hands out small pieces, so that more reads reach it.
        let most = match self.stall.0.0.lock().unwrap().delay {
            Some(_) => buf.len().min(4096),
            None => buf.len(),
        };
        self.cur.read(&mut buf[..most])
    }
}

impl Seek for StallSource {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.stall.pass(Op::Seek)?;
        self.cur.seek(pos)
    }
}

impl MediaSource for StallSource {
    fn is_seekable(&self) -> bool {
        true
    }
    fn byte_len(&self) -> Option<u64> {
        Some(self.cur.get_ref().len() as u64)
    }
}

/// Opens a registered `path`. Fits `Engine::reopen`.
pub(super) fn open_stalling(path: &Path) -> anyhow::Result<Decoder> {
    let stall = REGISTRY
        .lock()
        .unwrap()
        .get(path)
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("not registered: {}", path.display()))?;
    stall.0.0.lock().unwrap().opens += 1;
    let cur = Cursor::new(std::fs::read(path)?);
    Decoder::open_source(path, Box::new(StallSource { cur, stall }))
}

/// Opens `path` behind a source that sleeps 0 to `MAX_MS` ms before each read and seek,
/// drawn from `SEED`. Fits `Engine::reopen`.
pub(super) fn open_delaying<const SEED: u64, const MAX_MS: u64>(
    path: &Path,
) -> anyhow::Result<Decoder> {
    let stall = Stall::default();
    stall.0.0.lock().unwrap().delay = Some((SEED, Duration::from_millis(MAX_MS)));
    let cur = Cursor::new(std::fs::read(path)?);
    Decoder::open_chained_source(path, Box::new(StallSource { cur, stall }))
}

/// Where the engine meets the file that stops.
#[derive(Debug, Clone, Copy)]
pub(super) enum During {
    Fill,
    Seek,
    /// The reopen of the predecessor, for a seek inside the gapless window.
    Reopen,
}

/// One turn of the engine; returns the frames that sounded.
fn turn(e: &mut Engine, ring: &mut rtrb::Consumer<f32>, frames: usize) -> usize {
    if e.waiting() {
        match e.answers().try_recv() {
            Ok(a) => e.answered(Some(a)),
            Err(crossbeam_channel::TryRecvError::Disconnected) => e.answered(None),
            Err(crossbeam_channel::TryRecvError::Empty) => {}
        }
    }
    e.fill();
    e.check_progress();
    consume(e, ring, frames)
}

/// Plays `a.wav`, has `cut` hold the engine `during` a call on it, then picks `c.wav`: the
/// pick must load and sound within 3 s. Without a cut the call must reach the source.
fn pick_beside(dir: &Path, during: During, cut: Option<Op>) {
    let [a, c] = ["a.wav", "c.wav"].map(|n| dir.join(n));
    // `Reopen` takes the files of `into_gapless_window`.
    if !matches!(during, During::Reopen) {
        write_wav(&a, 8000 * 60);
    }
    write_wav(&c, 8000 * 4);
    let (stall, guard) = stall(&a);
    let (tx, rx) = crossbeam_channel::bounded(1);
    let engine = std::thread::spawn({
        let (stall, dir) = (stall.clone(), dir.to_path_buf());
        move || {
            let (mut e, events, mut ring) = test_engine();
            if matches!(during, During::Reopen) {
                into_gapless_window(&mut e, &events, &mut ring, &dir);
                e.reopen = open_stalling;
            } else {
                e.load(a.clone(), true, ReplayGain::default(), 1);
                e.cur.as_mut().unwrap().decoder =
                    Reader::spawn(open_stalling(&a).unwrap(), &e.released);
            }
            let before = stall.count(during);
            if let Some(op) = cut {
                e.call_wait = CALL_WAIT;
                stall.cut(op);
            }
            match during {
                // Up to 64 KB are still buffered, so the first turns do not read.
                During::Fill => {
                    for _ in 0..1000 {
                        turn(&mut e, &mut ring, 777);
                        if stall.count(during) > before {
                            break;
                        }
                    }
                }
                During::Seek => {
                    e.handle(Command::Seek(Duration::from_secs(40)));
                }
                During::Reopen => {
                    e.handle(Command::Seek(Duration::from_millis(500)));
                }
            }
            events.try_iter().for_each(drop);
            e.load(c, true, ReplayGain::default(), 9);
            let mut heard = 0;
            for _ in 0..1000 {
                heard += turn(&mut e, &mut ring, 777);
                if heard >= 4800 {
                    break;
                }
            }
            let loaded = events
                .try_iter()
                .any(|ev| matches!(ev, Event::Loaded { token: 9, .. }));
            tx.send((loaded, heard)).unwrap();
            before
        }
    });
    if cut.is_some() {
        let start = Instant::now();
        while !stall.stuck() {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "{during:?}: the cut held no call in 5 s"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    let got = rx.recv_timeout(Duration::from_secs(3));
    drop(guard);
    let before = engine.join().expect("engine thread");
    assert!(
        matches!(got, Ok((true, heard)) if heard >= 4800),
        "{during:?}: the pick did not load and sound: {got:?}"
    );
    assert!(
        stall.count(during) > before,
        "{during:?}: the source was not used"
    );
}

#[test]
fn a_cut_read_is_held_until_the_guard_drops() {
    let (stall, guard) = stall(Path::new("engine-stall-switch"));
    let mut source = StallSource {
        cur: Cursor::new(vec![0; 16]),
        stall: stall.clone(),
    };
    let mut buf = [0; 4];
    source.read_exact(&mut buf).unwrap();
    assert!(!stall.stuck(), "a read that returned");
    stall.cut(Op::Read);
    source.seek(SeekFrom::Start(0)).unwrap();
    assert!(!stall.stuck(), "a seek is not cut");
    let (tx, rx) = crossbeam_channel::bounded(1);
    let reader = std::thread::spawn(move || tx.send(source.read(&mut buf).ok()).unwrap());
    wait_until(|| stall.stuck(), 5);
    assert!(rx.try_recv().is_err(), "the cut read returned");
    drop(guard);
    assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Ok(Some(4)));
    reader.join().unwrap();
    assert!(!stall.stuck());
}

#[test]
fn a_cut_after_the_guard_dropped_holds_nothing() {
    let (stall, guard) = stall(Path::new("engine-stall-late-cut"));
    let mut source = StallSource {
        cur: Cursor::new(vec![0; 16]),
        stall: stall.clone(),
    };
    drop(guard);
    stall.cut(Op::Read);
    let (tx, rx) = crossbeam_channel::bounded(1);
    let reader = std::thread::spawn(move || tx.send(source.read(&mut [0; 4]).ok()).unwrap());
    assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Ok(Some(4)));
    reader.join().unwrap();
}

#[test]
fn a_pick_beside_a_healthy_file_loads() {
    for (name, during) in [
        ("engine-stall-control-fill", During::Fill),
        ("engine-stall-control-seek", During::Seek),
        ("engine-stall-control-reopen", During::Reopen),
    ] {
        pick_beside(&crate::config::test_dir(name), during, None);
    }
}

#[test]
fn a_pick_loads_while_a_read_hangs() {
    let dir = crate::config::test_dir("engine-stall-fill");
    pick_beside(&dir, During::Fill, Some(Op::Read));
}

#[test]
fn a_pick_loads_while_a_seek_hangs() {
    let dir = crate::config::test_dir("engine-stall-seek");
    pick_beside(&dir, During::Seek, Some(Op::Seek));
}

#[test]
fn a_pick_loads_while_the_reopen_hangs() {
    let dir = crate::config::test_dir("engine-stall-reopen-pick");
    pick_beside(&dir, During::Reopen, Some(Op::Read));
}

/// The same through `run`: a named pipe whose writer stays open and sends no more.
#[cfg(unix)]
#[test]
fn run_takes_a_pick_while_a_pipe_read_hangs() {
    let dir = crate::config::test_dir("engine-stall-pipe");
    let c = dir.join("c.wav");
    write_wav(&c, 8000 * 4);
    let Some((t, writer, _)) = hung_pipe(&dir) else {
        return;
    };

    t.tx.send(load(&c, 9)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    let loaded = loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match t.events.recv_timeout(left) {
            Ok(Event::Loaded { token: 9, .. }) => break true,
            Ok(_) => continue,
            Err(_) => break false,
        }
    };
    drop(writer);
    t.finish(true);
    assert!(loaded, "no Loaded for the pick within 3 s");
}

fn load(path: &Path, token: LoadToken) -> Command {
    Command::Load {
        path: path.to_path_buf(),
        play: true,
        gain: ReplayGain::default(),
        token,
    }
}

/// Writes all of `rest` to the nonblocking `writer`, within 5 s.
#[cfg(unix)]
fn feed(writer: &mut std::fs::File, mut rest: &[u8]) {
    use std::io::Write;

    let deadline = Instant::now() + Duration::from_secs(5);
    while !rest.is_empty() {
        assert!(
            Instant::now() < deadline,
            "the engine left {} bytes unwritable for 5 s",
            rest.len()
        );
        match writer.write(rest) {
            Ok(n) => rest = &rest[n..],
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(e) => panic!("write to the pipe: {e}"),
        }
    }
}

/// Waits until the position, past `after`, has stood still for 200 ms.
#[cfg(unix)]
fn wait_until_still(t: &Threaded, after: Duration) {
    let seen = std::cell::Cell::new((Duration::ZERO, Instant::now()));
    wait_until(
        || {
            let pos = t.pos();
            if pos != seen.get().0 {
                seen.set((pos, Instant::now()));
            }
            pos > after && seen.get().1.elapsed() >= Duration::from_millis(200)
        },
        10,
    );
}

/// `run` playing a named pipe whose writer stays open and has sent only the start of the
/// file: a read hangs. Returns also the rest of the file; `None` without `mkfifo`.
#[cfg(unix)]
fn hung_pipe(dir: &Path) -> Option<(Threaded, std::fs::File, Vec<u8>)> {
    use std::os::unix::fs::OpenOptionsExt;

    let [pipe, full] = ["pipe.wav", "full.wav"].map(|n| dir.join(n));
    let made = std::process::Command::new("mkfifo")
        .arg(&pipe)
        .status()
        .is_ok_and(|s| s.success());
    if !made {
        return None;
    }
    write_wav(&full, 8000 * 60);

    let t = spawn_engine();
    t.tx.send(load(&pipe, 1)).unwrap();
    // Read and write: this open does not wait for the reader. Nonblocking: an engine
    // that stops reading fails the test instead of holding it in `write`.
    let mut writer = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(&pipe)
        .unwrap();
    let mut bytes = std::fs::read(&full).unwrap();
    let rest = bytes.split_off(100_000);
    feed(&mut writer, &bytes);
    wait_for(
        &t.events,
        |e| matches!(e, Event::Loaded { token: 1, .. }),
        5,
    );
    wait_until_still(&t, Duration::ZERO);
    Some((t, writer, rest))
}

/// `run` takes the late answer, and reports the file 10 s after a read that gets none.
#[cfg(unix)]
#[test]
fn run_goes_on_with_a_late_answer_and_gives_up_without_one() {
    let dir = crate::config::test_dir("engine-stall-pipe-answer");
    let Some((t, mut writer, rest)) = hung_pipe(&dir) else {
        return;
    };
    let still = t.pos();
    feed(&mut writer, &rest[..50_000]);
    wait_until_still(&t, still + Duration::from_secs(1));

    let failed = wait_for(&t.events, |e| matches!(e, Event::LoadFailed { .. }), 15);
    assert!(
        matches!(&failed, Event::LoadFailed { msg, play: false, token: 1, .. } if msg == NO_ANSWER),
        "{failed:?}"
    );
    drop(writer);
    t.finish(true);
}

#[cfg(unix)]
#[test]
fn run_quits_while_a_pipe_read_hangs() {
    let dir = crate::config::test_dir("engine-stall-pipe-quit");
    let Some((t, writer, _)) = hung_pipe(&dir) else {
        return;
    };
    let (tx, rx) = crossbeam_channel::bounded(1);
    let quit = std::thread::spawn(move || {
        t.finish(true);
        tx.send(()).unwrap();
    });
    let done = rx.recv_timeout(Duration::from_secs(3));
    // Lets a `run` that waits for the read go on, so that the test can end.
    drop(writer);
    quit.join().unwrap();
    assert!(done.is_ok(), "run did not return within 3 s");
}

/// Frames of the noise tracks here: 10 s, more than the source reads ahead.
const LEN: usize = 480_000;

/// Takes up to `frames` frames into `heard`, as the callback does.
fn hear(e: &Engine, ring: &mut rtrb::Consumer<f32>, frames: usize, heard: &mut Vec<f32>) {
    if e.shared.flush.load(Ordering::Acquire) {
        let n = ring.slots();
        ring.read_chunk(n).unwrap().commit_all();
        e.shared.flush.store(false, Ordering::Release);
    }
    let frames = if e.shared.paused.load(Ordering::Relaxed) {
        0
    } else {
        frames
    };
    let n = ring.slots().min(frames * 2) & !1;
    let chunk = ring.read_chunk(n).unwrap();
    let (first, second) = chunk.as_slices();
    heard.extend_from_slice(first);
    heard.extend_from_slice(second);
    chunk.commit_all();
    e.shared.consumed.fetch_add(n as u64 / 2, Ordering::AcqRel);
}

/// `a.wav`, noise from seed 1, playing from behind the switch with the real `CALL_WAIT`.
struct Behind {
    e: Engine,
    events: Receiver<Event>,
    ring: rtrb::Consumer<f32>,
    stall: Stall,
    _guard: StallGuard,
    a: PathBuf,
    dir: PathBuf,
    /// Every sample that sounded.
    heard: Vec<f32>,
}

impl Behind {
    fn new(name: &str) -> Behind {
        Behind::with(name, 48000, LEN)
    }

    fn with(name: &str, rate: u32, frames: usize) -> Behind {
        let dir = crate::config::test_dir(name);
        let a = dir.join("a.wav");
        write_pcm(&a, rate, &noise(1, frames));
        let (stall, guard) = stall(&a);
        let (mut e, events, ring) = test_engine();
        e.load(a.clone(), true, ReplayGain::default(), 1);
        e.cur.as_mut().unwrap().decoder = Reader::spawn(open_stalling(&a).unwrap(), &e.released);
        e.call_wait = CALL_WAIT;
        events.try_iter().for_each(drop);
        Behind {
            e,
            events,
            ring,
            stall,
            _guard: guard,
            a,
            dir,
            heard: Vec::new(),
        }
    }

    /// Writes `name`, noise from `seed`.
    fn track(&self, name: &str, rate: u32, seed: u64) -> PathBuf {
        let path = self.dir.join(name);
        write_pcm(&path, rate, &noise(seed, LEN / 10));
        path
    }

    fn frames(&self) -> usize {
        self.heard.len() / 2
    }

    fn turn(&mut self) {
        turn(&mut self.e, &mut self.ring, 0);
        hear(&self.e, &mut self.ring, 777, &mut self.heard);
    }

    /// Turns until `done`, for at most 5 s.
    fn until(&mut self, what: &str, done: impl Fn(&Behind) -> bool) {
        let start = Instant::now();
        while !done(self) {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "not {what} in 5 s"
            );
            self.turn();
        }
    }

    fn play(&mut self, frames: usize) {
        let end = self.frames() + frames;
        self.until("played", |b| b.frames() >= end);
    }

    /// Cuts the reads of `a` and plays what was decoded.
    fn hang(&mut self) {
        self.play(20_000);
        self.stall.cut(Op::Read);
        self.until("silent", |b| {
            b.e.waiting() && b.stall.stuck() && b.ring.slots() == 0
        });
    }

    /// Mends and takes the late answer.
    fn answer(&mut self) {
        self.stall.mend();
        let a = self.e.answers().recv_timeout(Duration::from_secs(5));
        self.e.answered(Some(a.expect("late answer")));
    }

    /// Everything heard is the start of `a`, with nothing lost or repeated.
    #[track_caller]
    fn heard_is_a(&self) {
        let want = input(1, LEN);
        assert!(self.heard[..] == want[..self.heard.len()], "stale samples");
    }

    fn send(&mut self, c: Command) {
        assert!(self.e.handle(c));
    }

    fn events(&self) -> Vec<Event> {
        self.events.try_iter().collect()
    }

    fn since(&self) -> Instant {
        let cur = self.e.cur.as_ref().expect("current");
        cur.decoder.out().expect("a call out").1
    }
}

fn states(events: &[Event]) -> Vec<PlayerState> {
    events
        .iter()
        .map(|e| match e {
            Event::StateChanged(s) => *s,
            other => panic!("{other:?}"),
        })
        .collect()
}

fn seeks(events: &[Event]) -> Vec<Duration> {
    events
        .iter()
        .map(|e| match e {
            Event::Seeked { pos, .. } => *pos,
            other => panic!("{other:?}"),
        })
        .collect()
}

#[test]
fn a_late_read_goes_on_by_itself() {
    let mut b = Behind::new("engine-stall-late");
    b.hang();
    // What was decoded sounded; then silence, still playing.
    assert_eq!(b.frames() as i64, b.e.pushed_total);
    for _ in 0..20 {
        b.turn();
    }
    let t0 = Instant::now();
    b.e.check_stall(t0);
    b.e.check_stall(t0 + Duration::from_secs(2));
    assert!(!b.e.shared.device_lost.load(Ordering::Acquire));
    assert_eq!(b.e.state, PlayerState::Playing);
    assert!(b.e.needs_tick(Instant::now()));
    b.heard_is_a();
    let silent = b.frames();

    b.stall.mend();
    b.play(48_000);
    assert!(b.frames() > silent);
    b.heard_is_a();
    let events = b.events();
    assert!(events.is_empty(), "{events:?}");
}

#[test]
fn pause_and_play_act_at_once_while_a_read_is_out() {
    let mut b = Behind::new("engine-stall-pause");
    b.hang();
    b.send(Command::Pause);
    assert_eq!(b.e.state, PlayerState::Paused);
    b.send(Command::Play);
    assert_eq!(b.e.state, PlayerState::Playing);
    b.send(Command::Pause);
    assert!(b.e.held.is_empty());
    let silent = b.frames();
    b.answer();
    for _ in 0..20 {
        b.turn();
    }
    assert_eq!(b.e.state, PlayerState::Paused);
    assert_eq!(b.frames(), silent, "sounded while paused");
    b.send(Command::Play);
    b.play(48_000);
    b.heard_is_a();
    use PlayerState::{Paused, Playing};
    assert_eq!(states(&b.events()), [Paused, Playing, Paused, Playing]);
}

#[test]
fn shutdown_acts_at_once_while_a_read_is_out() {
    let mut b = Behind::new("engine-stall-shutdown");
    b.hang();
    assert!(!b.e.handle(Command::Shutdown));
}

#[test]
fn stop_acts_at_once_and_the_late_read_is_not_used() {
    let mut b = Behind::new("engine-stall-stop");
    b.hang();
    b.send(Command::Stop);
    assert!(b.e.cur.is_none() && !b.e.waiting());
    assert_eq!(b.e.state, PlayerState::Stopped);
    let (heard, pushed) = (b.frames(), b.e.pushed_total);
    b.stall.mend();
    for _ in 0..20 {
        b.turn();
    }
    assert_eq!((b.frames(), b.e.pushed_total), (heard, pushed));
    assert_eq!(states(&b.events()), [PlayerState::Stopped]);
}

/// The pick's own samples only, whether the old read returns before its first one or not.
#[test]
fn a_pick_while_a_read_hangs_sounds_only_the_pick() {
    for resume in [false, true] {
        let mut b = Behind::new("engine-stall-pick");
        let c = b.track("c.wav", 48000, 3);
        b.hang();
        b.send(if resume {
            Command::Resume {
                path: c,
                at: Duration::ZERO,
                gain: ReplayGain::default(),
                token: 9,
            }
        } else {
            load(&c, 9)
        });
        assert!(!b.e.waiting());
        settle_load(&mut b.e);
        // The old answer is on its way before the pick reads.
        b.stall.mend();
        wait_until(|| !b.stall.stuck(), 5);
        std::thread::sleep(CALL_WAIT);
        if resume {
            assert_eq!(b.e.state, PlayerState::Paused);
            b.send(Command::Play);
        }
        let from = b.heard.len();
        b.play(4800);
        assert!(
            b.heard[from..][..9600] == input(3, 4800)[..],
            "stale samples"
        );
    }
}

#[test]
fn the_newest_seek_target_wins() {
    let mut b = Behind::new("engine-stall-seeks");
    b.hang();
    let heard = b.frames();
    b.send(Command::Seek(Duration::from_secs(2)));
    b.send(Command::Seek(Duration::from_secs(3)));
    b.send(Command::SeekRelMs(1000));
    b.send(Command::SeekRelMs(-500));
    assert_eq!(b.e.held.len(), 1);
    let events = b.events();
    assert!(events.is_empty(), "{events:?}");
    b.answer();
    let target = Duration::from_millis(3500);
    assert_eq!(seeks(&b.events()), [target]);
    b.play(4800);
    let from = 48 * 3500;
    let want = &input(1, LEN)[from * 2..][..9600];
    assert!(b.heard[heard * 2..][..9600] == *want);
}

#[test]
fn relative_seeks_and_play_count_from_the_heard_position() {
    let mut b = Behind::new("engine-stall-relative");
    b.hang();
    let heard = frames_to_time(b.frames() as i64, 48000, 1.0).as_millis() as u64;
    let held = |b: &Behind| match b.e.held.back() {
        Some(Command::Seek(pos)) => *pos,
        _ => panic!("no held seek"),
    };
    b.send(Command::SeekRelMs(1000));
    assert_eq!(held(&b), Duration::from_millis(heard + 1000));
    // Play on a playing track restarts it.
    b.send(Command::Play);
    assert_eq!(held(&b), Duration::ZERO);
    b.send(Command::SeekRelMs(2000));
    b.send(Command::SeekRelMs(-60_000));
    assert_eq!(held(&b), Duration::ZERO);
    b.answer();
    assert_eq!(seeks(&b.events()), [Duration::ZERO]);
}

#[test]
fn speed_and_output_wait_for_the_answer() {
    let mut b = Behind::new("engine-stall-speed");
    b.hang();
    let (ring, _ring) = rtrb::RingBuffer::new(TEST_RING);
    b.send(Command::SetSpeedMode(SpeedMode::Tempo));
    b.send(Command::SetSpeed(1.5));
    b.send(Command::SetOutput {
        ring,
        rate: 44100,
        generation: 0,
    });
    assert_eq!(
        (b.e.mode, b.e.speed, b.e.out_rate),
        (SpeedMode::Varispeed, 1.0, 48000)
    );
    b.answer();
    assert_eq!(
        (b.e.mode, b.e.speed, b.e.out_rate),
        (SpeedMode::Tempo, 1.5, 44100)
    );
    assert!(b.e.held.is_empty());
}

/// A pick applies the held speed and output at once, and drops what was meant for the
/// stuck file.
#[test]
fn a_pick_applies_the_held_speed_and_output() {
    let mut b = Behind::new("engine-stall-speed-pick");
    let c = b.track("c.wav", 48000, 3);
    b.hang();
    let (ring, _ring) = rtrb::RingBuffer::new(TEST_RING);
    b.send(Command::SetSpeed(1.5));
    b.send(Command::Seek(Duration::from_secs(2)));
    b.send(Command::PrefetchNext(Some((
        b.a.clone(),
        ReplayGain::default(),
        2,
    ))));
    b.send(Command::SetOutput {
        ring,
        rate: 44100,
        generation: 0,
    });
    b.send(load(&c, 9));
    assert_eq!((b.e.speed, b.e.out_rate), (1.5, 44100));
    assert!(b.e.held.is_empty() && b.e.pending.is_none());
    settle_load(&mut b.e);
    let events = b.events();
    assert!(
        matches!(&events[..], [Event::Loaded { token: 9, .. }]),
        "{events:?}"
    );
}

/// Held commands run in the order they came: the last speed counts, and a revoke after a
/// prefetch revokes it.
#[test]
fn held_commands_run_in_order() {
    let mut b = Behind::new("engine-stall-order");
    let next = b.track("b.wav", 48000, 2);
    b.hang();
    b.send(Command::SetSpeed(1.5));
    b.send(Command::SetSpeed(1.25));
    b.send(Command::PrefetchNext(Some((
        next,
        ReplayGain::default(),
        2,
    ))));
    b.send(Command::PrefetchNext(None));
    b.answer();
    assert_eq!(b.e.speed, 1.25);
    assert!(b.e.pending.is_none() && b.e.next.is_none(), "not revoked");
}

/// A successor is opened and kept, but nothing switches to it and nothing ends while a read
/// of the predecessor is out.
#[test]
fn no_switch_before_the_predecessors_read_is_answered() {
    let mut b = Behind::with("engine-stall-before-switch", 48000, LEN / 2);
    let next = b.track("b.wav", 48000, 2);
    b.hang();
    b.send(Command::PrefetchNext(Some((
        next.clone(),
        ReplayGain::default(),
        2,
    ))));
    assert!(b.e.pending.is_none() && b.e.next.is_none(), "not held");
    b.answer();
    let r = recv_prefetch(&b.e);
    // The next read hangs too, now with the successor ready.
    b.stall.cut(Op::Read);
    b.until("stuck again", |b| b.e.waiting() && b.stall.stuck());
    b.e.prefetched(r);
    for _ in 0..50 {
        b.turn();
    }
    assert!(b.e.next.is_some() && b.e.transitions.is_empty());
    let events = b.events();
    assert!(events.is_empty(), "{events:?}");

    b.answer();
    b.until("ended", |b| b.e.state == PlayerState::Stopped);
    let want = [input(1, LEN / 2), input(2, LEN / 10)].concat();
    assert!(b.heard == want, "the join lost or added frames");
}

/// `a.wav` of `frames` frames with `b.wav` prefetched, turned until the first read of `b`
/// hangs: `b` is current and was not heard. The path is that of `b`.
fn unheard_successor(name: &str, rate: u32, frames: usize) -> (Behind, PathBuf, Stall, StallGuard) {
    let mut b = Behind::with(name, rate, frames);
    let next = b.track("b.wav", rate, 2);
    let (stall_b, guard) = stall(&next);
    b.send(Command::PrefetchNext(Some((
        next.clone(),
        ReplayGain::default(),
        2,
    ))));
    let r = recv_prefetch(&b.e);
    b.e.prefetched(r);
    b.e.next.as_mut().unwrap().1 = Reader::spawn(open_stalling(&next).unwrap(), &b.e.released);
    stall_b.cut(Op::Read);
    b.until("waiting for b", |b| b.e.waiting() && stall_b.stuck());
    assert!(!b.e.transitions.is_empty());
    (b, next, stall_b, guard)
}

/// The successor's first read hangs: the predecessor plays out, then the successor is
/// announced and reported. At 44.1 kHz the carried resampler puts the mark past the last
/// frame pushed, so the successor is announced with the report.
#[test]
fn an_unheard_successor_that_hangs_is_reported_after_its_predecessor() {
    for rate in [48000, 44100] {
        let (mut b, next, _stall_b, _guard) =
            unheard_successor("engine-stall-successor", rate, 24_000);
        let late = b.since() + OPEN_DEADLINE;
        // Still sounding: the app does not know the successor yet.
        b.e.check_answer(late);
        assert!(b.e.waiting(), "{rate}: reported while a sounds");
        b.until("silent", |b| b.ring.slots() == 0);
        for _ in 0..10 {
            b.turn();
        }
        let mut events = b.events();
        b.e.check_answer(late);
        events.extend(b.events());
        assert!(
            matches!(
                &events[..],
                [
                    Event::Advanced { token: 2, .. },
                    Event::StateChanged(PlayerState::Stopped),
                    Event::LoadFailed { path, play: false, token: 2, .. },
                ] if *path == next
            ),
            "{rate}: {events:?}"
        );
    }
}

/// A held output change means the old ring is gone: the predecessor cannot play out, so the
/// stuck successor is announced and reported at once.
#[test]
fn a_held_output_change_does_not_hold_back_the_report() {
    for rate in [48000, 44100] {
        let (mut b, next, stall_b, _guard) = unheard_successor("engine-stall-output", rate, 24_000);
        assert!(
            b.e.consumed() < b.e.pushed_total,
            "{rate}: the ring is empty"
        );
        let (ring, _ring) = rtrb::RingBuffer::new(TEST_RING);
        b.send(Command::SetOutput {
            ring,
            rate: 44100,
            generation: 0,
        });
        b.events();
        b.e.check_answer(b.since() + OPEN_DEADLINE);
        let events = b.events();
        assert!(
            matches!(
                &events[..],
                [
                    Event::Advanced { token: 2, .. },
                    Event::StateChanged(PlayerState::Stopped),
                    Event::LoadFailed { path, play: false, token: 2, .. },
                ] if *path == next
            ),
            "{rate}: {events:?}"
        );
        assert_eq!(b.e.out_rate, 44100);
        assert!(b.e.held.is_empty() && stall_b.stuck());
    }
}

/// The newest target takes the place of the held one, so it still runs before a revoke that
/// came between them.
#[test]
fn a_newer_held_seek_keeps_the_place_of_the_older_one() {
    let (mut b, _, stall_b, _guard) = unheard_successor("engine-stall-seek-order", 48000, LEN / 2);
    b.send(Command::Seek(Duration::from_secs(2)));
    b.send(Command::PrefetchNext(None));
    b.send(Command::Seek(Duration::from_secs(3)));
    b.events();
    stall_b.mend();
    let a = b.e.answers().recv_timeout(Duration::from_secs(5));
    b.e.answered(Some(a.expect("late answer")));
    b.until("sought", |b| !b.e.waiting());
    assert_eq!(seeks(&b.events()), [Duration::from_secs(3)]);
}

#[test]
fn no_answer_for_10_s_reports_the_file_once_and_stops() {
    for paused in [false, true] {
        let mut b = Behind::new("engine-stall-deadline");
        b.hang();
        let c = b.track("c.wav", 48000, 3);
        b.send(Command::PrefetchNext(Some((c, ReplayGain::default(), 2))));
        if paused {
            b.send(Command::Pause);
        }
        b.events();
        let since = b.since();
        b.e.check_answer(since + OPEN_DEADLINE - Duration::from_secs(1));
        let events = b.events();
        assert!(events.is_empty(), "{events:?}");

        b.e.check_answer(since + OPEN_DEADLINE);
        let events = b.events();
        assert!(
            matches!(
                &events[..],
                [
                    Event::StateChanged(PlayerState::Stopped),
                    Event::LoadFailed { path, msg, play: false, token: 1 },
                ] if *path == b.a && msg == NO_ANSWER
            ),
            "paused {paused}: {events:?}"
        );
        assert!(b.e.cur.is_none() && b.e.pending.is_none() && b.e.held.is_empty());

        b.stall.mend();
        b.e.check_answer(since + OPEN_DEADLINE * 2);
        let heard = b.frames();
        for _ in 0..20 {
            b.turn();
        }
        let events = b.events();
        assert!(events.is_empty(), "{events:?}");
        assert_eq!(b.frames(), heard);
    }
}

#[test]
fn a_thread_that_ends_ends_the_track_with_an_error() {
    let mut b = Behind::new("engine-stall-thread-ended");
    b.hang();
    b.e.answered(None);
    b.until("ended", |b| b.e.state == PlayerState::Stopped);
    let events = b.events();
    assert!(
        matches!(
            &events[..],
            [
                Event::Error { path: Some(p), msg },
                Event::StateChanged(PlayerState::Stopped),
                Event::TrackEnded { token: 1 },
            ] if *p == b.a && msg == "the thread of the file ended"
        ),
        "{events:?}"
    );

    // A thread that is gone before the call.
    let released = Released::default();
    let (mut reader, serve) = lent::pair(Decoder::open(&b.a).unwrap(), &released);
    drop(serve);
    let Some(Answer::Read { more: Err(e), .. }) = reader.read(Vec::new(), CALL_WAIT) else {
        panic!("no error");
    };
    assert_eq!(e.to_string(), "the thread of the file ended");
    assert!(matches!(
        reader.seek(Duration::ZERO, None, CALL_WAIT),
        Some(Answer::Sought(Err(_), ..))
    ));
}

/// Waits until no thread in `released` is stuck.
fn ends(released: &Released) {
    wait_until(|| released.stuck(Duration::ZERO).is_empty(), 5);
}

/// Holds the thread of `reader` in `op` and drops it.
fn let_go(mut reader: Reader, stall: &Stall, op: Op) {
    stall.cut(op);
    if op == Op::Read {
        // The first packets may still be buffered.
        while reader.read(Vec::new(), CALL_WAIT).is_some() {}
    }
    drop(reader);
    wait_until(|| stall.stuck(), 5);
}

#[test]
fn a_dropped_reader_whose_thread_is_stuck_is_listed_until_it_ends() {
    let dir = crate::config::test_dir("engine-stall-released");
    let a = dir.join("a.wav");
    write_wav(&a, 8000 * 60);
    for op in [Op::Read, Op::Close] {
        let (stall, _guard) = stall(&a);
        let released = Released::default();
        let reader = Reader::spawn(open_stalling(&a).unwrap(), &released);
        let start = Instant::now();
        let_go(reader, &stall, op);
        assert!(start.elapsed() < Duration::from_secs(2), "{op:?}");
        assert!(released.stuck(Duration::from_secs(60)).is_empty(), "{op:?}");
        std::thread::sleep(CALL_WAIT);
        assert_eq!(
            released.stuck(CALL_WAIT),
            std::slice::from_ref(&a),
            "{op:?}"
        );
        stall.mend();
        ends(&released);
    }
}

#[test]
fn stuck_threads_count_toward_the_opens_of_their_folder() {
    let dir = crate::config::test_dir("engine-stall-count");
    std::fs::create_dir_all(dir.join("other")).unwrap();
    let [a, b, other] = ["a.wav", "b.wav", "other/c.wav"].map(|n| dir.join(n));
    for p in [&a, &b, &other] {
        write_wav(p, 8000 * 60);
    }
    let (stall, _guard) = stall(&a);
    let (mut e, _events, _ring) = test_engine();
    // All opened before the cut: an open reads the file too.
    let readers: Vec<Reader> = (0..MAX_OPENS)
        .map(|_| Reader::spawn(open_stalling(&a).unwrap(), &e.released))
        .collect();
    for reader in readers {
        let_go(reader, &stall, Op::Read);
    }
    std::thread::sleep(CALL_WAIT);
    let start = |e: &mut Engine, p: &Path| {
        e.start_load(
            p.to_path_buf(),
            PlayerState::Playing,
            Duration::ZERO,
            ReplayGain::default(),
            1,
        );
        e.opening.as_ref().expect("opening").started
    };
    assert!(!start(&mut e, &b), "the folder of the stuck threads");
    assert!(start(&mut e, &other), "another folder");
    settle_load(&mut e);
    assert!(!start(&mut e, &b));
    stall.mend();
    ends(&e.released);
    e.check_open(Instant::now());
    assert!(e.opening.as_ref().expect("opening").started);
    settle_load(&mut e);
}

/// Dropping the successor or the current file does not wait for its close.
#[test]
fn the_engine_goes_on_when_a_file_cannot_be_closed() {
    let mut b = Behind::new("engine-stall-close");
    let next = b.track("b.wav", 48000, 2);
    let (stall_b, _guard) = stall(&next);
    b.send(Command::PrefetchNext(Some((
        next.clone(),
        ReplayGain::default(),
        2,
    ))));
    let r = recv_prefetch(&b.e);
    b.e.prefetched(r);
    b.e.next.as_mut().unwrap().1 = Reader::spawn(open_stalling(&next).unwrap(), &b.e.released);
    stall_b.cut(Op::Close);
    b.stall.cut(Op::Close);
    // Mends after 3 s, so that an engine that closes the file itself ends the test.
    let (done, waiting) = crossbeam_channel::bounded::<()>(1);
    let mender = std::thread::spawn({
        let stalls = [b.stall.clone(), stall_b.clone()];
        move || {
            if waiting.recv_timeout(Duration::from_secs(3)).is_err() {
                stalls.iter().for_each(Stall::mend);
            }
        }
    });
    let start = Instant::now();
    b.send(Command::PrefetchNext(None));
    b.send(Command::Stop);
    let took = start.elapsed();
    done.send(()).unwrap();
    mender.join().unwrap();
    assert!(took < Duration::from_secs(2), "{took:?}");
    std::thread::sleep(CALL_WAIT);
    let mut stuck = b.e.released.stuck(CALL_WAIT);
    stuck.sort();
    assert_eq!(stuck, [b.a.clone(), next]);
}

/// `a` sounds on while its seek is out, the frames still in `buf` included; the answer flushes.
#[test]
fn a_seek_plays_the_ring_until_the_answer() {
    let mut b = Behind::new("engine-stall-seek-ring");
    b.play(20_000);
    b.e.fill();
    let buffered = (b.e.buf.len() - b.e.buf_pos) / 2;
    assert!(buffered > 0, "nothing left in buf");
    let decoded = b.e.pushed_total as usize + buffered;
    b.stall.cut(Op::Seek);
    b.send(Command::Seek(Duration::from_secs(8)));
    assert!(b.e.waiting());
    for _ in 0..100 {
        b.turn();
    }
    assert_eq!(b.frames(), decoded, "what was decoded did not sound");
    b.heard_is_a();
    let events = b.events();
    assert!(events.is_empty(), "{events:?}");

    b.answer();
    assert_eq!(seeks(&b.events()), [Duration::from_secs(8)]);
    b.play(4800);
    let from = 8 * 48000 * 2;
    assert!(b.heard[decoded * 2..][..9600] == input(1, LEN)[from..][..9600]);
}

#[test]
fn a_late_seek_error_leaves_ring_and_clock_alone() {
    let mut b = Behind::new("engine-stall-seek-error");
    b.play(20_000);
    b.stall.cut(Op::Seek);
    b.stall.fail(Op::Seek);
    b.send(Command::Seek(Duration::from_secs(8)));
    assert!(b.e.waiting());
    b.play(4800);
    assert_eq!(b.e.shared.position_frames() as usize, b.frames());
    b.answer();
    let events = b.events();
    assert!(
        matches!(&events[..], [Event::Error { path: None, .. }]),
        "{events:?}"
    );
    assert_eq!(b.e.shared.position_frames() as usize, b.frames());
    b.play(48_000);
    assert_eq!(b.e.shared.position_frames() as usize, b.frames());
    b.heard_is_a();
}

/// The only track is read to its end when the seek hangs: the ring runs empty, and
/// nothing ends.
#[test]
fn a_seek_after_the_last_read_does_not_end_the_track() {
    let mut b = Behind::with("engine-stall-seek-eof", 48000, 96_000);
    b.until("read out", |b| b.e.eof);
    b.stall.cut(Op::Seek);
    b.send(Command::Seek(Duration::from_secs(1)));
    assert!(b.e.waiting());
    b.until("silent", |b| b.ring.slots() == 0);
    for _ in 0..20 {
        b.turn();
    }
    assert_eq!(b.e.state, PlayerState::Playing);
    let events = b.events();
    assert!(events.is_empty(), "{events:?}");

    b.answer();
    assert_eq!(seeks(&b.events()), [Duration::from_secs(1)]);
    let from = b.heard.len();
    b.until("ended", |b| b.e.state == PlayerState::Stopped);
    assert!(b.heard[from..] == input(1, 96_000)[96_000..]);
    let events = b.events();
    assert!(
        matches!(
            &events[..],
            [
                Event::StateChanged(PlayerState::Stopped),
                Event::TrackEnded { token: 1 }
            ]
        ),
        "{events:?}"
    );
}

#[track_caller]
fn near(got: Duration, want: Duration) {
    assert!(
        got.abs_diff(want) < Duration::from_millis(2),
        "{got:?}, not {want:?}"
    );
}

/// A change of speed, mode or output drops the ring: while its seek is out the clock
/// already stands at the target.
#[test]
fn a_late_seek_after_a_restart_shows_the_target() {
    for case in ["speed", "mode", "output"] {
        let mut b = Behind::new("engine-stall-restart");
        if case == "mode" {
            b.e.call_wait = Duration::from_secs(10);
            b.send(Command::SetSpeed(1.5));
            b.e.call_wait = CALL_WAIT;
            b.events();
        }
        b.play(20_000);
        let pos = b.e.heard_position();
        b.stall.cut(Op::Seek);
        match case {
            "speed" => b.send(Command::SetSpeed(1.5)),
            "mode" => b.send(Command::SetSpeedMode(SpeedMode::Tempo)),
            _ => {
                let (ring, ring_rx) = rtrb::RingBuffer::new(TEST_RING);
                b.ring = ring_rx;
                b.send(Command::SetOutput {
                    ring,
                    rate: 48000,
                    generation: 0,
                });
            }
        }
        assert!(b.e.waiting(), "{case}");
        near(b.e.heard_position(), pos);
        b.turn();
        near(b.e.position(), pos);
        let events = b.events();
        assert!(events.is_empty(), "{case}: {events:?}");

        b.answer();
        let [reached] = seeks(&b.events())[..] else {
            panic!("{case}: not one Seeked");
        };
        near(reached, pos);
        let before = b.frames();
        b.play(4800);
        let played = (b.frames() - before) as i64;
        near(
            b.e.position(),
            reached + frames_to_time(played, 48000, b.e.speed),
        );
    }
}

/// The successor is the current decoder and was never announced: a late restart announces
/// it at once.
#[test]
fn a_late_restart_announces_the_successor_at_once() {
    let dir = crate::config::test_dir("engine-stall-restart-window");
    let (mut e, events, mut ring) = test_engine();
    let [_, b] = into_gapless_window(&mut e, &events, &mut ring, &dir);
    let (stall, _guard) = stall(&b);
    e.cur.as_mut().unwrap().decoder = Reader::spawn(open_stalling(&b).unwrap(), &e.released);
    e.call_wait = CALL_WAIT;
    stall.cut(Op::Seek);
    let (ring, _ring_rx) = rtrb::RingBuffer::new(TEST_RING);
    e.handle(Command::SetOutput {
        ring,
        rate: 48000,
        generation: 0,
    });
    assert!(e.waiting() && e.transitions.is_empty());
    near(e.heard_position(), Duration::ZERO);
    let events: Vec<Event> = events.try_iter().collect();
    assert!(
        matches!(&events[..], [Event::Advanced { token: 2, .. }]),
        "{events:?}"
    );
}

/// `Resume` at a position, and a late seek that then works or fails.
#[test]
fn a_resume_with_a_late_seek_shows_the_position() {
    for fails in [false, true] {
        let mut b = Behind::new("engine-stall-resume");
        let at = Duration::from_secs(4);
        b.e.start_load(
            b.a.clone(),
            PlayerState::Paused,
            at,
            ReplayGain::default(),
            5,
        );
        let reader = Reader::spawn(open_stalling(&b.a).unwrap(), &b.e.released);
        b.stall.cut(Op::Seek);
        if fails {
            b.stall.fail(Op::Seek);
        }
        b.e.opened((b.e.open_id, b.a.clone(), Ok(reader)));
        assert!(b.e.waiting());
        assert_eq!(b.e.state, PlayerState::Paused);
        near(b.e.heard_position(), at);
        b.events();

        b.answer();
        let events = b.events();
        let start = if fails {
            assert!(matches!(&events[..], [Event::Error { .. }]), "{events:?}");
            Duration::ZERO
        } else {
            assert_eq!(seeks(&events), [at]);
            at
        };
        near(b.e.heard_position(), start);
        b.send(Command::Play);
        b.play(4800);
        let from = start.as_secs() as usize * 48000 * 2;
        assert!(b.heard[..9600] == input(1, LEN)[from..][..9600], "{fails}");
    }
}

#[test]
fn a_restart_that_fails_late_goes_on_at_the_decoder_position() {
    let mut b = Behind::new("engine-stall-restart-fails");
    b.play(20_000);
    let pos = b.e.heard_position();
    let decoded = b.e.pushed_total as usize + (b.e.buf.len() - b.e.buf_pos) / 2;
    b.stall.cut(Op::Seek);
    b.stall.fail(Op::Seek);
    let (ring, ring_rx) = rtrb::RingBuffer::new(TEST_RING);
    b.ring = ring_rx;
    b.send(Command::SetOutput {
        ring,
        rate: 48000,
        generation: 0,
    });
    near(b.e.heard_position(), pos);
    b.events();
    b.answer();
    let events = b.events();
    assert!(matches!(&events[..], [Event::Error { .. }]), "{events:?}");
    near(
        b.e.heard_position(),
        frames_to_time(decoded as i64, 48000, 1.0),
    );
    let from = b.heard.len();
    b.play(4800);
    assert!(b.heard[from..][..9600] == input(1, LEN)[decoded * 2..][..9600]);
}

/// The engine of `into_gapless_window`, `a` behind the switch for the reopen.
struct Window {
    e: Engine,
    events: Receiver<Event>,
    ring: rtrb::Consumer<f32>,
    stall: Stall,
    _guard: StallGuard,
    a: PathBuf,
}

impl Window {
    fn new(name: &str) -> Window {
        let dir = crate::config::test_dir(name);
        let (mut e, events, mut ring) = test_engine();
        let [a, _] = into_gapless_window(&mut e, &events, &mut ring, &dir);
        e.reopen = open_stalling;
        let (stall, guard) = stall(&a);
        Window {
            e,
            events,
            ring,
            stall,
            _guard: guard,
            a,
        }
    }

    /// A seek to 500 ms whose reopen hangs in `op`.
    fn hang(&mut self, op: Op) {
        self.e.call_wait = CALL_WAIT;
        self.stall.cut(op);
        self.send(Command::Seek(Duration::from_millis(500)));
        assert!(self.e.reopening.is_some());
        wait_until(|| self.stall.stuck(), 5);
        // The calls after the answer are healthy ones.
        self.e.call_wait = Duration::from_secs(10);
    }

    fn answer(&mut self) {
        self.stall.mend();
        let a = self.e.answers().recv_timeout(Duration::from_secs(5));
        self.e.answered(Some(a.expect("late answer")));
    }

    fn send(&mut self, c: Command) {
        assert!(self.e.handle(c));
    }

    fn turn(&mut self) {
        turn(&mut self.e, &mut self.ring, 777);
    }

    /// Plays past the join.
    fn pass_the_mark(&mut self) {
        let mark = self.e.transitions.front().expect("mark").0;
        for _ in 0..200 {
            self.turn();
        }
        assert!(self.e.consumed() > mark, "the mark was not passed");
    }

    fn events(&self) -> Vec<Event> {
        self.events.try_iter().collect()
    }
}

/// A seek inside the join starts no reopen in a folder that has `MAX_OPENS` stuck threads;
/// it seeks the successor, as when the reopen cannot start. Stuck threads elsewhere do not
/// hold it back.
#[test]
fn a_reopen_counts_toward_the_opens_of_its_folder() {
    for same_folder in [true, false] {
        let mut w = Window::new(&format!("engine-stall-window-count-{same_folder}"));
        let dir = w.a.parent().unwrap();
        let dir = if same_folder {
            dir.to_path_buf()
        } else {
            dir.join("other")
        };
        std::fs::create_dir_all(&dir).unwrap();
        let stuck = dir.join("stuck.wav");
        write_wav(&stuck, 8000 * 60);
        let (stall_stuck, _guard) = stall(&stuck);
        // All opened before the cut: an open reads the file too.
        let readers: Vec<Reader> = (0..MAX_OPENS)
            .map(|_| Reader::spawn(open_stalling(&stuck).unwrap(), &w.e.released))
            .collect();
        for reader in readers {
            let_go(reader, &stall_stuck, Op::Read);
        }
        std::thread::sleep(CALL_WAIT);
        w.send(Command::Seek(Duration::from_millis(500)));
        assert!(!w.e.waiting());
        let events = w.events();
        if same_folder {
            assert_eq!(w.stall.count(During::Reopen), 0, "a ninth thread");
            assert!(
                matches!(
                    &events[..],
                    [
                        Event::Advanced { token: 2, .. },
                        Event::Seeked { token: 2, .. }
                    ]
                ),
                "{events:?}"
            );
        } else {
            assert_eq!(w.stall.count(During::Reopen), 1);
            assert!(
                matches!(&events[..], [Event::Seeked { token: 1, .. }]),
                "{events:?}"
            );
        }
    }
}

#[test]
fn the_join_waits_for_the_reopen() {
    let mut w = Window::new("engine-stall-window-mark");
    w.hang(Op::Read);
    w.pass_the_mark();
    assert_eq!(w.e.state, PlayerState::Playing);
    let events = w.events();
    assert!(events.is_empty(), "{events:?}");

    w.answer();
    let events = w.events();
    assert!(
        matches!(&events[..], [Event::Seeked { token: 1, pos }] if *pos <= Duration::from_millis(500)),
        "{events:?}"
    );
    assert_eq!(w.e.cur.as_ref().map(|c| &c.decoder.info.path), Some(&w.a));
    assert!(w.e.transitions.is_empty() && w.e.pending.is_some());
}

#[test]
fn a_late_reopen_that_cannot_open_seeks_the_successor() {
    let mut w = Window::new("engine-stall-window-open");
    w.stall.fail(Op::Read);
    w.hang(Op::Read);
    w.pass_the_mark();
    w.answer();
    let events = w.events();
    assert!(
        matches!(
            &events[..],
            [
                Event::Advanced { token: 2, .. },
                Event::Seeked { token: 2, .. }
            ]
        ),
        "{events:?}"
    );
}

#[test]
fn a_late_reopen_that_cannot_seek_leaves_the_successor() {
    let mut w = Window::new("engine-stall-window-seek");
    // The open seeks the source too, so the switch is armed once it is done.
    w.e.reopen = |path| {
        let d = open_stalling(path)?;
        let stall = REGISTRY.lock().unwrap()[path].clone();
        stall.fail(Op::Seek);
        stall.cut(Op::Seek);
        Ok(d)
    };
    w.e.call_wait = CALL_WAIT;
    w.send(Command::Seek(Duration::from_millis(500)));
    wait_until(|| w.stall.stuck(), 5);
    w.e.call_wait = Duration::from_secs(10);
    w.answer();
    let events = w.events();
    assert!(matches!(&events[..], [Event::Error { .. }]), "{events:?}");
    w.pass_the_mark();
    let events = w.events();
    assert!(
        matches!(events.first(), Some(Event::Advanced { token: 2, .. })),
        "{events:?}"
    );
}

#[test]
fn seeks_while_the_reopen_is_out_follow_it() {
    let mut w = Window::new("engine-stall-window-seeks");
    w.hang(Op::Read);
    // From the target of the reopen.
    w.send(Command::SeekRelMs(100));
    w.send(Command::Seek(Duration::from_millis(800)));
    w.send(Command::SeekRelMs(-500));
    assert_eq!(w.e.held.len(), 1);
    w.answer();
    let got = seeks(&w.events());
    assert_eq!(got.len(), 2, "{got:?}");
    near(got[1], Duration::from_millis(300));

    let mut w = Window::new("engine-stall-window-relative");
    w.hang(Op::Read);
    w.send(Command::SeekRelMs(100));
    let Some(Command::Seek(pos)) = w.e.held.back() else {
        panic!("no held seek");
    };
    assert_eq!(*pos, Duration::from_millis(600));
}

#[test]
fn stop_while_the_reopen_is_out_ignores_its_answer() {
    let mut w = Window::new("engine-stall-window-stop");
    w.hang(Op::Read);
    w.send(Command::Stop);
    assert!(!w.e.waiting() && w.e.cur.is_none());
    std::thread::sleep(CALL_WAIT);
    assert_eq!(
        w.e.released.stuck(CALL_WAIT),
        std::slice::from_ref(&w.a),
        "the thread still opening is not counted"
    );
    w.stall.mend();
    ends(&w.e.released);
    for _ in 0..20 {
        w.turn();
    }
    assert_eq!(states(&w.events()), [PlayerState::Stopped]);
}

#[test]
fn a_revoke_while_the_reopen_is_out_acts_after_it() {
    let mut w = Window::new("engine-stall-window-revoke");
    w.hang(Op::Read);
    w.send(Command::PrefetchNext(None));
    assert!(!w.e.transitions.is_empty(), "not held");
    w.answer();
    assert!(w.e.pending.is_none() && w.e.next.is_none());
    for _ in 0..200 {
        w.turn();
    }
    let events = w.events();
    assert!(
        matches!(
            &events[..],
            [
                Event::Seeked { token: 1, .. },
                Event::StateChanged(PlayerState::Stopped),
                Event::TrackEnded { token: 1 },
            ]
        ),
        "{events:?}"
    );
}

#[test]
fn the_engine_goes_on_when_the_reopened_file_cannot_be_closed() {
    let mut w = Window::new("engine-stall-window-close");
    w.stall.cut(Op::Close);
    w.send(Command::Seek(Duration::from_millis(500)));
    assert!(!w.e.waiting());
    // Mends after 3 s, so that an engine that closes the file itself ends the test.
    let (done, waiting) = crossbeam_channel::bounded::<()>(1);
    let mender = std::thread::spawn({
        let stall = w.stall.clone();
        move || {
            if waiting.recv_timeout(Duration::from_secs(3)).is_err() {
                stall.mend();
            }
        }
    });
    let start = Instant::now();
    w.send(Command::Stop);
    let took = start.elapsed();
    done.send(()).unwrap();
    mender.join().unwrap();
    assert!(took < Duration::from_secs(2), "{took:?}");
    std::thread::sleep(CALL_WAIT);
    assert_eq!(w.e.released.stuck(CALL_WAIT), std::slice::from_ref(&w.a));
}

#[track_caller]
fn reported(events: &[Event], file: &Path) {
    assert!(
        matches!(
            events,
            [
                Event::StateChanged(PlayerState::Stopped),
                Event::LoadFailed { path, msg, play: false, token: 1 },
            ] if path == file && msg == NO_ANSWER
        ),
        "{events:?}"
    );
}

#[test]
fn a_seek_or_reopen_with_no_answer_for_10_s_is_reported() {
    let mut b = Behind::new("engine-stall-seek-deadline");
    b.play(20_000);
    b.stall.cut(Op::Seek);
    b.send(Command::Seek(Duration::from_secs(8)));
    b.events();
    let since = b.since();
    b.e.check_answer(since + OPEN_DEADLINE - Duration::from_secs(1));
    assert!(b.e.waiting());
    b.e.check_answer(since + OPEN_DEADLINE);
    reported(&b.events(), &b.a);
    assert!(b.e.cur.is_none() && !b.e.waiting());

    // The predecessor is reported, though its successor would play.
    let mut w = Window::new("engine-stall-reopen-deadline");
    w.hang(Op::Read);
    let since = w.e.reopening.as_ref().expect("reopen").since;
    w.e.check_answer(since + OPEN_DEADLINE - Duration::from_secs(1));
    assert!(w.e.waiting());
    w.e.check_answer(since + OPEN_DEADLINE);
    reported(&w.events(), &w.a);
    assert!(w.e.cur.is_none() && !w.e.waiting() && w.e.transitions.is_empty());
}

/// A seek into another link of a chained Ogg opens the file again, inside the decoder.
#[cfg(unix)]
#[test]
fn a_seek_into_another_link_returns_while_the_open_hangs() {
    let Some(path) = crate::audio::decoder::fixtures::chained_fixture(
        &[("libvorbis", 44100, "1"), ("libvorbis", 48000, "1")],
        "stall-chain.ogg",
    ) else {
        return;
    };
    let (mut e, events, _ring) = test_engine();
    e.load(path.clone(), true, ReplayGain::default(), 1);
    std::fs::remove_file(&path).unwrap();
    let made = std::process::Command::new("mkfifo")
        .arg(&path)
        .status()
        .is_ok_and(|s| s.success());
    if !made {
        return;
    }
    e.call_wait = CALL_WAIT;
    events.try_iter().for_each(drop);
    let (done, waiting) = crossbeam_channel::bounded::<()>(1);
    // Read and write: this open waits for nothing and releases the reader. After 3 s
    // without an answer it releases an engine that opens the file itself.
    let writer = std::thread::spawn({
        let path = path.clone();
        move || {
            let _ = waiting.recv_timeout(Duration::from_secs(3));
            std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(path)
                .unwrap()
        }
    });
    let start = Instant::now();
    e.handle(Command::Seek(Duration::from_millis(1500)));
    let took = start.elapsed();
    let out = e.waiting();
    done.send(()).unwrap();
    assert!(took < Duration::from_millis(500), "{took:?}");
    assert!(out, "the seek did not wait for the open");
    let a = e.answers().recv_timeout(Duration::from_secs(5));
    e.answered(Some(a.expect("late answer")));
    drop(writer.join().unwrap());
    let events: Vec<Event> = events.try_iter().collect();
    assert!(matches!(&events[..], [Event::Error { .. }]), "{events:?}");
}
