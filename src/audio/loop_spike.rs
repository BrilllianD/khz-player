//! PROTOTYPE, throwaway (yman 218): how to jump from B to A without a gap.
//! Run: `cargo run --release --example loop_spike -- <folder with files> <output folder>`
//! Compares a decoder that seeks back to A with replay of kept frames, sample by sample,
//! against one straight decode of the same file.

use std::path::Path;
use std::time::{Duration, Instant};

use super::SpeedMode;
use super::chain::Chain;
use super::decoder::Decoder;

fn at(frame: usize, rate: u32, half: bool) -> Duration {
    Duration::from_secs_f64((frame as f64 + if half { 0.5 } else { 0.0 }) / rate as f64)
}

fn take(d: &mut Decoder, frames: usize) -> Vec<f32> {
    let mut out = Vec::new();
    while out.len() < frames * 2 && d.next_frames(&mut out).unwrap() {}
    out.truncate(frames * 2);
    out
}

/// Shift (in frames) of `got` against `all[a..]`, with the largest difference in the first
/// 2048 frames and from there on.
fn compare(all: &[f32], a: usize, got: &[f32]) -> (i64, f32, f32) {
    let n = got.len() / 2;
    let diff = |s: i64, lo: usize, hi: usize| -> f32 {
        let from = (a as i64 + s) as usize * 2;
        (lo * 2..hi * 2).map(|i| (got[i] - all[from + i]).abs()).fold(0.0, f32::max)
    };
    let best = (-3000i64..=3000)
        .min_by(|x, y| diff(*x, n / 2, n / 2 + 1500).total_cmp(&diff(*y, n / 2, n / 2 + 1500)))
        .unwrap();
    (best, diff(best, 0, 2048), diff(best, 2048, n))
}

/// Rounds of `a..b`; `tail` holds the frames from `b` on, faded out over the start of the
/// next round. The length of a round stays `b - a`.
fn rounds(body: &[f32], tail: &[f32], n: usize) -> Vec<f32> {
    let mut out = Vec::new();
    for r in 0..n {
        let from = out.len();
        out.extend_from_slice(body);
        if r > 0 {
            let f = tail.len() / 2;
            for i in 0..f {
                let g = (i as f32 + 0.5) / f as f32;
                for c in 0..2 {
                    out[from + i * 2 + c] = body[i * 2 + c] * g + tail[i * 2 + c] * (1.0 - g);
                }
            }
        }
    }
    out
}

