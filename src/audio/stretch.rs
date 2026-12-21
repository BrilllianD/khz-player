//! Streaming stereo time-stretcher on top of Signalsmith Stretch; drops the
//! library's latency so output frame `j` corresponds to input frame `j * tempo`.

use signalsmith_stretch::Stretch;

pub struct Stretcher {
    inner: Stretch,
    channels: usize,
    tempo: f64,
    /// Input frames given to `inner`, real plus tail padding.
    fed: u64,
    /// Real input frames.
    real: u64,
    /// Frames taken from `inner`.
    raw: u64,
    /// Frames appended to the caller.
    out: u64,
    /// Output frames dropped to compensate the library latency.
    delay: u64,
    scratch: Vec<f32>,
    /// Zero padding fed at `finish`; kept to reuse its allocation.
    zeros: Vec<f32>,
    /// `finish`'s tail buffer; kept to reuse its allocation.
    tail: Vec<f32>,
}

impl Stretcher {
    /// Tempo 1.0, empty state. `channels` is 2 in the engine.
    pub fn new(channels: usize, rate: u32) -> Self {
        let mut st = Self {
            inner: Stretch::preset_default(channels as u32, rate),
            channels,
            tempo: 1.0,
            fed: 0,
            real: 0,
            raw: 0,
            out: 0,
            delay: 0,
            scratch: Vec::new(),
            zeros: Vec::new(),
            tail: Vec::new(),
        };
        st.reset();
        st
    }

    /// Sets the tempo (already snapped by the caller, `snap_speed`; no clamping
    /// here) and resets the stream like `reset`. Call before feeding the new
    /// tempo's input.
    pub fn set_tempo(&mut self, tempo: f32) {
        self.tempo = tempo as f64;
        debug_assert!(tempo.is_finite() && tempo > 0.0);
        self.reset();
    }

