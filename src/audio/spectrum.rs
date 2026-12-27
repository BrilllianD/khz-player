//! UI-side spectrum analyzer fed by the callback tap.

use std::sync::Arc;

use realfft::num_complex::Complex;
use realfft::{RealFftPlanner, RealToComplex};

pub const BARS: usize = 20;
const N: usize = 2048;
const F_MIN: f32 = 50.0;
const F_MAX: f32 = 16000.0;
const DB_FLOOR: f32 = -60.0;
/// Music falls off ~3-5 dB per octave, which pins the bass bars and leaves the
/// treble low. Tilt by this much per octave around 1 kHz (pink noise reads flat).
const TILT_DB_PER_OCT: f32 = 3.0;
/// Fall speeds in units per second (bars are 0..1).
const BAR_FALL: f32 = 2.4;
const PEAK_FALL: f32 = 0.6;
const PEAK_HOLD: f32 = 0.5;
/// Seconds without samples after which the source counts as silent.
const STALL: f32 = 0.15;

pub struct Spectrum {
    fft: Arc<dyn RealToComplex<f32>>,
    window: Vec<f32>,
    history: Vec<f32>,
    write: usize,
    input: Vec<f32>,
    output: Vec<Complex<f32>>,
    scratch: Vec<Complex<f32>>,
    edges: [usize; BARS + 1],
    /// `tilt_db(k)` per bar.
    tilt: [f32; BARS],
    rate: u32,
    pub bars: [f32; BARS],
    pub peaks: [f32; BARS],
    hold: [f32; BARS],
    fresh: bool,
    /// Seconds of `update` since samples last came.
    quiet: f32,
}

/// Level correction for bar `k`, taken at the band's geometric center.
fn tilt_db(k: usize) -> f32 {
    let center = F_MIN * (F_MAX / F_MIN).powf((k as f32 + 0.5) / BARS as f32);
    TILT_DB_PER_OCT * (center / 1000.0).log2()
}

impl Spectrum {
    pub fn new(rate: u32) -> Self {
        let fft = RealFftPlanner::<f32>::new().plan_fft_forward(N);
        let window = (0..N)
            .map(|i| {
                let x = std::f32::consts::PI * 2.0 * i as f32 / (N - 1) as f32;
                0.5 - 0.5 * x.cos()
            })
            .collect();
        let output = fft.make_output_vec();
        let scratch = fft.make_scratch_vec();
        let mut s = Self {
            fft,
            window,
            history: vec![0.0; N],
            write: 0,
            input: vec![0.0; N],
            output,
            scratch,
            edges: [0; BARS + 1],
            tilt: std::array::from_fn(tilt_db),
            rate,
            bars: [0.0; BARS],
            peaks: [0.0; BARS],
            hold: [0.0; BARS],
            fresh: false,
            quiet: 0.0,
        };
        s.compute_edges();
        s
    }

    fn compute_edges(&mut self) {
        let max_bin = N / 2;
        let ratio = F_MAX / F_MIN;
        let mut prev = 0;
        for k in 0..=BARS {
            let f = F_MIN * ratio.powf(k as f32 / BARS as f32);
            let bin = (f * N as f32 / self.rate.max(1) as f32).round() as usize;
            let edge = bin.max(prev + 1).min(max_bin);
            self.edges[k] = edge;
            prev = edge;
        }
    }

    /// Pulls new samples from the tap.
    pub fn feed(&mut self, tap: &mut rtrb::Consumer<f32>) {
        let n = tap.slots();
        if n == 0 {
            return;
        }
        if let Ok(chunk) = tap.read_chunk(n) {
            let (a, b) = chunk.as_slices();
            for &s in a.iter().chain(b) {
                self.history[self.write] = s;
                self.write = (self.write + 1) % N;
            }
            chunk.commit_all();
            self.fresh = true;
            self.quiet = 0.0;
        }
    }

