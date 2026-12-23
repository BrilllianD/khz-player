//! The speed chain of one track: varispeed resampling, or Tempo time-stretching
//! followed by a rate conversion. ReplayGain is applied here, once per frame.

use crate::audio::SpeedMode;
use crate::audio::resample::Resampler;
use crate::audio::stretch::Stretcher;

/// Turns decoded interleaved stereo frames into output frames at the output
/// rate and speed.
pub(crate) struct Chain {
    resampler: Resampler,
    adapter: Adapter,
    out_rate: u32,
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
    /// End of stream reached and the tail not yet drained.
    held: bool,
    /// Output of the stretcher, before the resampler.
    stretched: Vec<f32>,
}

impl Tempo {
    /// Clears the stretcher state: the next input behaves like a new chain.
    fn reset(&mut self) {
        self.stretch.reset();
        self.emitted = 0;
        self.held = false;
        self.stretched.clear();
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
                held: false,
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
            out_rate,
        })
    }

    /// Input rate this chain was built for.
    pub(crate) fn in_rate(&self) -> u32 {
        self.resampler.in_rate()
    }

    /// Appends the output for `decoded` to `out`, scaled by `gain`. `decoded`
    /// may be scaled in place.
    pub(crate) fn process(
        &mut self,
        decoded: &mut [f32],
        gain: f32,
        out: &mut Vec<f32>,
    ) -> anyhow::Result<()> {
        match &mut self.adapter {
            Adapter::Varispeed => {
                let start = out.len();
                let result = self.resampler.process(decoded, out);
                if gain != 1.0 {
                    scale(&mut out[start..], gain);
                }
                result
            }
            Adapter::Tempo(t) => {
                // ReplayGain goes on the decoded frames, before the stretcher:
                // it must not scale the same audio twice.
                if gain != 1.0 {
                    scale(decoded, gain);
                }
                t.stretch.process(decoded, &mut t.stretched);
                let before = out.len();
                let result = self.resampler.process(&t.stretched, out);
                t.emitted += ((out.len() - before) / 2) as u64;
                t.stretched.clear();
                result
            }
        }
    }

    /// Decoder end of stream. Varispeed appends the resampler tail; Tempo keeps
    /// its tail and is `held` until `drain` or `carry`.
    pub(crate) fn finish(&mut self, gain: f32, out: &mut Vec<f32>) -> anyhow::Result<()> {
        match &mut self.adapter {
            Adapter::Varispeed => self.drain(gain, out),
            Adapter::Tempo(t) => {
                t.held = true;
                Ok(())
            }
        }
    }

    /// True while a Tempo chain at end of stream still holds its tail.
    pub(crate) fn held(&self) -> bool {
        matches!(&self.adapter, Adapter::Tempo(t) if t.held)
    }

    /// Appends everything buffered. Tempo frames were scaled on the way in, and
    /// the Tempo state is reset, also on error.
    pub(crate) fn drain(&mut self, gain: f32, out: &mut Vec<f32>) -> anyhow::Result<()> {
        match &mut self.adapter {
            Adapter::Varispeed => {
                let start = out.len();
                let result = self.resampler.finish(out);
                if gain != 1.0 {
                    scale(&mut out[start..], gain);
                }
                result
            }
            Adapter::Tempo(t) => {
                t.stretched.clear();
                t.stretch.finish(&mut t.stretched);
                let result = self
                    .resampler
                    .process(&t.stretched, out)
                    .and_then(|()| self.resampler.finish(out));
                t.reset();
                result
            }
        }
    }

    /// Drops all buffered audio.
    pub(crate) fn reset(&mut self) {
        self.resampler.reset();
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
        if t.held || t.emitted == 0 {
            return None;
        }
        let o_break = t.stretch.change_tempo(speed);
        Some(
            (o_break as f64 * self.out_rate as f64 / in_rate as f64).round() as i64
                - t.emitted as i64,
        )
    }

    /// True when a held Tempo chain can go on with a successor at `next_rate`.
    pub(crate) fn can_carry(&self, next_rate: u32) -> bool {
        self.held() && self.in_rate() == next_rate
    }

    /// Hands the held chain to the successor; `can_carry` must be true. The
    /// stretcher still holds the predecessor's last input frames, so the
    /// successor starts at the output frame of the predecessor's last input
    /// frame, not at everything emitted so far. Returns that frame relative to
    /// the end of what the chain has appended.
    pub(crate) fn carry(&mut self) -> i64 {
        let in_rate = self.resampler.in_rate() as f64;
        let Adapter::Tempo(t) = &mut self.adapter else {
            unreachable!("carry without a Tempo chain");
        };
        t.held = false;
        (t.stretch.expected_out() * self.out_rate as f64 / in_rate).round() as i64
            - t.emitted as i64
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
    fn varispeed_gain_after_resampling() {
        let mut chain = Chain::new(44100, 48000, 1.0, SpeedMode::Varispeed).unwrap();
        let mut out = Vec::new();
        feed(&mut chain, 0.5, &mut out);
        chain.finish(0.5, &mut out).unwrap();

        let mut bare = Resampler::new(44100, 48000, 1.0).unwrap();
        let mut reference = Vec::new();
        for piece in input().chunks(1152 * 2) {
            let start = reference.len();
            bare.process(piece, &mut reference).unwrap();
            scale(&mut reference[start..], 0.5);
        }
        let start = reference.len();
        bare.finish(&mut reference).unwrap();
        assert!(reference.len() > start, "no resampler tail");
        scale(&mut reference[start..], 0.5);

        assert_eq!(out.len(), reference.len());
        assert!(bits(&out) == bits(&reference), "samples differ");
        assert!(!chain.held());
        assert!(!chain.can_carry(44100));
        assert_eq!(chain.change_speed(1.25), None);
        let unit = Chain::new(44100, 48000, 1.0, SpeedMode::Tempo).unwrap();
        assert_eq!(unit.tempo(), None);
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
        chain.finish(1.0, &mut out).unwrap();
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
        chain.finish(1.0, &mut out).unwrap();
        chain.drain(1.0, &mut out).unwrap();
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
        chain.finish(1.0, &mut out).unwrap();
        assert_eq!(chain.change_speed(1.5), None);
        chain.reset();
        assert!(!chain.held());
        assert_eq!(chain.change_speed(1.5), None);
    }
}