fn raw(path: &Path, s: &[f32]) {
    let b: Vec<u8> = s
        .chunks_exact(2)
        .flat_map(|f| ((f[0].clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes())
        .collect();
    std::fs::write(path, b).unwrap();
}

/// Does a seek work after the reader has met the end of the file?
fn after_end(f: &Path) {
    let mut d = Decoder::open(f).unwrap();
    let mut b = Vec::new();
    while d.next_frames(&mut b).unwrap() {}
    b.clear();
    let s = d.seek(Duration::from_secs(5)).map_err(|e| e.to_string());
    let r = d.next_frames(&mut b).map_err(|e| e.to_string());
    let s2 = d.seek(Duration::from_secs(5)).map_err(|e| e.to_string());
    let r2 = d.next_frames(&mut b).map_err(|e| e.to_string());
    println!("{:22} seek after end: {s:?} {r:?}; again: {s2:?} {r2:?}", f.file_name().unwrap().to_string_lossy());
}

pub fn run(dir: &Path, out: &Path) {
    let mut files: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).collect();
    files.sort();
    files.iter().for_each(|f| after_end(f));
    println!("== seek back to A against a straight decode");
    for f in &files {
        let name = f.file_name().unwrap().to_string_lossy().into_owned();
        let mut d = Decoder::open(f).unwrap();
        let rate = d.info.sample_rate;
        let mut all = Vec::new();
        while d.next_frames(&mut all).unwrap() {}
        let len = all.len() / 2;
        // A reader that has met the end is not used again, see `after_end`.
        d = Decoder::open(f).unwrap();
        for half in [false, true] {
            let mut shifts = Vec::new();
            let (mut head, mut rest) = (0f32, 0f32);
            let mut times = Vec::new();
            for k in 1..24 {
                // Uneven places, so that A never falls on a packet by chance.
                let a = (len / 25 * k + 137 * k + 41).min(len - 40000);
                let t = Instant::now();
                d.seek(at(a, rate, half)).unwrap();
                let mut got = take(&mut d, 1);
                times.push(t.elapsed().as_secs_f64() * 1e3);
                // `take` cut the first packet: read again for the comparison.
                d.seek(at(a, rate, half)).unwrap();
                got.clear();
                got.extend(take(&mut d, 16384));
                let (s, h, r) = compare(&all, a, &got);
                shifts.push(s);
                head = head.max(h);
                rest = rest.max(r);
            }
            let (lo, hi) = (shifts.iter().min().unwrap(), shifts.iter().max().unwrap());
            times.sort_by(f64::total_cmp);
            println!(
                "{name:22} {len:>9} fr half={half:5} shift {lo}..{hi} diff first2048 {head:.6} later {rest:.6} seek+first ms median {:.2} max {:.2}",
                times[times.len() / 2],
                times[times.len() - 1]
            );
        }
        let t = Instant::now();
        let mut two = Decoder::open(f).unwrap();
        two.seek(at(len / 2, rate, true)).unwrap();
        take(&mut two, 1);
        println!("{name:22} second decoder open+seek+first {:.2} ms", t.elapsed().as_secs_f64() * 1e3);
    }

    println!("== the same with a lead: seek to A minus the lead, drop the lead");
    for f in &files {
        let name = f.file_name().unwrap().to_string_lossy().into_owned();
        let mut d = Decoder::open(f).unwrap();
        let rate = d.info.sample_rate;
        let mut all = Vec::new();
        while d.next_frames(&mut all).unwrap() {}
        d = Decoder::open(f).unwrap();
        let len = all.len() / 2;
        for lead in [0usize, 2400, 4800, 9600] {
            let (mut shifts, mut head, mut rest, mut bad) = (Vec::new(), 0f32, 0f32, 0);
            for k in 1..24 {
                let a = (len / 25 * k + 137 * k + 41).min(len - 40000);
                d.seek(at(a - lead, rate, true)).unwrap();
                let got = take(&mut d, 16384 + lead);
                let (s, h, r) = compare(&all, a, &got[lead * 2..]);
                shifts.push(s);
                bad += (h > 0.001) as u32;
                head = head.max(h);
                rest = rest.max(r);
            }
            let (lo, hi) = (shifts.iter().min().unwrap(), shifts.iter().max().unwrap());
            println!("{name:22} lead {lead:>5} shift {lo}..{hi} first2048 {head:.6} later {rest:.6} starts off by more than 0.001: {bad} of 23");
        }
    }

    println!("== renders for ana.py (48 kHz mono s16)");
    for f in files.iter().filter(|f| f.to_string_lossy().contains("sine48")) {
        let name = f.file_stem().unwrap().to_string_lossy().into_owned();
        let ext = f.extension().unwrap().to_string_lossy().into_owned();
        let mut d = Decoder::open(f).unwrap();
        let mut all = Vec::new();
        while d.next_frames(&mut all).unwrap() {}
        d = Decoder::open(f).unwrap();
        let (a, b, fade) = (100_037usize, 145_091usize, 240usize);
        // Whole number of periods of 440 Hz: the only click left is one the method makes.
        let whole = a + 48000 / 440 * 0 + 1200 * 40;
        for (what, b, fade) in [("whole", whole, 0), ("any", b, 0), ("any-fade5ms", b, fade)] {
            let memory = rounds(&all[a * 2..b * 2], &all[b * 2..(b + fade) * 2], 10);
            raw(&out.join(format!("{name}-{ext}-memory-{what}.raw")), &memory);
            let mut seeks = Vec::new();
            let mut tail: Vec<f32> = Vec::new();
            for r in 0..10 {
                d.seek(at(a, 48000, true)).unwrap();
                let got = take(&mut d, b - a + fade);
                let body = &got[..(b - a) * 2];
                let two = rounds(body, &tail, if r == 0 { 1 } else { 2 });
                seeks.extend_from_slice(&two[two.len() - body.len()..]);
                tail = got[(b - a) * 2..].to_vec();
            }
            raw(&out.join(format!("{name}-{ext}-seek-{what}.raw")), &seeks);
            let d = memory.iter().zip(&seeks).map(|(x, y)| (x - y).abs()).fold(0f32, f32::max);
            println!("{name}.{ext} {what}: memory and seek differ by at most {d:.6}");
        }
    }

    println!("== marks: the chain is carried over each join, 2000 rounds of 4801 frames");
    for (in_rate, speed, mode) in [
        (48000, 1.0, SpeedMode::Varispeed),
        (44100, 1.0, SpeedMode::Varispeed),
        (44100, 1.25, SpeedMode::Varispeed),
        (48000, 0.8, SpeedMode::Tempo),
        (44100, 1.35, SpeedMode::Tempo),
    ] {
        let mut chain = Chain::new(in_rate, 48000, speed, mode).unwrap();
        let mut total = 0i64;
        let mut worst = 0f64;
        let mut max_ms = 0f64;
        let mut buf = Vec::new();
        for r in 1..=2000u32 {
            let mut body = vec![0.1f32; 4801 * 2];
            let t = Instant::now();
            chain.process(&mut body, 1.0, &mut buf).unwrap();
            max_ms = max_ms.max(t.elapsed().as_secs_f64() * 1e3);
            total += (buf.len() / 2) as i64;
            buf.clear();
            chain.finish();
            let mark = total + if chain.can_carry(in_rate) { chain.carry() } else { 0 };
            let want = r as f64 * 4801.0 * 48000.0 / in_rate as f64 / speed as f64;
            worst = worst.max((mark as f64 - want).abs());
        }
        println!("{in_rate} Hz x{speed} {mode:?}: worst mark error {worst:.2} frames, slowest round {max_ms:.2} ms");
    }
}