    /// Tempo used by the tests; the engine keeps its own copy.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn tempo(&self) -> f32 {
        self.tempo as f32
    }

    /// Appends stretched, delay-compensated frames for `input` (interleaved) to
    /// `out`.
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        if input.is_empty() {
            return;
        }
        self.real += (input.len() / self.channels) as u64;
        self.feed(input, out);
    }

    /// End of stream: appends the tail so that the total since the last reset is
    /// exactly `round(input_frames / tempo)` frames. Call `reset` before reuse.
    pub fn finish(&mut self, out: &mut Vec<f32>) {
        let expected = (self.real as f64 / self.tempo).round() as u64;
        let delivered = self.out;
        let pad = self.inner.input_latency()
            + (self.inner.output_latency() as f64 * self.tempo).ceil() as usize
            + 2;
        // Both buffers live on the struct so the once-per-track call reuses
        // their allocations instead of making two Vecs each time.
        let mut zeros = std::mem::take(&mut self.zeros);
        zeros.resize(pad * self.channels, 0.0);
        let mut tail = std::mem::take(&mut self.tail);
        tail.clear();
        self.feed(&zeros, &mut tail);
        let need = expected.saturating_sub(delivered) as usize;
        let take = need.min(tail.len() / self.channels);
        out.extend_from_slice(&tail[..take * self.channels]);
        self.out = delivered + take as u64;
        self.zeros = zeros;
        self.tail = tail;
        if self.out < expected {
            let missing = (expected - self.out) as usize;
            out.resize(out.len() + missing * self.channels, 0.0);
            self.out = expected;
        }
    }

    /// Clears all state, keeps the tempo: the next input behaves like on a new
    /// instance.
    pub fn reset(&mut self) {
        self.inner.reset();
        self.fed = 0;
        self.real = 0;
        self.raw = 0;
        self.out = 0;
        self.delay = self.inner.output_latency() as u64
            + (self.inner.input_latency() as f64 / self.tempo).round() as u64;
        self.scratch.clear();
    }

    /// Input frames held inside the stretcher at steady state: after any
    /// `process`, `round(out_frames * tempo) + latency_frames()` equals the input
    /// frames fed since the last reset within 2 frames (once more than
    /// `latency_frames()` were fed).
    /// Used by the tests that check the hold; the engine's mark uses its counters.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn latency_frames(&self) -> usize {
        (self.delay as f64 * self.tempo).round() as usize
    }

    /// Feeds `input` to `inner` and appends the output frames past `delay`.
    fn feed(&mut self, input: &[f32], out: &mut Vec<f32>) {
        self.fed += (input.len() / self.channels) as u64;
        let target = (self.fed as f64 / self.tempo).floor() as u64;
        let frames = target.saturating_sub(self.raw) as usize;
        if frames == 0 {
            // Too little input for one output frame: keep it in the library.
            self.inner.process(input, &mut []);
            return;
        }
        self.scratch.resize(frames * self.channels, 0.0);
        self.inner.process(input, &mut self.scratch);
        let before = self.raw;
        self.raw += frames as u64;
        let skip = self.delay.saturating_sub(before).min(frames as u64) as usize;
        out.extend_from_slice(&self.scratch[skip * self.channels..]);
        self.out += (frames - skip) as u64;
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use realfft::RealFftPlanner;

    const RATE: u32 = 48000;
    const FFT_LEN: usize = 8192;

    /// Stereo sine at `freq`, amplitude 0.5.
    pub(crate) fn sine(freq: f32, frames: usize, rate: u32) -> Vec<f32> {
        let mut input = Vec::with_capacity(frames * 2);
        for n in 0..frames {
            let s = (2.0 * std::f32::consts::PI * freq * n as f32 / rate as f32).sin() * 0.5;
            input.push(s);
            input.push(s);
        }
        input
    }

    /// Index of the strongest FFT bin (bins 1..) of the middle `FFT_LEN` frames.
    pub(crate) fn peak_bin(left: &[f32]) -> usize {
        let start = (left.len() - FFT_LEN) / 2;
        let mut planner = RealFftPlanner::<f32>::new();
        let r2c = planner.plan_fft_forward(FFT_LEN);
        let mut input = r2c.make_input_vec();
        for (n, sample) in left[start..start + FFT_LEN].iter().enumerate() {
            let hann =
                0.5 - 0.5 * (2.0 * std::f32::consts::PI * n as f32 / (FFT_LEN - 1) as f32).cos();
            input[n] = sample * hann;
        }
        let mut output = r2c.make_output_vec();
        r2c.process(&mut input, &mut output).unwrap();
        output
            .iter()
            .enumerate()
            .skip(1)
            .max_by(|a, b| {
                (a.1.re * a.1.re + a.1.im * a.1.im).total_cmp(&(b.1.re * b.1.re + b.1.im * b.1.im))
            })
            .unwrap()
            .0
    }

    /// Feeds `input` in 1152-frame chunks, then `finish`.
    fn run(st: &mut Stretcher, input: &[f32]) -> Vec<f32> {
        let mut out = Vec::new();
        for piece in input.chunks(1152 * 2) {
            st.process(piece, &mut out);
        }
        st.finish(&mut out);
        out
    }

    #[test]
    fn tempo_keeps_pitch_and_scales_length() {
        let frames = 2 * RATE as usize;
        let input = sine(440.0, frames, RATE);
        let input_peak = peak_bin(&input.iter().step_by(2).copied().collect::<Vec<_>>());
        for tempo in [0.5f32, 1.0, 1.5, 2.0] {
            let mut st = Stretcher::new(2, RATE);
            st.set_tempo(tempo);
            let out = run(&mut st, &input);
            let expected = (frames as f64 / tempo as f64).round() as usize;
            assert!(
                out.len() / 2 == expected || out.len() / 2 + 1 == expected,
                "tempo {tempo}: {} frames, expected {expected}",
                out.len() / 2
            );
            let left: Vec<f32> = out.iter().step_by(2).copied().collect();
            let peak = peak_bin(&left);
            assert!(
                peak.abs_diff(input_peak) <= 1,
                "tempo {tempo}: peak bin {peak} vs {input_peak}"
            );
        }
    }

    #[test]
    fn onset_is_aligned() {
        let mut input = vec![0.0; RATE as usize];
        input.extend_from_slice(&sine(440.0, (RATE * 3 / 2) as usize, RATE));
        let mut st = Stretcher::new(2, RATE);
        st.set_tempo(1.5);
        let out = run(&mut st, &input);
        let left: Vec<f32> = out.iter().step_by(2).copied().collect();
        let onset = left.iter().position(|x| x.abs() > 0.25).unwrap();
        let expected = (RATE as usize / 2) * 2 / 3;
        assert!(
            onset.abs_diff(expected) <= 480,
            "onset {onset}, expected {expected}"
        );
    }

    #[test]
    fn reset_restarts_like_new() {
        let input = sine(440.0, RATE as usize, RATE);
        let mut fresh = Stretcher::new(2, RATE);
        fresh.set_tempo(1.5);
        let a = run(&mut fresh, &input);
        let mut used = Stretcher::new(2, RATE);
        used.set_tempo(1.5);
        used.process(&vec![0.25f32; 5000 * 2], &mut Vec::new());
        used.reset();
        let b = run(&mut used, &input);
        assert_eq!(b.len(), a.len());
        let max = a
            .iter()
            .zip(&b)
            .map(|(x, y)| (x - y).abs())
            .fold(0.0f32, f32::max);
        assert!(max < 1e-4, "max difference {max}");
    }

    #[test]
    fn latency_matches_held_input() {
        let input = sine(440.0, 2 * RATE as usize, RATE);
        let mut st = Stretcher::new(2, RATE);
        st.set_tempo(1.5);
        assert_eq!(st.tempo(), 1.5);
        let mut out = Vec::new();
        let mut real = 0usize;
        for piece in input.chunks(1152 * 2) {
            st.process(piece, &mut out);
            real += piece.len() / 2;
            let latency = st.latency_frames();
            if real > latency {
                let held = (out.len() as f64 / 2.0 * 1.5).round() as usize + latency;
                assert!(
                    held.abs_diff(real) <= 2,
                    "real {real}, out {} frames, latency {latency}, held {held}",
                    out.len() / 2
                );
            }
        }
    }

    #[test]
    fn finish_reuses_its_buffers() {
        let input = sine(440.0, RATE as usize, RATE);
        let mut st = Stretcher::new(2, RATE);
        st.set_tempo(1.5);
        let mut out = Vec::new();
        for piece in input.chunks(1152 * 2) {
            st.process(piece, &mut out);
        }
        st.finish(&mut out);
        assert!(
            st.zeros.capacity() > 0,
            "finish did not keep the zeros buffer"
        );
        assert!(
            st.tail.capacity() > 0,
            "finish did not keep the tail buffer"
        );
        let zeros = (st.zeros.capacity(), st.zeros.as_ptr());
        let tail = (st.tail.capacity(), st.tail.as_ptr());

        st.reset();
        let mut out = Vec::new();
        for piece in input.chunks(1152 * 2) {
            st.process(piece, &mut out);
        }
        st.finish(&mut out);
        assert_eq!((st.zeros.capacity(), st.zeros.as_ptr()), zeros);
        assert_eq!((st.tail.capacity(), st.tail.as_ptr()), tail);
    }

    #[test]
    #[ignore]
    fn throughput() {
        let input = sine(440.0, 30 * RATE as usize, RATE);
        let mut st = Stretcher::new(2, RATE);
        st.set_tempo(1.5);
        let start = std::time::Instant::now();
        let out = run(&mut st, &input);
        let elapsed = start.elapsed();
        println!(
            "30 s at tempo 1.5: {:?} ({} frames)",
            elapsed,
            out.len() / 2
        );
        assert!(elapsed.as_secs_f64() < 3.0, "took {elapsed:?}");
    }
}