    /// Last `n` (at most N) mono samples, oldest first.
    pub fn recent(&self, n: usize) -> impl Iterator<Item = f32> + '_ {
        let n = n.min(N);
        (0..n).map(move |i| self.history[(self.write + N - n + i) % N])
    }

    /// Drops buffered samples so the scope and the next FFT start from silence.
    pub fn clear_samples(&mut self) {
        self.history.fill(0.0);
        self.fresh = false;
    }

    /// Advances the animation by `dt` seconds. `active` is false when nothing plays,
    /// in which case bars just decay. So do they, and `recent` goes flat, once no samples
    /// have come for `STALL`, as while a file opens.
    pub fn update(&mut self, dt: f32, active: bool) {
        self.quiet += dt;
        if self.quiet >= STALL {
            self.clear_samples();
        }
        let mut target = [0.0f32; BARS];
        if active && self.fresh {
            self.fresh = false;
            for i in 0..N {
                self.input[i] = self.history[(self.write + i) % N] * self.window[i];
            }
            if self
                .fft
                .process_with_scratch(&mut self.input, &mut self.output, &mut self.scratch)
                .is_ok()
            {
                // A full-scale sine through a Hann window peaks at N/4.
                let norm = 4.0 / N as f32;
                for (k, t) in target.iter_mut().enumerate() {
                    let lo = self.edges[k];
                    let hi = self.edges[k + 1].max(lo + 1);
                    let peak_sqr = self.output[lo..hi.min(self.output.len())]
                        .iter()
                        .map(|c| c.norm_sqr())
                        .fold(0.0f32, f32::max);
                    let mag = peak_sqr.sqrt() * norm;
                    let db = 20.0 * mag.max(1e-9).log10() + self.tilt[k];
                    *t = ((db - DB_FLOOR) / -DB_FLOOR).clamp(0.0, 1.0);
                }
            }
        } else if active && self.quiet < STALL {
            // No new samples this frame: keep the bars where they are.
            target = self.bars;
        }
        for (k, &t) in target.iter().enumerate() {
            if t >= self.bars[k] {
                self.bars[k] = t;
            } else {
                self.bars[k] = (self.bars[k] - BAR_FALL * dt).max(t).max(0.0);
            }
            if self.bars[k] >= self.peaks[k] {
                self.peaks[k] = self.bars[k];
                self.hold[k] = PEAK_HOLD;
            } else if self.hold[k] > 0.0 {
                self.hold[k] -= dt;
            } else {
                self.peaks[k] = (self.peaks[k] - PEAK_FALL * dt).max(self.bars[k]);
            }
        }
    }

    pub fn is_idle(&self) -> bool {
        self.bars.iter().chain(&self.peaks).all(|&v| v <= 0.001)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_check_edges_unchanged_at_44k_and_48k() {
        // Frozen on purpose: verbatim copy of the 12e6ad5 `compute_edges` loop.
        #[allow(clippy::needless_range_loop)]
        fn head_edges(rate: u32) -> [usize; BARS + 1] {
            let mut edges = [0; BARS + 1];
            let max_bin = N / 2;
            let ratio = F_MAX / F_MIN;
            for k in 0..=BARS {
                let f = F_MIN * ratio.powf(k as f32 / BARS as f32);
                let bin = (f * N as f32 / rate.max(1) as f32).round() as usize;
                edges[k] = bin.clamp(1, max_bin);
            }
            edges
        }
        for rate in [44100, 48000] {
            let edges = Spectrum::new(rate).edges;
            assert_eq!(edges, head_edges(rate), "rate {rate}");
            assert!(
                edges.windows(2).all(|w| w[0] < w[1]),
                "rate {rate}: {edges:?}"
            );
        }
    }

    #[test]
    fn recent_returns_latest_oldest_first() {
        let mut s = Spectrum::new(48000);
        let (mut tx, mut rx) = rtrb::RingBuffer::new(4096);
        for i in 0..N + 3 {
            tx.push(i as f32).unwrap();
        }
        s.feed(&mut rx);
        let last: Vec<f32> = s.recent(3).collect();
        let n = N as f32;
        assert_eq!(last, vec![n + 0.0, n + 1.0, n + 2.0]);
        assert_eq!(s.recent(10_000).count(), N);
    }

    #[test]
    fn clear_samples_zeroes_history() {
        let mut s = Spectrum::new(48000);
        let (mut tx, mut rx) = rtrb::RingBuffer::new(4096);
        for i in 0..N + 3 {
            tx.push(i as f32 + 1.0).unwrap();
        }
        s.feed(&mut rx);
        s.clear_samples();
        assert!(s.recent(N).all(|v| v == 0.0));
        s.update(0.033, true);
        assert!(s.bars.iter().all(|&b| b == 0.0));
    }

    fn with_sine(freq: f32, amp: f32, rate: u32) -> Spectrum {
        let mut s = Spectrum::new(rate);
        let (mut tx, mut rx) = rtrb::RingBuffer::new(4096);
        for i in 0..N {
            let v = (2.0 * std::f32::consts::PI * freq * i as f32 / rate as f32).sin() * amp;
            tx.push(v).unwrap();
        }
        s.feed(&mut rx);
        s.update(0.033, true);
        s
    }

    #[test]
    fn sine_lights_the_right_band() {
        const MIN: f32 = 0.5;
        for rate in [44100u32, 48000] {
            for k in [3usize, 10, 17] {
                let edges = Spectrum::new(rate).edges;
                let b = (edges[k] + edges[k + 1]) / 2;
                let freq = b as f32 * rate as f32 / N as f32;
                let s = with_sine(freq, 0.25, rate);
                let loudest = (0..BARS)
                    .max_by(|&x, &y| s.bars[x].total_cmp(&s.bars[y]))
                    .unwrap();
                assert_eq!(loudest, k, "rate {rate}, k {k}, bars {:?}", s.bars);
                assert!(
                    s.bars[loudest] > MIN,
                    "rate {rate}, k {k}, level {}",
                    s.bars[loudest]
                );
            }
        }
    }

    #[test]
    fn edges_strictly_increase_at_high_rates() {
        for rate in [96000u32, 192000] {
            let s = Spectrum::new(rate);
            assert!(
                s.edges.windows(2).all(|w| w[0] < w[1]),
                "{rate}: {:?}",
                s.edges
            );
            assert!(s.edges[BARS] <= N / 2, "{rate}");
        }
    }

    #[test]
    fn loud_bass_does_not_pin() {
        // -6 dBFS at 60 Hz is ordinary for a modern master's kick.
        let s = with_sine(60.0, 0.5, 48000);
        let top = s.bars.iter().copied().fold(0.0f32, f32::max);
        assert!(top > 0.5 && top < 0.8, "{top}");
    }

    #[test]
    fn a_long_gap_lets_the_bars_fall_and_the_scope_go_flat() {
        let mut s = with_sine(1000.0, 0.25, 48000);
        let lit = s.bars;
        // A short gap holds both.
        for _ in 0..3 {
            s.update(0.033, true);
        }
        assert_eq!(s.bars, lit);
        assert!(s.recent(N).any(|v| v != 0.0));
        for _ in 0..100 {
            s.update(0.033, true);
        }
        assert!(s.is_idle(), "{:?}", s.bars);
        assert!(s.recent(N).all(|v| v == 0.0));

        // Samples that come back light them again.
        let (mut tx, mut rx) = rtrb::RingBuffer::new(4096);
        for i in 0..N {
            tx.push((i as f32 * 0.13).sin() * 0.25).unwrap();
        }
        s.feed(&mut rx);
        s.update(0.033, true);
        assert!(!s.is_idle());
    }

    /// The scope does not run the FFT, so its samples go flat without `active`.
    #[test]
    fn a_long_gap_flattens_the_scope() {
        let mut s = with_sine(1000.0, 0.25, 48000);
        for _ in 0..10 {
            s.update(0.033, false);
        }
        assert!(s.recent(N).all(|v| v == 0.0));
    }

    #[test]
    fn decays_when_inactive() {
        let mut s = Spectrum::new(48000);
        s.bars = [1.0; BARS];
        s.peaks = [1.0; BARS];
        for _ in 0..100 {
            s.update(0.033, false);
        }
        assert!(s.is_idle());
    }
}
