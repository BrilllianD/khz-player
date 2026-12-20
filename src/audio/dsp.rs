//! Realtime-safe DSP: 10-band peaking equalizer, preamp, volume and balance.
//! Nothing here allocates after construction.

use crate::config::{BANDS, in_range};

pub const BAND_FREQS: [f32; BANDS] = [
    60.0, 170.0, 310.0, 600.0, 1000.0, 3000.0, 6000.0, 12000.0, 14000.0, 16000.0,
];
pub const BAND_LABELS: [&str; BANDS] = [
    "60", "170", "310", "600", "1K", "3K", "6K", "12K", "14K", "16K",
];
const Q: f64 = 1.2;
const SMOOTH_BLOCK: usize = 64;
const SMOOTH_COEF: f32 = 0.15;
const EPS: f32 = 0.01;

#[derive(Debug, Clone, Copy, Default)]
pub struct Coeffs {
    pub b0: f64,
    pub b1: f64,
    pub b2: f64,
    pub a1: f64,
    pub a2: f64,
}

impl Coeffs {
    pub const UNITY: Coeffs = Coeffs {
        b0: 1.0,
        b1: 0.0,
        b2: 0.0,
        a1: 0.0,
        a2: 0.0,
    };

    /// RBJ cookbook peaking EQ, normalized by a0. A band above 0.45·fs cannot be placed and is
    /// bypassed.
    pub fn peaking(f0: f64, gain_db: f64, q: f64, fs: f64) -> Self {
        if f0 > fs * 0.45 {
            return Coeffs::UNITY;
        }
        let a = 10f64.powf(gain_db / 40.0);
        let w0 = 2.0 * std::f64::consts::PI * f0 / fs;
        let alpha = w0.sin() / (2.0 * q);
        let cw = w0.cos();
        let a0 = 1.0 + alpha / a;
        Coeffs {
            b0: (1.0 + alpha * a) / a0,
            b1: (-2.0 * cw) / a0,
            b2: (1.0 - alpha * a) / a0,
            a1: (-2.0 * cw) / a0,
            a2: (1.0 - alpha / a) / a0,
        }
    }

    /// Magnitude response at `f` (used by tests).
    #[cfg(test)]
    pub fn magnitude(&self, f: f64, fs: f64) -> f64 {
        use std::f64::consts::PI;
        let w = 2.0 * PI * f / fs;
        let (c1, s1) = (w.cos(), w.sin());
        let (c2, s2) = ((2.0 * w).cos(), (2.0 * w).sin());
        let nr = self.b0 + self.b1 * c1 + self.b2 * c2;
        let ni = -(self.b1 * s1 + self.b2 * s2);
        let dr = 1.0 + self.a1 * c1 + self.a2 * c2;
        let di = -(self.a1 * s1 + self.a2 * s2);
        ((nr * nr + ni * ni) / (dr * dr + di * di)).sqrt()
    }
}

/// Transposed direct form II biquad with stereo state.
#[derive(Debug, Clone, Copy)]
struct Biquad {
    c: Coeffs,
    z1: [f64; 2],
    z2: [f64; 2],
}

impl Biquad {
    const UNITY: Biquad = Biquad {
        c: Coeffs::UNITY,
        z1: [0.0; 2],
        z2: [0.0; 2],
    };

    #[inline]
    fn process(&mut self, ch: usize, x: f64) -> f64 {
        let c = &self.c;
        let y = c.b0 * x + self.z1[ch];
        self.z1[ch] = c.b1 * x - c.a1 * y + self.z2[ch];
        self.z2[ch] = c.b2 * x - c.a2 * y;
        y
    }

    /// Zeroes state that decayed toward the subnormal range, and drops non-finite
    /// state left by a NaN or Inf sample.
    fn flush_tiny(&mut self) {
        for z in self.z1.iter_mut().chain(self.z2.iter_mut()) {
            if !z.is_finite() || z.abs() < 1e-30 {
                *z = 0.0;
            }
        }
    }
}

/// Target parameters, written by the UI through atomics and copied in each callback.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EqParams {
    pub enabled: bool,
    pub preamp_db: f32,
    pub bands_db: [f32; BANDS],
}

impl Default for EqParams {
    fn default() -> Self {
        Self {
            enabled: false,
            preamp_db: 0.0,
            bands_db: [0.0; BANDS],
        }
    }
}

pub struct Equalizer {
    fs: f64,
    filters: [Biquad; BANDS],
    cur_db: [f32; BANDS],
    cur_preamp_db: f32,
    /// Linear gain for `cur_preamp_db`, updated with it.
    pre_gain: f64,
    counter: usize,
}

