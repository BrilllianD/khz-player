//! The speed chain of one track: varispeed resampling, or Tempo time-stretching
//! followed by a rate conversion. ReplayGain is applied here, once per frame, to
//! the decoded frames.

use crate::audio::SpeedMode;
use crate::audio::resample::Resampler;
use crate::audio::stretch::Stretcher;

/// Time in which a changed gain is reached.
const RAMP_SECONDS: f32 = 0.010;

/// Turns decoded interleaved stereo frames into output frames at the output
/// rate and speed.
pub(crate) struct Chain {
    resampler: Resampler,
    adapter: Adapter,
    gain: Gain,
    out_rate: u32,
    /// End of stream reached and the tail not yet drained.
    held: bool,
}

enum Adapter {
    Varispeed,
    Tempo(Box<Tempo>),
}

/// State of the stretcher shared by the current track and a same-rate gapless
/// successor: the successor keeps feeding it, so the boundary is continuous.
struct Tempo {
    stretch: Stretcher,
    /// Frames the resampler appended to the buffer since its last reset.
    emitted: u64,
    /// Output of the stretcher, before the resampler.
    stretched: Vec<f32>,
}

impl Tempo {
    /// Clears the stretcher state: the next input behaves like a new chain.
    fn reset(&mut self) {
        self.stretch.reset();
        self.emitted = 0;
        self.stretched.clear();
    }
}

/// ReplayGain of the frames of one track; a change is reached over
/// `RAMP_SECONDS`, not in one step.
#[derive(Default)]
struct Gain {
    /// Gain of the last frame and the one it moves to; `None` before the first frame.
    state: Option<(f32, f32)>,
    /// Frames left until `state` has arrived.
    left: usize,
}

impl Gain {
    /// Scales interleaved stereo frames at `rate` on the way to `to`. The first
    /// frame gets `to` at once.
    fn apply(&mut self, buf: &mut [f32], to: f32, rate: u32) {
        // Nobody hears the gain of an empty packet.
        if buf.is_empty() {
            return;
        }
        let (mut now, target) = self.state.unwrap_or((to, to));
        if to != target {
            self.left = ((rate as f32 * RAMP_SECONDS) as usize).max(1);
        }
        let ramp = self.left.min(buf.len() / 2);
        let (head, tail) = buf.split_at_mut(ramp * 2);
        for frame in head.as_chunks_mut::<2>().0 {
            now += (to - now) / self.left as f32;
            self.left -= 1;
            frame[0] *= now;
            frame[1] *= now;
        }
        if self.left == 0 {
            now = to;
        }
        // At 1.0 no sample is multiplied.
        if to != 1.0 {
            scale(tail, to);
        }
        self.state = Some((now, to));
    }
}

/// Multiplies every sample by `g`.
fn scale(buf: &mut [f32], g: f32) {
    for s in buf {
        *s *= g;
    }
}

impl Chain {
    /// Chain from `in_rate` to `out_rate`. Tempo at a speed other than 1.0
    /// stretches at the decoder rate and resamples at speed 1.0; every other
    /// case is the varispeed path.
    pub(crate) fn new(
        in_rate: u32,
        out_rate: u32,
        speed: f32,
        mode: SpeedMode,
    ) -> anyhow::Result<Chain> {
        let (resampler, adapter) = if mode == SpeedMode::Tempo && speed != 1.0 {
            let mut stretch = Stretcher::new(2, in_rate);
            stretch.set_tempo(speed);
            let tempo = Tempo {
                stretch,
                emitted: 0,
                stretched: Vec::new(),
            };
            (
                Resampler::new(in_rate, out_rate, 1.0)?,
                Adapter::Tempo(Box::new(tempo)),
            )
        } else {
            (
                Resampler::new(in_rate, out_rate, speed)?,
                Adapter::Varispeed,
            )
        };
        Ok(Chain {
            resampler,
            adapter,
            gain: Gain::default(),
            out_rate,
            held: false,
        })
    }

    /// Input rate this chain was built for.
    pub(crate) fn in_rate(&self) -> u32 {
        self.resampler.in_rate()
    }

