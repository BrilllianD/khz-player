//! symphonia 0.6 wrapper producing interleaved stereo f32. Opus decodes through
//! the libopus adapter.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use anyhow::{Context, anyhow};
use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::codecs::registry::CodecRegistry;
use symphonia::core::errors::Error;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::units::{Time, TimeBase, Timestamp};

/// Enabled symphonia codecs plus libopus for Opus.
fn codecs() -> &'static CodecRegistry {
    static CODECS: OnceLock<CodecRegistry> = OnceLock::new();
    CODECS.get_or_init(|| {
        let mut r = CodecRegistry::new();
        symphonia::default::register_enabled_codecs(&mut r);
        r.register_audio_decoder::<symphonia_adapter_libopus::OpusDecoder>();
        r
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct TrackInfo {
    pub path: PathBuf,
    pub sample_rate: u32,
    pub channels: usize,
    pub duration: Option<Duration>,
    /// Average bitrate in kbps estimated from file size and duration.
    pub kbps: Option<u32>,
    pub codec: String,
}

pub struct Decoder {
    reader: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track_id: u32,
    time_base: Option<TimeBase>,
    pub info: TrackInfo,
    tmp: Vec<f32>,
    /// After an accurate seek, frames before this timestamp are dropped.
    skip_until: Option<Timestamp>,
}

impl Decoder {
    pub fn open(path: &Path) -> anyhow::Result<Self> {
        let file = File::open(path).with_context(|| format!("open {}", path.display()))?;
        let size = file.metadata().map(|m| m.len()).unwrap_or(0);
        Self::from_source(path, Box::new(file), size)
    }

    /// Test seam: opens an in-memory or failing source as if it were `path`.
    #[cfg(test)]
    pub(crate) fn open_source(path: &Path, source: Box<dyn MediaSource>) -> anyhow::Result<Self> {
        let size = source.byte_len().unwrap_or(0);
        Self::from_source(path, source, size)
    }

    fn from_source(path: &Path, source: Box<dyn MediaSource>, size: u64) -> anyhow::Result<Self> {
        let mss = MediaSourceStream::new(source, Default::default());
        let mut hint = Hint::new();
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            hint.with_extension(ext);
        }
        let reader = symphonia::default::get_probe()
            .probe(
                &hint,
                mss,
                FormatOptions::default(),
                MetadataOptions::default(),
            )
            .map_err(|e| anyhow!("unsupported format: {e}"))?;
        let track = reader
            .default_track(TrackType::Audio)
            .ok_or_else(|| anyhow!("no audio track"))?;
        let track_id = track.id;
        let time_base = track.time_base;
        let params = track
            .codec_params
            .as_ref()
            .and_then(|p| p.audio())
            .ok_or_else(|| anyhow!("no audio codec parameters"))?
            .clone();
        let duration = time_base
            .zip(track.duration)
            .and_then(|(tb, d)| tb.calc_duration(d))
            .map(|t| t.as_secs_f64())
            .or_else(|| {
                let n = track.num_frames?;
                let r = params.sample_rate?;
                Some(n as f64 / r as f64)
            })
            .filter(|s| s.is_finite() && *s > 0.0)
            .map(Duration::from_secs_f64);
        let decoder = codecs()
            .make_audio_decoder(&params, &AudioDecoderOptions::default())
            .map_err(|e| anyhow!("unsupported codec: {e}"))?;
        let kbps = duration
            .filter(|d| d.as_secs_f64() > 0.5)
            .map(|d| (size as f64 * 8.0 / d.as_secs_f64() / 1000.0).round() as u32);
        let codec = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_uppercase();
        let info = TrackInfo {
            path: path.to_path_buf(),
            sample_rate: params.sample_rate.unwrap_or(44100),
            channels: params.channels.as_ref().map_or(2, |c| c.count()),
            duration,
            kbps,
            codec,
        };
        Ok(Self {
            reader,
            decoder,
            track_id,
            time_base,
            info,
            tmp: Vec::new(),
            skip_until: None,
        })
    }

    /// Decodes the next packet and appends interleaved stereo frames to `out`.
    /// Returns `Ok(false)` at end of stream.
    pub fn next_frames(&mut self, out: &mut Vec<f32>) -> anyhow::Result<bool> {
        loop {
            let packet = match self.reader.next_packet() {
                Ok(Some(p)) => p,
                Ok(None) => return Ok(false),
                // Chained Ogg: a new physical stream starts with its own
                // track list and possibly another rate or channel count.
                Err(Error::ResetRequired) => {
                    if self.reset_track()? {
                        continue;
                    }
                    return Ok(false);
                }
                Err(Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                    return Ok(false);
                }
                Err(e) => return Err(anyhow!("read error: {e}")),
            };
            if packet.track_id != self.track_id {
                continue;
            }
            let buf = match self.decoder.decode(&packet) {
                Ok(b) => b,
                Err(Error::DecodeError(e)) => {
                    tracing::debug!("decode error (skipped): {e}");
                    continue;
                }
                Err(Error::IoError(_)) => continue,
                Err(e) => return Err(anyhow!("decode error: {e}")),
            };
            let frames = buf.frames();
            if frames == 0 {
                continue;
            }
            let ch = buf.spec().channels().count().max(1);
            let rate = buf.spec().rate();
            if rate != self.info.sample_rate {
                // Rare (e.g. chained streams); the engine reacts to the change.
                self.info.sample_rate = rate;
            }
            buf.copy_to_vec_interleaved(&mut self.tmp);

            let mut skip = 0usize;
            if let Some(until) = self.skip_until {
                let behind = ticks_to_frames(until.get() - packet.pts.get(), self.time_base, rate);
                if behind >= frames as i64 {
                    continue;
                }
                skip = behind.max(0) as usize;
                self.skip_until = None;
            }

            mix_to_stereo(&self.tmp[skip * ch..frames * ch], ch, out);
            return Ok(true);
        }
    }

    /// Re-selects the audio track after `ResetRequired` and rebuilds the
    /// codec for its parameters. Returns `Ok(false)` when no audio track is
    /// left. `info.duration` keeps describing the first stream.
    fn reset_track(&mut self) -> anyhow::Result<bool> {
        let Some(track) = self.reader.default_track(TrackType::Audio) else {
            return Ok(false);
        };
        let Some(params) = track.codec_params.as_ref().and_then(|p| p.audio()) else {
            return Ok(false);
        };
        self.decoder = codecs()
            .make_audio_decoder(params, &AudioDecoderOptions::default())
            .map_err(|e| anyhow!("unsupported codec: {e}"))?;
        self.track_id = track.id;
        self.time_base = track.time_base;
        if let Some(rate) = params.sample_rate {
            self.info.sample_rate = rate;
        }
        if let Some(ch) = &params.channels {
            self.info.channels = ch.count();
        }
        self.skip_until = None;
        tracing::debug!(
            "{}: new stream, {} Hz, {} ch",
            self.info.path.display(),
            self.info.sample_rate,
            self.info.channels
        );
        Ok(true)
    }

    /// Seeks to `pos`; returns the position actually reached.
    pub fn seek(&mut self, pos: Duration) -> anyhow::Result<Duration> {
        let time = Time::try_from_secs_f64(pos.as_secs_f64()).unwrap_or(Time::ZERO);
        let seeked = self
            .reader
            .seek(
                SeekMode::Accurate,
                SeekTo::Time {
                    time,
                    track_id: Some(self.track_id),
                },
            )
            .map_err(|e| anyhow!("seek failed: {e}"))?;
        self.decoder.reset();
        self.skip_until = Some(seeked.required_ts);
        let reached = self
            .time_base
            .and_then(|tb| tb.calc_time(seeked.required_ts))
            .map(|t| Duration::from_secs_f64(t.as_secs_f64().max(0.0)))
            .unwrap_or(pos);
        Ok(reached)
    }
}

/// Appends `src` (interleaved, `ch` channels) to `out` as interleaved stereo.
fn mix_to_stereo(src: &[f32], ch: usize, out: &mut Vec<f32>) {
    match ch {
        1 => {
            out.reserve(src.len() * 2);
            for &s in src {
                out.push(s);
                out.push(s);
            }
        }
        2 => out.extend_from_slice(src),
        _ => {
            // Simple downmix: front L/R plus the rest folded in equally.
            out.reserve(src.len() / ch * 2);
            for f in src.chunks_exact(ch) {
                let extra: f32 = f[2..].iter().sum::<f32>() / (ch - 2) as f32 * 0.5;
                out.push((f[0] + extra) * 0.7);
                out.push((f[1] + extra) * 0.7);
            }
        }
    }
}

/// Converts a span in time-base ticks to frames at `rate`, rounded to nearest.
/// Without a time base, ticks are already frames.
fn ticks_to_frames(ticks: i64, tb: Option<TimeBase>, rate: u32) -> i64 {
    let Some(tb) = tb else { return ticks };
    let n = ticks as i128 * tb.numer.get() as i128 * rate as i128;
    let d = tb.denom.get() as i128;
    ((n + n.signum() * d / 2) / d) as i64
}

#[cfg(test)]
pub(crate) mod fixtures {
    use std::io::{Cursor, Read, Seek, SeekFrom};
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};

    use symphonia::core::io::MediaSource;

    /// In-memory media source whose reads fail once the position reaches `fail_at`.
    pub(crate) struct TestSource {
        cur: Cursor<Vec<u8>>,
        fail_at: Option<u64>,
        seekable: bool,
    }

    impl TestSource {
        pub(crate) fn new(bytes: Vec<u8>, fail_at: Option<u64>, seekable: bool) -> TestSource {
            TestSource { cur: Cursor::new(bytes), fail_at, seekable }
        }
    }

    impl Read for TestSource {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if self.fail_at.is_some_and(|f| self.cur.position() >= f) {
                return Err(std::io::Error::other("injected read error"));
            }
            self.cur.read(buf)
        }
    }

    impl Seek for TestSource {
        fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
            self.cur.seek(pos)
        }
    }

    impl MediaSource for TestSource {
        fn is_seekable(&self) -> bool {
            self.seekable
        }
        fn byte_len(&self) -> Option<u64> {
            Some(self.cur.get_ref().len() as u64)
        }
    }

    /// Silent 16-bit PCM WAV with `channels` channels at `rate` Hz.
    pub(crate) fn write_wav_ch(path: &Path, frames: u32, rate: u32, channels: u16) {
        let align = 2 * channels;
        let data_len = frames * align as u32;
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + data_len).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes()); // PCM
        b.extend_from_slice(&channels.to_le_bytes());
        b.extend_from_slice(&rate.to_le_bytes());
        b.extend_from_slice(&(rate * align as u32).to_le_bytes()); // byte rate
        b.extend_from_slice(&align.to_le_bytes());
        b.extend_from_slice(&16u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&data_len.to_le_bytes());
        b.resize(b.len() + data_len as usize, 0);
        std::fs::write(path, b).unwrap();
    }

    /// Runs ffmpeg with `args` writing `name` in a per-process temp dir.
    /// `None` (skip) only when the ffmpeg binary is missing; a failing ffmpeg panics.
    pub(crate) fn ffmpeg_fixture(args: &[&str], name: &str) -> Option<PathBuf> {
        let dir = std::env::temp_dir().join(format!("khz-fixture-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join(name);
        let res = Command::new("ffmpeg")
            .args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y"])
            .args(args)
            .arg(&out)
            .stdin(Stdio::null())
            .output();
        match res {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                eprintln!("skip: ffmpeg not found");
                None
            }
            Err(e) => panic!("ffmpeg spawn failed: {e}"),
            Ok(o) if !o.status.success() => {
                panic!("ffmpeg failed: {}", String::from_utf8_lossy(&o.stderr))
            }
            Ok(_) => Some(out),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticks_to_frames_identity_and_scaled() {
        let tb = |n, d| TimeBase::try_new(n, d);
        assert_eq!(ticks_to_frames(12345, tb(1, 44100), 44100), 12345);
        assert_eq!(ticks_to_frames(250, tb(1, 1000), 48000), 12000);
        assert_eq!(ticks_to_frames(90000, tb(1, 90000), 44100), 44100);
        assert_eq!(ticks_to_frames(777, None, 48000), 777);
        assert_eq!(ticks_to_frames(-250, tb(1, 1000), 48000), -12000);
        // 1 tick of 1/90000 at 44100 is 0.49 frames: rounds to 0, not up.
        assert_eq!(ticks_to_frames(1, tb(1, 90000), 44100), 0);
    }

    #[test]
    fn mix_mono_upmixes_to_both_channels() {
        let mut out = vec![9.0];
        mix_to_stereo(&[0.25, -0.5], 1, &mut out);
        assert_eq!(out, [9.0, 0.25, 0.25, -0.5, -0.5]);
    }

    #[test]
    fn mix_stereo_passes_through() {
        let mut out = Vec::new();
        mix_to_stereo(&[0.1, 0.2, 0.3, 0.4], 2, &mut out);
        assert_eq!(out, [0.1, 0.2, 0.3, 0.4]);
    }

    #[test]
    fn mix_six_channels_folds_extras() {
        let (l, r) = (0.4, -0.2);
        let (c, lfe, sl, sr) = (0.3, 0.1, -0.6, 0.2);
        let frames = [l, r, c, lfe, sl, sr, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        let mut out = Vec::new();
        mix_to_stereo(&frames, 6, &mut out);
        let extra = (c + lfe + sl + sr) / 4.0 * 0.5;
        assert_eq!(out.len(), 4);
        assert!((out[0] - (l + extra) * 0.7).abs() < 1e-6);
        assert!((out[1] - (r + extra) * 0.7).abs() < 1e-6);
        assert_eq!(&out[2..], [0.0, 0.0]);
    }

    fn decode_all(d: &mut Decoder) -> usize {
        let mut out = Vec::new();
        while d.next_frames(&mut out).unwrap() {}
        out.len() / 2
    }

    fn sine(secs: &str) -> Vec<String> {
        let src = format!("sine=frequency=440:sample_rate=48000:duration={secs}");
        ["-f", "lavfi", "-i", &src, "-ac", "2", "-c:a", "libopus", "-b:a", "96k"]
            .map(String::from)
            .to_vec()
    }

    fn fixture(secs: &str, name: &str) -> Option<PathBuf> {
        let args = sine(secs);
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        fixtures::ffmpeg_fixture(&refs, name)
    }

    #[test]
    fn codecs_include_opus() {
        use symphonia::core::codecs::audio::well_known::CODEC_ID_OPUS;
        assert!(codecs().get_audio_decoder(CODEC_ID_OPUS).is_some());
    }

    #[test]
    fn opus_decodes_exactly_the_samples_ffmpeg_wrote() {
        let Some(p) = fixture("1", "gapless.opus") else { return };
        let mut d = Decoder::open(&p).unwrap();
        assert_eq!(d.info.sample_rate, 48000);
        assert_eq!(d.info.codec, "OPUS");
        let n = decode_all(&mut d);
        let _ = std::fs::remove_file(&p);
        assert_eq!(n, 48000);
    }

    #[test]
    fn webm_opus_decodes_within_one_frame_of_the_source() {
        let Some(p) = fixture("1", "gapless.webm") else { return };
        let mut d = Decoder::open(&p).unwrap();
        let n = decode_all(&mut d);
        let _ = std::fs::remove_file(&p);
        assert!((48000..48960).contains(&n), "{n}");
    }

    #[test]
    fn opus_seek_lands_within_one_frame() {
        for name in ["seek.opus", "seek.webm"] {
            let Some(p) = fixture("3", name) else { return };
            let total = decode_all(&mut Decoder::open(&p).unwrap());
            let mut d = Decoder::open(&p).unwrap();
            let reached = d.seek(Duration::from_millis(1500)).unwrap();
            let rest = decode_all(&mut d);
            let _ = std::fs::remove_file(&p);
            assert!(
                (reached.as_secs_f64() - 1.5).abs() <= 0.02,
                "{name}: reached {reached:?}"
            );
            let skipped = (total - rest) as i64;
            assert!((skipped - 72000).abs() <= 960, "{name}: skipped {skipped}");
        }
    }

    #[test]
    fn mp4_h264_aac_plays_audio_track() {
        let args = [
            "-f", "lavfi", "-i", "testsrc=size=160x120:rate=25:duration=1", "-f", "lavfi", "-i",
            "sine=frequency=440:sample_rate=48000:duration=1", "-c:v", "libx264", "-pix_fmt", "yuv420p",
            "-c:a", "aac", "-shortest",
        ];
        let Some(p) = fixtures::ffmpeg_fixture(&args, "s5-dec-video.mp4") else { return };
        let mut d = Decoder::open(&p).unwrap();
        assert_eq!(d.info.sample_rate, 48000);
        let frames = decode_all(&mut d);
        let _ = std::fs::remove_file(&p);
        assert!((45600..=50400).contains(&frames), "{frames}");
    }
}