impl Equalizer {
    pub fn new(fs: f64) -> Self {
        Self {
            fs,
            filters: [Biquad::UNITY; BANDS],
            cur_db: [0.0; BANDS],
            cur_preamp_db: 0.0,
            pre_gain: 1.0,
            counter: 0,
        }
    }

    /// Drops the filter history, e.g. after the ring was flushed. Gains stay.
    pub fn reset(&mut self) {
        for f in &mut self.filters {
            f.z1 = [0.0; 2];
            f.z2 = [0.0; 2];
        }
    }

    /// Disabling ramps every band to 0 dB, so toggling never clicks.
    fn targets(p: &EqParams) -> ([f32; BANDS], f32) {
        if p.enabled {
            (p.bands_db, p.preamp_db)
        } else {
            ([0.0; BANDS], 0.0)
        }
    }

    fn smooth(&mut self, p: &EqParams) {
        let (bands, preamp) = Self::targets(p);
        for (i, &target) in bands.iter().enumerate() {
            let cur = self.cur_db[i];
            if cur == target {
                continue;
            }
            let next = cur + (target - cur) * SMOOTH_COEF;
            let next = if (target - next).abs() <= EPS {
                target
            } else {
                next
            };
            self.cur_db[i] = next;
            let f = &mut self.filters[i];
            if next == 0.0 {
                // Band is bypassed from now on; drop its state so re-enabling starts clean.
                *f = Biquad::UNITY;
            } else {
                f.c = Coeffs::peaking(BAND_FREQS[i] as f64, next as f64, Q, self.fs);
            }
        }
        let d = preamp - self.cur_preamp_db;
        self.cur_preamp_db = if d.abs() > EPS {
            self.cur_preamp_db + d * SMOOTH_COEF
        } else {
            preamp
        };
        self.pre_gain = 10f64.powf(self.cur_preamp_db as f64 / 20.0);
    }

    fn is_flat(&self) -> bool {
        self.cur_preamp_db == 0.0 && self.cur_db.iter().all(|&g| g == 0.0)
    }

    /// Processes interleaved stereo in place.
    pub fn process(&mut self, buf: &mut [f32], p: &EqParams) {
        let (bands, preamp) = Self::targets(p);
        if self.is_flat() && preamp == 0.0 && bands.iter().all(|&g| g == 0.0) {
            return;
        }
        for frame in buf.as_chunks_mut::<2>().0 {
            if self.counter == 0 {
                self.smooth(p);
            }
            self.counter = (self.counter + 1) % SMOOTH_BLOCK;
            let pre = self.pre_gain;
            for (ch, s) in frame.iter_mut().enumerate() {
                let mut x = *s as f64 * pre;
                for (i, f) in self.filters.iter_mut().enumerate() {
                    if self.cur_db[i] != 0.0 {
                        x = f.process(ch, x);
                    }
                }
                *s = x as f32;
            }
        }
        // In silence the state decays into subnormals, where every multiply
        // costs ~100x on x86 exactly when the CPU should idle. Once per block.
        for (f, &db) in self.filters.iter_mut().zip(&self.cur_db) {
            if db != 0.0 {
                f.flush_tiny();
            }
        }
    }
}

const VOLUME_RANGE_DB: f32 = 50.0;

/// Linear left/right gains from volume (0..1 on a 50 dB taper, 0 is silent)
/// and balance (-1..1). Non-finite volume is silent, non-finite balance is centre.
pub fn channel_gains(volume: f32, balance: f32) -> (f32, f32) {
    let v = in_range(volume, 0.0, 1.0, 0.0);
    let v = if v <= 0.0 {
        0.0
    } else {
        10f32.powf(VOLUME_RANGE_DB * (v - 1.0) / 20.0)
    };
    let b = in_range(balance, -1.0, 1.0, 0.0);
    (v * (1.0 - b).min(1.0), v * (1.0 + b).min(1.0))
}

/// Moves `cur` toward `target` by at most `step`, landing exactly on `target`.
/// A non-finite target leaves `cur` unchanged.
pub fn approach(cur: f32, target: f32, step: f32) -> f32 {
    if !target.is_finite() {
        return cur;
    }
    if cur < target {
        (cur + step).min(target)
    } else {
        (cur - step).max(target)
    }
}

/// Level above which `soft_clip` starts bending the signal.
const CLIP_KNEE: f32 = 0.9;