    /// Appends the output for `decoded` to `out`, scaled by `gain`; a `gain`
    /// other than that of the last call is reached over `RAMP_SECONDS`.
    /// `decoded` may be scaled in place.
    pub(crate) fn process(
        &mut self,
        decoded: &mut [f32],
        gain: f32,
        out: &mut Vec<f32>,
    ) -> anyhow::Result<()> {
        // ReplayGain goes on the decoded frames: a carried resampler or stretcher
        // holds audio of two tracks, each already at its own gain.
        self.gain.apply(decoded, gain, self.resampler.in_rate());
        match &mut self.adapter {
            Adapter::Varispeed => self.resampler.process(decoded, out),
            Adapter::Tempo(t) => {
                t.stretch.process(decoded, &mut t.stretched);
                let before = out.len();
                let result = self.resampler.process(&t.stretched, out);
                t.emitted += ((out.len() - before) / 2) as u64;
                t.stretched.clear();
                result
            }
        }
    }

    /// Decoder end of stream. Appends nothing: the chain keeps its tail and is
    /// `held` until `drain` or `carry`. A bypassed resampler has no tail and is
    /// never held.
    pub(crate) fn finish(&mut self) {
        self.held = match self.adapter {
            Adapter::Varispeed => !self.resampler.is_bypass(),
            Adapter::Tempo(_) => true,
        };
    }

    /// True while a chain at end of stream still holds its tail.
    pub(crate) fn held(&self) -> bool {
        self.held
    }

    /// Appends everything buffered and resets the chain, also on error.
    pub(crate) fn drain(&mut self, out: &mut Vec<f32>) -> anyhow::Result<()> {
        let result = match &mut self.adapter {
            Adapter::Varispeed => self.resampler.finish(out),
            Adapter::Tempo(t) => {
                t.stretched.clear();
                t.stretch.finish(&mut t.stretched);
                self.resampler
                    .process(&t.stretched, out)
                    .and_then(|()| self.resampler.finish(out))
            }
        };
        self.reset();
        result
    }

    /// Drops all buffered audio.
    pub(crate) fn reset(&mut self) {
        self.resampler.reset();
        self.gain = Gain::default();
        self.held = false;
        if let Adapter::Tempo(t) = &mut self.adapter {
            t.reset();
        }
    }

    /// Changes the tempo in place. `None`, with nothing changed, unless this is
    /// a Tempo chain that is producing output. Otherwise returns where the new
    /// tempo starts, in output frames relative to the end of what the chain has
    /// appended: the stretcher's output position there (resampled to the output
    /// rate), minus what the resampler already appended past it.
    pub(crate) fn change_speed(&mut self, speed: f32) -> Option<i64> {
        let in_rate = self.resampler.in_rate();
        let Adapter::Tempo(t) = &mut self.adapter else {
            return None;
        };
        if self.held || t.emitted == 0 {
            return None;
        }
        let o_break = t.stretch.change_tempo(speed);
        Some(
            (o_break as f64 * self.out_rate as f64 / in_rate as f64).round() as i64
                - t.emitted as i64,
        )
    }

    /// True when a held chain can go on with a successor at `next_rate`.
    pub(crate) fn can_carry(&self, next_rate: u32) -> bool {
        self.held() && self.in_rate() == next_rate
    }

    /// Hands the held chain to the successor; `can_carry` must be true. The
    /// resampler or stretcher still holds the predecessor's last input frames,
    /// so the successor starts at the output frame of the predecessor's last
    /// input frame, not at everything appended so far. Returns that frame
    /// relative to the end of what the chain has appended.
    pub(crate) fn carry(&mut self) -> i64 {
        let in_rate = self.resampler.in_rate() as f64;
        self.held = false;
        // The successor starts at its own gain.
        self.gain = Gain::default();
        match &self.adapter {
            Adapter::Varispeed => self.resampler.owed() as i64,
            Adapter::Tempo(t) => {
                (t.stretch.expected_out() * self.out_rate as f64 / in_rate).round() as i64
                    - t.emitted as i64
            }
        }
    }

