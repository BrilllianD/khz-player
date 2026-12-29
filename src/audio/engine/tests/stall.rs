//! A source that stops answering on demand, as a file on a dead mount does (yman 262).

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
}

#[derive(Default)]
struct StallState {
    /// The kind of call that does not return.
    cut: Option<Op>,
    /// The guard is gone: no later cut holds anything.
    retired: bool,
    /// Calls held right now.
    held: usize,
    reads: usize,
    seeks: usize,
    opens: usize,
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

    pub(super) fn mend(&self) {
        self.0.0.lock().unwrap().cut = None;
        self.0.1.notify_all();
    }

    /// True while a call is held.
    pub(super) fn stuck(&self) -> bool {
        self.0.0.lock().unwrap().held > 0
    }

    /// Every read and seek goes through here.
    fn pass(&self, op: Op) {
        let (state, mended) = &*self.0;
        let mut s = state.lock().unwrap();
        match op {
            Op::Read => s.reads += 1,
            Op::Seek => s.seeks += 1,
        }
        if s.cut == Some(op) {
            s.held += 1;
            s = mended.wait_while(s, |s| s.cut == Some(op)).unwrap();
            s.held -= 1;
        }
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

impl Read for StallSource {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.stall.pass(Op::Read);
        self.cur.read(buf)
    }
}

impl Seek for StallSource {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.stall.pass(Op::Seek);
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
                e.cur.as_mut().unwrap().decoder = open_stalling(&a).unwrap();
            }
            let before = stall.count(during);
            if let Some(op) = cut {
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
#[ignore = "yman 262"]
fn a_pick_loads_while_a_read_hangs() {
    let dir = crate::config::test_dir("engine-stall-fill");
    pick_beside(&dir, During::Fill, Some(Op::Read));
}

#[test]
#[ignore = "yman 262"]
fn a_pick_loads_while_a_seek_hangs() {
    let dir = crate::config::test_dir("engine-stall-seek");
    pick_beside(&dir, During::Seek, Some(Op::Seek));
}

#[test]
#[ignore = "yman 262"]
fn a_pick_loads_while_the_reopen_hangs() {
    let dir = crate::config::test_dir("engine-stall-reopen");
    pick_beside(&dir, During::Reopen, Some(Op::Read));
}

/// The same through `run`: a named pipe whose writer stays open and sends no more.
#[cfg(unix)]
#[test]
#[ignore = "yman 262"]
fn run_takes_a_pick_while_a_pipe_read_hangs() {
    use std::io::{ErrorKind, Write};
    use std::os::unix::fs::OpenOptionsExt;

    let dir = crate::config::test_dir("engine-stall-pipe");
    let [pipe, full, c] = ["pipe.wav", "full.wav", "c.wav"].map(|n| dir.join(n));
    let made = std::process::Command::new("mkfifo")
        .arg(&pipe)
        .status()
        .is_ok_and(|s| s.success());
    if !made {
        return;
    }
    write_wav(&full, 8000 * 60);
    write_wav(&c, 8000 * 4);
    let load = |path: &Path, token| Command::Load {
        path: path.to_path_buf(),
        play: true,
        gain: ReplayGain::default(),
        token,
    };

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
    let bytes = std::fs::read(&full).unwrap();
    let mut rest = &bytes[..100_000];
    let deadline = Instant::now() + Duration::from_secs(5);
    while !rest.is_empty() {
        assert!(
            Instant::now() < deadline,
            "the engine left {} bytes unwritable for 5 s",
            rest.len()
        );
        match writer.write(rest) {
            Ok(n) => rest = &rest[n..],
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(e) => panic!("write to the pipe: {e}"),
        }
    }
    wait_for(
        &t.events,
        |e| matches!(e, Event::Loaded { token: 1, .. }),
        5,
    );
    let seen = std::cell::Cell::new((Duration::ZERO, Instant::now()));
    wait_until(
        || {
            let pos = t.pos();
            if pos != seen.get().0 {
                seen.set((pos, Instant::now()));
            }
            pos > Duration::ZERO && seen.get().1.elapsed() >= Duration::from_millis(200)
        },
        10,
    );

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