/// Identity up to the knee, then a tanh curve that approaches 1.0. Continuous,
/// monotonic and bounded by 1.0, so overs from EQ boost round off instead of
/// cracking against a hard clamp.
pub fn soft_clip(x: f32) -> f32 {
    let a = x.abs();
    if a <= CLIP_KNEE {
        return x;
    }
    let room = 1.0 - CLIP_KNEE;
    (CLIP_KNEE + room * ((a - CLIP_KNEE) / room).tanh()).copysign(x)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_check_coeffs_unchanged_at_44k_and_48k() {
        // Frozen on purpose: verbatim copy of the 12e6ad5 `Coeffs::peaking` body.
        fn head_peaking(f0: f64, gain_db: f64, q: f64, fs: f64) -> Coeffs {
            let f0 = f0.min(fs * 0.45);
            let a = 10f64.powf(gain_db / 40.0);
            let w0 = 2.0 * std::f64::consts::PI * f0 / fs;
            let alpha = w0.sin() / (2.0 * q);
            let cw = w0.cos();
            let a0 = 1.0 + alpha / a;
            Coeffs {
                b0: (1.0 + alpha * a) / a0,
                b1: (-2.0 * cw) / a0,
                b2: (1.0 - alpha * a) / a0,
                a1: (-2.0 * cw) / a0,
                a2: (1.0 - alpha / a) / a0,
            }
        }
        for fs in [44100.0, 48000.0] {
            for (band, &f0) in BAND_FREQS.iter().enumerate() {
                for gain_db in [-12.0, -6.0, 0.5, 6.0, 12.0] {
                    let got = Coeffs::peaking(f0 as f64, gain_db, Q, fs);
                    let want = head_peaking(f0 as f64, gain_db, Q, fs);
                    let ctx = format!("fs {fs} band {band} gain {gain_db}");
                    assert!(got.b0 == want.b0, "b0 {ctx}");
                    assert!(got.b1 == want.b1, "b1 {ctx}");
                    assert!(got.b2 == want.b2, "b2 {ctx}");
                    assert!(got.a1 == want.a1, "a1 {ctx}");
                    assert!(got.a2 == want.a2, "a2 {ctx}");
                }
            }
        }
    }

    /// Interleaved stereo sine, `frames` frames long.
    fn sine(frames: usize, amp: f32) -> Vec<f32> {
        (0..frames * 2)
            .map(|i| ((i / 2) as f32 * 0.05).sin() * amp)
            .collect()
    }

    /// All bands at +12 dB, enabled.
    fn boost(preamp_db: f32) -> EqParams {
        EqParams {
            enabled: true,
            preamp_db,
            bands_db: [12.0; BANDS],
        }
    }

    #[test]
    fn zero_gain_is_unity() {
        let c = Coeffs::peaking(1000.0, 0.0, Q, 48000.0);
        for f in [50.0, 1000.0, 10000.0] {
            assert!((c.magnitude(f, 48000.0) - 1.0).abs() < 1e-9);
        }
    }

    #[test]
    fn peak_gain_at_center() {
        for &g in &[12.0, -12.0, 6.0] {
            let c = Coeffs::peaking(1000.0, g, Q, 48000.0);
            let db = 20.0 * c.magnitude(1000.0, 48000.0).log10();
            assert!((db - g).abs() < 0.01, "{db} vs {g}");
            let far = 20.0 * c.magnitude(20.0, 48000.0).log10();
            assert!(far.abs() < 0.01, "{far}");
            for f in [707.0, 1414.0] {
                let r = 20.0 * c.magnitude(f, 48000.0).log10() / g;
                assert!((0.5..0.65).contains(&r), "{f} Hz ratio {r}");
            }
        }
    }

    #[test]
    fn band_above_the_limit_is_bypassed() {
        let fs = 22050.0;
        let c = Coeffs::peaking(16000.0, 12.0, Q, fs);
        for f in [5000.0, 9922.0] {
            assert!((c.magnitude(f, fs) - 1.0).abs() < 1e-9, "{f} Hz");
        }
        let c = Coeffs::peaking(9000.0, 12.0, Q, fs);
        let db = 20.0 * c.magnitude(9000.0, fs).log10();
        assert!((db - 12.0).abs() < 0.01, "{db}");
    }

    #[test]
    fn equalizer_disabled_passthrough() {
        let mut eq = Equalizer::new(48000.0);
        let mut buf = vec![0.5f32; 256];
        eq.process(&mut buf, &EqParams::default());
        assert!(buf.iter().all(|&s| s == 0.5));
    }

    #[test]
    fn equalizer_converges_and_stays_stable() {
        let mut eq = Equalizer::new(48000.0);
        let p = boost(-6.0);
        let mut buf = sine(48000, 0.1);
        eq.process(&mut buf, &p);
        assert!(buf.iter().all(|s| s.is_finite()));
        assert!((eq.cur_db[0] - 12.0).abs() < 1e-6);
        assert!((eq.cur_preamp_db + 6.0).abs() < 1e-6);
    }

    #[test]
    fn eq_state_flushes_to_zero_in_silence() {
        let mut eq = Equalizer::new(48000.0);
        let p = boost(0.0);
        let mut buf = sine(24000, 0.5);
        eq.process(&mut buf, &p);
        let state = |eq: &Equalizer| -> Vec<f64> {
            eq.filters
                .iter()
                .flat_map(|f| f.z1.into_iter().chain(f.z2))
                .collect()
        };
        assert!(state(&eq).iter().any(|&z| z != 0.0));
        let mut block = vec![0.0f32; 1024 * 2];
        for _ in 0..(48000 * 10 / 1024) {
            block.fill(0.0);
            eq.process(&mut block, &p);
        }
        assert!(eq.cur_db.iter().all(|&g| g == 12.0));
        assert!(state(&eq).iter().all(|&z| z == 0.0), "{:?}", state(&eq));
    }

    #[test]
    fn channel_gains_non_finite() {
        assert_eq!(channel_gains(f32::NAN, f32::NAN), (0.0, 0.0));
        assert_eq!(channel_gains(f32::INFINITY, 0.0), (0.0, 0.0));
        assert_eq!(channel_gains(1.0, f32::NAN), (1.0, 1.0));
        assert_eq!(channel_gains(1.0, f32::NEG_INFINITY), (1.0, 1.0));
    }

    #[test]
    fn approach_ignores_non_finite_target() {
        for t in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(approach(0.5, t, 0.1), 0.5);
        }
    }

    #[test]
    fn eq_recovers_from_nan_frame_within_one_block() {
        let mut eq = Equalizer::new(48000.0);
        let p = boost(0.0);
        eq.process(&mut sine(1024, 0.5), &p);
        eq.process(&mut [f32::NAN, f32::NAN], &p);
        let mut block = sine(1024, 0.5);
        eq.process(&mut block, &p);
        assert!(block.iter().all(|s| s.is_finite()));
    }

    #[test]
    fn eq_reset_clears_state_keeps_gains() {
        let mut eq = Equalizer::new(48000.0);
        let p = boost(0.0);
        let mut buf = sine(24000, 0.5);
        eq.process(&mut buf, &p);
        assert!(eq.filters.iter().any(|f| f.z1.iter().any(|&z| z != 0.0)));
        eq.reset();
        assert!(
            eq.filters
                .iter()
                .all(|f| f.z1 == [0.0; 2] && f.z2 == [0.0; 2])
        );
        assert!(eq.cur_db.iter().all(|&g| g == 12.0));
    }

    #[test]
    fn gains() {
        assert_eq!(channel_gains(1.0, 0.0), (1.0, 1.0));
        let (l, r) = channel_gains(0.5, 0.0);
        assert!((l - 0.056234).abs() < 1e-6 && l == r);
        assert_eq!(channel_gains(0.0, 0.0), (0.0, 0.0));
        assert_eq!(channel_gains(-0.1, 0.0), (0.0, 0.0));
        assert_eq!(channel_gains(1.5, 0.0), (1.0, 1.0));
        let mut prev = 0.0;
        for i in 0..=100 {
            let (l, _) = channel_gains(i as f32 / 100.0, 0.0);
            assert!(l >= prev);
            prev = l;
        }
        assert_eq!(channel_gains(1.0, 1.0), (0.0, 1.0));
        assert_eq!(channel_gains(1.0, -0.5), (1.0, 0.5));
    }

    #[test]
    fn soft_clip_identity_below_knee_bounded_above() {
        let mut prev = f32::NEG_INFINITY;
        for i in -3000..=3000 {
            let x = i as f32 / 1000.0;
            let y = soft_clip(x);
            if x.abs() <= CLIP_KNEE {
                assert_eq!(y, x);
            }
            assert!(y.abs() <= 1.0, "soft_clip({x}) = {y}");
            assert!(y >= prev, "not monotonic at {x}: {prev} -> {y}");
            assert_eq!(y.signum(), x.signum());
            prev = y;
        }
        assert!(soft_clip(1.0) < 1.0);
        assert!(soft_clip(1.0) > CLIP_KNEE);
        // Continuous at the knee.
        assert!((soft_clip(CLIP_KNEE + 1e-4) - CLIP_KNEE).abs() < 2e-4);
    }

    #[test]
    fn approach_reaches_target() {
        let mut g = 0.0;
        for _ in 0..7 {
            g = approach(g, 1.0, 0.125);
            assert!(g < 1.0);
        }
        assert_eq!(approach(g, 1.0, 0.125), 1.0);
        assert_eq!(approach(1.0, 1.0, 0.125), 1.0);
        assert_eq!(approach(1.0, 0.25, 0.5), 0.5);
        assert_eq!(approach(0.5, 0.25, 0.5), 0.25);
        assert_eq!(approach(0.3, 0.3, 0.0), 0.3);
    }
}