    /// Stretcher tempo; `None` for varispeed.
    #[cfg(test)]
    pub(crate) fn tempo(&self) -> Option<f32> {
        match &self.adapter {
            Adapter::Varispeed => None,
            Adapter::Tempo(t) => Some(t.stretch.tempo()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::stretch::tests::sine;

    /// One second of a stereo 440 Hz sine at 44.1 kHz.
    fn input() -> Vec<f32> {
        sine(440.0, 44100, 44100)
    }

    fn feed(chain: &mut Chain, gain: f32, out: &mut Vec<f32>) {
        for piece in input().chunks(1152 * 2) {
            chain.process(&mut piece.to_vec(), gain, out).unwrap();
        }
    }

    fn bits(v: &[f32]) -> Vec<u32> {
        v.iter().map(|x| x.to_bits()).collect()
    }

    #[test]
    fn scale_multiplies_every_sample() {
        let mut v = [1.0, -2.0, 0.5, 0.0];
        scale(&mut v, 0.5);
        assert_eq!(v, [0.5, -1.0, 0.25, 0.0]);
    }

    #[test]
    fn the_gain_ramps_only_on_a_change() {
        /// Feeds `frames` frames of ones and returns the gain each one got.
        fn ones(chain: &mut Chain, gain: f32, frames: usize) -> Vec<f32> {
            let mut out = Vec::new();
            chain
                .process(&mut vec![1.0; frames * 2], gain, &mut out)
                .unwrap();
            assert_eq!(out.len(), frames * 2);
            assert!(out.as_chunks::<2>().0.iter().all(|f| f[0] == f[1]));
            out.into_iter().step_by(2).collect()
        }
        let mut chain = Chain::new(48000, 48000, 1.0, SpeedMode::Varispeed).unwrap();
        assert!(ones(&mut chain, 2.0, 0).is_empty());
        assert_eq!(ones(&mut chain, 0.5, 100), vec![0.5; 100], "first gain");

        // 10 ms are 480 frames; the ramp goes on from packet to packet.
        let mut ramp = ones(&mut chain, 2.0, 7);
        ramp.extend(ones(&mut chain, 2.0, 233));
        for (i, &g) in ramp.iter().enumerate() {
            let want = 0.5 + 1.5 * (i + 1) as f32 / 480.0;
            assert!((g - want).abs() < 1e-4, "frame {i}: {g}, want {want}");
        }
        // A change inside the ramp goes on from the present value.
        let back = ones(&mut chain, 1.0, 600);
        let last = ramp[ramp.len() - 1];
        assert!((back[0] - last).abs() < 0.01, "{} after {last}", back[0]);
        assert!(back.windows(2).all(|w| w[1] <= w[0]), "not monotone");
        assert!(back[478] > 1.0, "arrived early");
        assert_eq!(back[480..], [1.0; 120]);

        let cut = ones(&mut chain, 0.5, 10)[9];
        assert!((cut - (1.0 - 0.5 * 10.0 / 480.0)).abs() < 1e-4, "{cut}");
        chain.reset();
        assert_eq!(ones(&mut chain, 0.25, 10), [0.25; 10], "after reset");
        chain.carry();
        assert_eq!(ones(&mut chain, 2.0, 10), [2.0; 10], "after carry");
    }

    #[test]
    fn varispeed_gain_before_resampling() {
        let mut chain = Chain::new(44100, 48000, 1.0, SpeedMode::Varispeed).unwrap();
        let mut out = Vec::new();
        feed(&mut chain, 0.5, &mut out);
        let len = out.len();
        chain.finish();
        assert_eq!(out.len(), len);
        assert!(chain.held());
        assert!(chain.can_carry(44100));
        assert!(!chain.can_carry(48000));
        assert_eq!(chain.change_speed(1.25), None);
        chain.drain(&mut out).unwrap();
        assert!(!chain.held());

        let mut bare = Resampler::new(44100, 48000, 1.0).unwrap();
        let mut reference = Vec::new();
        for piece in input().chunks(1152 * 2) {
            let scaled: Vec<f32> = piece.iter().map(|x| x * 0.5).collect();
            bare.process(&scaled, &mut reference).unwrap();
        }
        bare.finish(&mut reference).unwrap();
        assert!(reference.len() > len, "no resampler tail");
        assert_eq!(out.len(), reference.len());
        assert!(bits(&out) == bits(&reference), "samples differ");
        let unit = Chain::new(44100, 48000, 1.0, SpeedMode::Tempo).unwrap();
        assert_eq!(unit.tempo(), None);
    }

    #[test]
    fn bypass_is_never_held() {
        let mut chain = Chain::new(48000, 48000, 1.0, SpeedMode::Varispeed).unwrap();
        feed(&mut chain, 1.0, &mut Vec::new());
        chain.finish();
        assert!(!chain.held());
        assert!(!chain.can_carry(48000));
    }

    #[test]
    fn tempo_gain_before_stretching() {
        let mut chain = Chain::new(44100, 48000, 1.5, SpeedMode::Tempo).unwrap();
        assert_eq!(chain.tempo(), Some(1.5));
        let mut out = Vec::new();
        feed(&mut chain, 0.5, &mut out);

        let mut stretch = Stretcher::new(2, 44100);
        stretch.set_tempo(1.5);
        let mut bare = Resampler::new(44100, 48000, 1.0).unwrap();
        let mut reference = Vec::new();
        for piece in input().chunks(1152 * 2) {
            let scaled: Vec<f32> = piece.iter().map(|x| x * 0.5).collect();
            let mut stretched = Vec::new();
            stretch.process(&scaled, &mut stretched);
            bare.process(&stretched, &mut reference).unwrap();
        }
        assert_eq!(out.len(), reference.len());
        assert!(bits(&out) == bits(&reference), "samples differ");
    }

    #[test]
    fn tempo_holds_then_drains_or_carries() {
        let mut chain = Chain::new(44100, 48000, 1.5, SpeedMode::Tempo).unwrap();
        let mut out = Vec::new();
        feed(&mut chain, 1.0, &mut out);
        let len = out.len();
        chain.finish();
        assert_eq!(out.len(), len);
        assert!(chain.held());
        assert!(chain.can_carry(44100));
        assert!(!chain.can_carry(48000));
        let mut twin = Stretcher::new(2, 44100);
        twin.set_tempo(1.5);
        for piece in input().chunks(1152 * 2) {
            twin.process(piece, &mut Vec::new());
        }
        let expected = (twin.expected_out() * 48000.0 / 44100.0).round() as i64;
        assert_eq!(chain.carry(), expected - (len / 2) as i64);
        assert!(!chain.held());

        let mut chain = Chain::new(44100, 48000, 1.5, SpeedMode::Tempo).unwrap();
        let mut out = Vec::new();
        feed(&mut chain, 1.0, &mut out);
        chain.finish();
        chain.drain(&mut out).unwrap();
        assert!(out.len() > len, "no tail");
        assert!(!chain.held());
        // The drained chain starts over: no frame of the tail comes again.
        let mut again = Vec::new();
        feed(&mut chain, 1.0, &mut again);
        assert_eq!(again.len(), len);
    }

    #[test]
    fn tempo_change_speed_only_while_producing() {
        let mut chain = Chain::new(44100, 48000, 1.5, SpeedMode::Tempo).unwrap();
        assert_eq!(chain.change_speed(1.25), None);
        assert_eq!(chain.tempo(), Some(1.5));
        let mut out = Vec::new();
        feed(&mut chain, 1.0, &mut out);
        assert!(!out.is_empty());
        assert!(chain.change_speed(1.25).is_some());
        assert_eq!(chain.tempo(), Some(1.25));
        chain.finish();
        assert_eq!(chain.change_speed(1.5), None);
        chain.reset();
        assert!(!chain.held());
        assert_eq!(chain.change_speed(1.5), None);
    }

    /// Cuts one sine into many tracks and carries the chain over every join.
    #[test]
    fn varispeed_carry_equals_the_unsplit_signal() {
        for (in_rate, out_rate, speed) in [
            (44100, 48000, 1.0),
            (48000, 44100, 1.0),
            (44100, 48000, 1.25),
            (48000, 48000, 0.5),
        ] {
            let case = format!("{in_rate} to {out_rate} at {speed}");
            let lens = [44111, 7, 0, 1023, 5001].repeat(20);
            let whole = sine(440.0, lens.iter().sum(), in_rate);
            let ratio = out_rate as f64 / (in_rate as f64 * speed as f64);
            let mut chain = Chain::new(in_rate, out_rate, speed, SpeedMode::Varispeed).unwrap();
            let mut out = Vec::new();
            let mut cut = 0;
            for len in lens {
                let mut piece = whole[cut * 2..(cut + len) * 2].to_vec();
                chain.process(&mut piece, 1.0, &mut out).unwrap();
                cut += len;
                chain.finish();
                assert!(chain.can_carry(in_rate), "{case}");
                let mark = (out.len() / 2) as i64 + chain.carry();
                assert_eq!(
                    mark,
                    (cut as f64 * ratio).round() as i64,
                    "{case}: at {cut}"
                );
            }
            chain.drain(&mut out).unwrap();

            let mut bare = Resampler::new(in_rate, out_rate, speed).unwrap();
            let mut want = Vec::new();
            bare.process(&whole, &mut want).unwrap();
            bare.finish(&mut want).unwrap();
            assert_eq!(out.len(), want.len(), "{case}: length");
            assert!(bits(&out) == bits(&want), "{case}: samples differ");
        }
    }
}
