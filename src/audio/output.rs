//! cpal output stream. The realtime callback pulls stereo f32 from the ring,
//! applies EQ, taps the spectrum, applies volume/balance and writes the device buffer.
//! No locks, no allocation in the steady state, no logging.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context, anyhow};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{
    BufferSize, FromSample, I24, SampleFormat, SizedSample, StreamConfig, SupportedBufferSize,
    SupportedStreamConfig, SupportedStreamConfigRange, U24,
};

use crate::audio::dsp::{Equalizer, approach, channel_gains, soft_clip};
use crate::audio::shared::Shared;
use crate::audio::sink_pin::SinkPin;

/// Ring capacity in seconds of stereo audio.
const RING_SECONDS: f32 = 0.3;
pub const TAP_CAPACITY: usize = 8192;
/// Pause/resume fade length.
const FADE_SECONDS: f32 = 0.020;
/// Time for the volume/balance gain to travel the full 0..1 range.
const GAIN_RAMP_SECONDS: f32 = 0.010;

/// Frames the callback mixes at once; a longer device buffer is filled in chunks.
const WORK_FRAMES: usize = 8192;
/// How long `retire` waits for an old stream to close before leaking it.
const CLOSE_TIMEOUT: Duration = Duration::from_millis(500);

pub struct Output {
    /// Keeps a named output on its sink. First, so it ends before a stream
    /// whose close may hang.
    _pin: Option<SinkPin>,
    /// Always `Some` outside tests.
    _stream: Option<cpal::Stream>,
    /// Set by `retire`: the callback then outputs silence and touches nothing.
    retired: Arc<AtomicBool>,
}

pub struct OutputParts {
    pub output: Output,
    /// Engine side of the audio ring (interleaved stereo f32 at `rate`).
    pub ring: rtrb::Producer<f32>,
    /// UI side of the spectrum tap (mono f32 at `rate`).
    pub tap: rtrb::Consumer<f32>,
    /// Output sample rate of the stream.
    pub rate: u32,
    /// `device` was asked for and not found: the default device is used.
    pub fell_back: bool,
    /// Opened device's sink name when its host is PulseAudio, else None.
    pub sink: Option<String>,
}

/// Parts with no device behind them, so tests can reopen without hardware.
#[cfg(test)]
pub(crate) fn test_parts(rate: u32, sink: Option<&str>, fell_back: bool) -> OutputParts {
    let (ring, _) = rtrb::RingBuffer::new(2);
    let (_, tap) = rtrb::RingBuffer::new(TAP_CAPACITY);
    OutputParts {
        output: Output {
            _pin: None,
            _stream: None,
            retired: Arc::new(AtomicBool::new(false)),
        },
        ring,
        tap,
        rate,
        fell_back,
        sink: sink.map(str::to_owned),
    }
}

/// `wanted` as a device id of `host`; None when it does not parse or names another host.
fn wanted_id(wanted: &str, host: cpal::HostId) -> Option<cpal::DeviceId> {
    wanted
        .parse::<cpal::DeviceId>()
        .ok()
        .filter(|id| id.host() == host)
}

/// `id`'s sink name when it names a PulseAudio device; other hosts give None.
fn pulse_sink(id: &cpal::DeviceId) -> Option<String> {
    (id.host() == cpal::HostId::PulseAudio).then(|| id.id().to_owned())
}

/// The sink to keep the stream on: that of a named device that was found.
fn pin_target(requested: bool, fell_back: bool, sink: Option<&str>) -> Option<&str> {
    sink.filter(|_| requested && !fell_back)
}

/// The output device `wanted` names on `host`, else the default one; the flag
/// is true when `wanted` was given and not used.
fn pick_device(host: &cpal::Host, wanted: Option<&str>) -> (Option<cpal::Device>, bool) {
    let Some(w) = wanted else {
        return (host.default_output_device(), false);
    };
    let found = wanted_id(w, host.id()).and_then(|id| {
        host.output_devices()
            .ok()?
            .find(|d| d.id().ok().as_ref() == Some(&id))
    });
    match found {
        Some(dev) => (Some(dev), false),
        None => {
            tracing::warn!(
                "output device {w} not found on host {}; using the default",
                host.id()
            );
            (host.default_output_device(), true)
        }
    }
}

/// `(id, description)` of the output devices of `cpal::default_host()`, in host order.
pub fn list_devices() -> Vec<(String, String)> {
    let host = cpal::default_host();
    let devices = match host.output_devices() {
        Ok(it) => it,
        Err(e) => {
            tracing::debug!("list output devices: {e}");
            return Vec::new();
        }
    };
    devices
        .filter_map(|d| {
            let id = d.id().ok()?.to_string();
            let desc = d
                .description()
                .map(|x| x.name().to_owned())
                .unwrap_or_else(|_| id.clone());
            Some((id, desc))
        })
        .collect()
}

/// Opens output device `device` of `cpal::default_host()` (PulseAudio when
/// a server answers, else ALSA), or the default device when `device` is None
/// or not found. Does not touch `shared.out_rate`: the
/// caller hands `rate` to the engine together with `ring`, so position and
/// rate change at the same moment. `repaint` wakes the UI when the stream
/// fails for good.
pub fn open(
    shared: Arc<Shared>,
    repaint: egui::Context,
    device: Option<&str>,
) -> anyhow::Result<OutputParts> {
    let device_wanted = device.is_some();
    let host = cpal::default_host();
    let host_id = host.id();
    let (picked, fell_back) = pick_device(&host, device);
    let device = picked.ok_or_else(|| anyhow!("no default output device (host {host_id})"))?;
    let device_name = device.to_string();
    // An unreadable id only means the sink is unknown, not that opening fails.
    let sink = device.id().ok().and_then(|id| pulse_sink(&id));
    let default = device
        .default_output_config()
        .context("default output config")?;
    let rate = default.sample_rate();

    let supported = match device.supported_output_configs() {
        Ok(it) => it.collect(),
        Err(e) => {
            tracing::debug!("supported output configs: {e}");
            Vec::new()
        }
    };
    let attempts = attempt_list(&supported, &default);

    let ring_len = ((rate as f32 * RING_SECONDS) as usize) * 2;
    let mut last_err = None;
    for (format, config) in attempts {
        // Fresh ring, tap and callback state per attempt: a rejected config drops
        // them, so the returned ends always belong to the stream that started.
        let (ring_tx, ring_rx) = rtrb::RingBuffer::<f32>::new(ring_len);
        let (tap_tx, tap_rx) = rtrb::RingBuffer::<f32>::new(TAP_CAPACITY);
        let retired = Arc::new(AtomicBool::new(false));
        let state = CallbackState::new(
            shared.clone(),
            ring_rx,
            tap_tx,
            rate,
            config.channels as usize,
            retired.clone(),
        );
        let stream = match build(&device, format, config, state, repaint.clone()) {
            Ok(stream) => stream,
            Err(e) => {
                // No stream exists here: dropping `state` frees only memory.
                tracing::debug!("stream config {format} {config:?} failed: {e}");
                last_err = Some(e.to_string());
                continue;
            }
        };
        if let Err(e) = stream.play() {
            tracing::debug!("stream config {format} {config:?} failed to start: {e}");
            last_err = Some(e.to_string());
            // The stream may have started and run a callback: retire it so it goes
            // silent and its close is bounded.
            retire(Output {
                _pin: None,
                _stream: Some(stream),
                retired,
            });
            continue;
        }
        tracing::info!(
            "audio output: host {host_id}, {device_name}, {format}, {} ch, {rate} Hz, buffer {:?}",
            config.channels,
            config.buffer_size
        );
        let pin = pin_target(device_wanted, fell_back, sink.as_deref())
            .and_then(|sink| SinkPin::spawn(sink.to_owned()));
        return Ok(OutputParts {
            output: Output {
                _pin: pin,
                _stream: Some(stream),
                retired,
            },
            ring: ring_tx,
            tap: tap_rx,
            rate,
            fell_back,
            sink,
        });
    }
    Err(anyhow!(
        "cannot open output stream (host {host_id}): {}",
        last_err.unwrap_or_default()
    ))
}

/// Closes an old output without blocking for long: its callback goes silent
/// at once and the stream is dropped on a detached thread. A stream whose
/// close hangs (sound server gone) is leaked after `CLOSE_TIMEOUT`.
pub fn retire(old: Output) {
    old.retired.store(true, Ordering::Release);
    if !drop_detached(old, CLOSE_TIMEOUT) {
        tracing::warn!("old audio stream did not close within {CLOSE_TIMEOUT:?}; leaking it");
    }
}

/// Drops `value` on a thread named `audio-close`; true when that finished
/// within `timeout`. The value stays with the thread if it hangs.
fn drop_detached<T: Send + 'static>(value: T, timeout: Duration) -> bool {
    let (tx, rx) = crossbeam_channel::bounded::<()>(1);
    let spawned = std::thread::Builder::new()
        .name("audio-close".into())
        .spawn(move || {
            drop(value);
            let _ = tx.send(());
        });
    match spawned {
        Ok(_) => rx.recv_timeout(timeout).is_ok(),
        Err(e) => {
            // The closure, and the value with it, was dropped inline.
            tracing::warn!("cannot spawn audio-close thread: {e}");
            true
        }
    }
}

/// Preferred device buffer, in frames.
const BUFFER_FRAMES: u32 = 1024;

/// Orders the configs to try: those that support the default rate, stereo
/// first, then more channels, then mono; within that F32 > I32 > I24 > I16 >
/// U16 > the rest. Each gets a fixed 1024-frame buffer (when the device allows
/// it) and then the default buffer. The device default config comes last, so
/// the scoring never does worse than opening the default.
fn attempt_list(
    supported: &[SupportedStreamConfigRange],
    default: &SupportedStreamConfig,
) -> Vec<(SampleFormat, StreamConfig)> {
    let rate = default.sample_rate();
    let mut ranked: Vec<_> = supported
        .iter()
        .filter(|c| c.channels() > 0 && c.contains_rate(rate))
        .filter_map(|c| Some((format_rank(c.sample_format())?, c)))
        .collect();
    ranked.sort_by_key(|&(fmt, c)| (channel_rank(c.channels()), c.channels(), fmt));

    let mut out = Vec::new();
    let mut push = |format: SampleFormat, channels: u16, fixed_ok: bool| {
        let format = playable(format);
        let sizes = [
            fixed_ok.then_some(BufferSize::Fixed(BUFFER_FRAMES)),
            Some(BufferSize::Default),
        ];
        for buffer_size in sizes.into_iter().flatten() {
            let attempt = (
                format,
                StreamConfig {
                    channels,
                    sample_rate: rate,
                    buffer_size,
                },
            );
            if !out.contains(&attempt) {
                out.push(attempt);
            }
        }
    };
    for (_, c) in ranked {
        let fixed_ok = match *c.buffer_size() {
            SupportedBufferSize::Range { min, max } => (min..=max).contains(&BUFFER_FRAMES),
            SupportedBufferSize::Unknown => true,
        };
        push(c.sample_format(), c.channels(), fixed_ok);
    }
    push(default.sample_format(), default.channels().max(1), true);
    out
}

/// Stereo, then surround (extra channels get silence), then mono.
fn channel_rank(channels: u16) -> u8 {
    match channels {
        2 => 0,
        1 => 2,
        _ => 1,
    }
}

/// Lower is better; `None` for formats the callback cannot write (DSD).
fn format_rank(format: SampleFormat) -> Option<u8> {
    Some(match format {
        SampleFormat::F32 => 0,
        SampleFormat::I32 => 1,
        SampleFormat::I24 => 2,
        SampleFormat::I16 => 3,
        SampleFormat::U16 => 4,
        SampleFormat::F64 => 5,
        SampleFormat::U32 => 6,
        SampleFormat::U24 => 7,
        SampleFormat::I64 => 8,
        SampleFormat::U64 => 9,
        SampleFormat::I8 => 10,
        SampleFormat::U8 => 11,
        _ => return None,
    })
}

/// The format `build` will actually open: anything it has no arm for runs as F32.
fn playable(format: SampleFormat) -> SampleFormat {
    if format_rank(format).is_some() {
        format
    } else {
        SampleFormat::F32
    }
}

fn build(
    device: &cpal::Device,
    format: SampleFormat,
    config: StreamConfig,
    state: CallbackState,
    repaint: egui::Context,
) -> Result<cpal::Stream, cpal::Error> {
    // `SampleFormat` is non-exhaustive; unknown formats fall back to f32.
    match format {
        SampleFormat::I8 => build_typed::<i8>(device, config, state, repaint),
        SampleFormat::I16 => build_typed::<i16>(device, config, state, repaint),
        SampleFormat::I24 => build_typed::<I24>(device, config, state, repaint),
        SampleFormat::I32 => build_typed::<i32>(device, config, state, repaint),
        SampleFormat::I64 => build_typed::<i64>(device, config, state, repaint),
        SampleFormat::U8 => build_typed::<u8>(device, config, state, repaint),
        SampleFormat::U16 => build_typed::<u16>(device, config, state, repaint),
        SampleFormat::U24 => build_typed::<U24>(device, config, state, repaint),
        SampleFormat::U32 => build_typed::<u32>(device, config, state, repaint),
        SampleFormat::U64 => build_typed::<u64>(device, config, state, repaint),
        SampleFormat::F64 => build_typed::<f64>(device, config, state, repaint),
        _ => build_typed::<f32>(device, config, state, repaint),
    }
}

fn build_typed<T>(
    device: &cpal::Device,
    config: StreamConfig,
    mut st: CallbackState,
    repaint: egui::Context,
) -> Result<cpal::Stream, cpal::Error>
where
    T: SizedSample + FromSample<f32> + Send + 'static,
{
    let shared = st.shared.clone();
    let retired = st.retired.clone();
    device.build_output_stream::<T, _, _>(
        config,
        move |data: &mut [T], _: &cpal::OutputCallbackInfo| st.fill(data),
        move |e| {
            if on_stream_error(&shared, &retired, &e) {
                repaint.request_repaint();
            }
        },
        None,
    )
}

/// Applies a cpal stream error to `shared`. Returns true when the UI must
/// repaint: the error is the first to report the device lost.
fn on_stream_error(shared: &Shared, retired: &AtomicBool, e: &cpal::Error) -> bool {
    // A leaked stream changes no shared state.
    if retired.load(Ordering::Acquire) {
        return false;
    }
    match e.kind() {
        // Xruns can come in bursts; count them and let the engine log the total.
        cpal::ErrorKind::Xrun => {
            shared.xruns.fetch_add(1, Ordering::Relaxed);
            false
        }
        // The stream keeps running: no realtime priority, or rerouted
        // to a new default device.
        cpal::ErrorKind::RealtimeDenied | cpal::ErrorKind::DeviceChanged => {
            tracing::info!("audio stream: {e}");
            false
        }
        // Anything else may have stopped the stream (device unplugged,
        // sound server restarted); the UI reopens the output.
        _ => {
            if shared.device_lost.swap(true, Ordering::AcqRel) {
                tracing::debug!("audio stream error: {e}");
                false
            } else {
                tracing::warn!("audio stream error: {e}");
                true
            }
        }
    }
}

/// A callback closure for tests: it fills `data` from `ring` through the real
/// fade, EQ, tap and gain path, at `rate` and stereo. The spectrum tap goes to
/// a private ring that the closure keeps open.
#[cfg(test)]
pub(crate) fn test_callback(
    shared: Arc<Shared>,
    ring: rtrb::Consumer<f32>,
    rate: u32,
) -> impl FnMut(&mut [f32]) + Send + 'static {
    let (tap_tx, tap_rx) = rtrb::RingBuffer::<f32>::new(TAP_CAPACITY);
    let mut st = CallbackState::new(
        shared,
        ring,
        tap_tx,
        rate,
        2,
        Arc::new(AtomicBool::new(false)),
    );
    move |data: &mut [f32]| {
        // Kept open so the tap writes do not count as overflow to a dead ring.
        let _tap = &tap_rx;
        st.fill(data);
    }
}

/// `test_callback` with `hook` run between the commit and the `consumed` update.
#[cfg(test)]
pub(crate) fn test_callback_after_commit(
    shared: Arc<Shared>,
    ring: rtrb::Consumer<f32>,
    rate: u32,
    hook: impl FnMut(&Shared) + Send + 'static,
) -> impl FnMut(&mut [f32]) + Send + 'static {
    let (tap_tx, tap_rx) = rtrb::RingBuffer::<f32>::new(TAP_CAPACITY);
    let mut st = CallbackState::new(
        shared,
        ring,
        tap_tx,
        rate,
        2,
        Arc::new(AtomicBool::new(false)),
    );
    st.after_commit = Some(Box::new(hook));
    move |data: &mut [f32]| {
        let _tap = &tap_rx;
        st.fill(data);
    }
}

#[cfg(test)]
type CallbackHook = Box<dyn FnMut(&Shared) + Send>;

struct CallbackState {
    shared: Arc<Shared>,
    ring: rtrb::Consumer<f32>,
    tap: rtrb::Producer<f32>,
    eq: Equalizer,
    channels: usize,
    work: Vec<f32>,
    fade: f32,
    fade_step: f32,
    /// Current left/right gain, ramped per frame toward `channel_gains(...)`.
    gain: (f32, f32),
    gain_step: f32,
    retired: Arc<AtomicBool>,
    #[cfg(test)]
    before_pop: Option<CallbackHook>,
    #[cfg(test)]
    before_commit: Option<CallbackHook>,
    #[cfg(test)]
    after_commit: Option<CallbackHook>,
    #[cfg(test)]
    before_flush_ack: Option<CallbackHook>,
}

impl CallbackState {
    fn new(
        shared: Arc<Shared>,
        ring: rtrb::Consumer<f32>,
        tap: rtrb::Producer<f32>,
        rate: u32,
        channels: usize,
        retired: Arc<AtomicBool>,
    ) -> Self {
        let (gl, gr) = channel_gains(shared.volume.load(), shared.balance.load());
        let s = shared.sleep_gain.load();
        let gain = (gl * s, gr * s);
        Self {
            shared,
            ring,
            tap,
            eq: Equalizer::new(rate as f64),
            channels: channels.max(1),
            work: vec![0.0; WORK_FRAMES * 2],
            fade: 0.0,
            fade_step: 1.0 / (rate as f32 * FADE_SECONDS).max(1.0),
            gain,
            gain_step: 1.0 / (rate as f32 * GAIN_RAMP_SECONDS).max(1.0),
            retired,
            #[cfg(test)]
            before_pop: None,
            #[cfg(test)]
            before_commit: None,
            #[cfg(test)]
            after_commit: None,
            #[cfg(test)]
            before_flush_ack: None,
        }
    }

    fn fill<T: SizedSample + FromSample<f32>>(&mut self, data: &mut [T]) {
        if self.retired.load(Ordering::Acquire) {
            data.fill(T::EQUILIBRIUM);
            return;
        }
        for part in data.chunks_mut(WORK_FRAMES * self.channels) {
            self.fill_chunk(part);
        }
    }

    fn fill_chunk<T: SizedSample + FromSample<f32>>(&mut self, data: &mut [T]) {
        // Cloned so `finish_flush` can borrow `self` mutably; no allocation.
        let shared = Arc::clone(&self.shared);
        let shared = &*shared;
        let ch = self.channels;
        let frames = data.len() / ch;

        // A flush ramps the old audio down first; the ring is cleared and the
        // request acked only once the output is silent.
        let mut flushing = shared.flush.load(Ordering::Acquire);
        if flushing && self.fade <= 0.0 {
            self.finish_flush();
            flushing = false;
        }

        let paused = shared.paused.load(Ordering::Relaxed);
        if paused && self.fade <= 0.0 {
            data.fill(T::EQUILIBRIUM);
            return;
        }

        let work = &mut self.work[..frames * 2];
        let consumed = shared.consumed.load(Ordering::Acquire);
        // Read once: a limit caps the pop, and `commit` compares against this
        // value. Without a limit it is at least `1 << 63` and caps nothing.
        let seen = shared.play_until.load(Ordering::Acquire);
        let until = seen.saturating_sub(consumed);
        let avail = (self.ring.slots() / 2)
            .min(frames)
            .min(until.min(frames as u64) as usize);
        #[cfg(test)]
        if let Some(hook) = self.before_pop.as_mut() {
            hook(shared);
        }
        let (popped, _) = self.ring.pop_partial_slice(&mut work[..avail * 2]);
        let popped = popped.len() / 2;
        #[cfg(test)]
        if let Some(hook) = self.before_commit.as_mut() {
            hook(shared);
        }
        // The commit point, before `consumed` moves: a revoke either wins and
        // limits this chunk, or sees the committed frame and is refused.
        // Frames popped past a limit belong to the revoked successor and are
        // dropped.
        let mut got = 0;
        if popped > 0 {
            let end = shared.commit(seen, consumed + popped as u64);
            got = end.saturating_sub(consumed) as usize;
        }
        #[cfg(test)]
        if let Some(hook) = self.after_commit.as_mut() {
            hook(shared);
        }
        if got > 0 {
            shared.consumed.fetch_add(got as u64, Ordering::SeqCst);
        }
        work[got * 2..].fill(0.0);
        for s in &mut work[..got * 2] {
            if !s.is_finite() {
                *s = 0.0;
            }
        }

        let params = shared.eq_params();
        self.eq.process(&mut work[..got * 2], &params);

        // Spectrum tap: mono, post-EQ, pre-volume.
        let room = self.tap.slots().min(got);
        if let Ok(mut chunk) = self.tap.write_chunk(room) {
            let (a, b) = chunk.as_mut_slices();
            for (i, s) in a.iter_mut().chain(b.iter_mut()).enumerate() {
                *s = (work[i * 2] + work[i * 2 + 1]) * 0.5;
            }
            chunk.commit_all();
        }
        if room < got {
            shared
                .tap_overflow
                .fetch_add((got - room) as u64, Ordering::Relaxed);
        }

        let (gl, gr) = channel_gains(shared.volume.load(), shared.balance.load());
        let s = shared.sleep_gain.load();
        let (gl, gr) = (gl * s, gr * s);
        let target = if paused || flushing { 0.0 } else { 1.0 };
        for (i, out) in data.chunks_exact_mut(ch).enumerate() {
            self.fade = approach(self.fade, target, self.fade_step);
            self.gain.0 = approach(self.gain.0, gl, self.gain_step);
            self.gain.1 = approach(self.gain.1, gr, self.gain_step);
            let l = soft_clip(work[i * 2] * self.gain.0 * self.fade);
            let r = soft_clip(work[i * 2 + 1] * self.gain.1 * self.fade);
            match ch {
                1 => out[0] = T::from_sample((l + r) * 0.5),
                _ => {
                    out[0] = T::from_sample(l);
                    out[1] = T::from_sample(r);
                    for o in &mut out[2..] {
                        *o = T::EQUILIBRIUM;
                    }
                }
            }
        }
        if flushing && self.fade <= 0.0 {
            self.finish_flush();
        }
    }

    /// Drops the old audio and its filter history, then acks the flush request.
    fn finish_flush(&mut self) {
        let n = self.ring.slots();
        if let Ok(chunk) = self.ring.read_chunk(n) {
            chunk.commit_all();
        }
        self.fade = 0.0;
        self.eq.reset();
        self.shared.play_until.store(u64::MAX, Ordering::Release);
        #[cfg(test)]
        if let Some(hook) = self.before_flush_ack.as_mut() {
            hook(&self.shared);
        }
        self.shared.flush.store(false, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpal::Sample;

    use crate::audio::dsp::EqParams;
    use crate::config::BANDS;

    #[test]
    fn wanted_id_pulse_on_pulse() {
        let id = wanted_id("pulseaudio:alsa_output.x", cpal::HostId::PulseAudio).unwrap();
        assert_eq!(id.id(), "alsa_output.x");
    }

    #[test]
    fn wanted_id_other_host_is_none() {
        assert!(wanted_id("pulseaudio:alsa_output.x", cpal::HostId::Alsa).is_none());
    }

    #[test]
    fn pulse_sink_on_pulse() {
        let id = cpal::DeviceId::new(cpal::HostId::PulseAudio, "alsa_output.x");
        assert_eq!(pulse_sink(&id), Some("alsa_output.x".to_owned()));
    }

    #[test]
    fn pulse_sink_other_host_is_none() {
        let id = cpal::DeviceId::new(cpal::HostId::Alsa, "alsa_output.x");
        assert!(pulse_sink(&id).is_none());
    }

    #[test]
    fn pin_target_table() {
        assert_eq!(pin_target(true, false, Some("A")), Some("A"));
        assert_eq!(pin_target(true, true, Some("A")), None, "fallback");
        assert_eq!(pin_target(false, false, Some("A")), None, "system default");
        assert_eq!(pin_target(true, false, None), None, "not a pulse sink");
    }

    #[test]
    fn wanted_id_alsa_keeps_colon_in_name() {
        let id = wanted_id("alsa:hw:0,0", cpal::HostId::Alsa).unwrap();
        assert_eq!(id.id(), "hw:0,0");
    }

    #[test]
    fn wanted_id_unparsable_is_none() {
        assert!(wanted_id("nocolon", cpal::HostId::Alsa).is_none());
        assert!(wanted_id("nosuchhost:x", cpal::HostId::Alsa).is_none());
    }

    fn range(
        channels: u16,
        min: u32,
        max: u32,
        format: SampleFormat,
    ) -> SupportedStreamConfigRange {
        SupportedStreamConfigRange::new(
            channels,
            min,
            max,
            SupportedBufferSize::Range { min: 64, max: 8192 },
            format,
        )
    }

    #[test]
    fn attempt_list_scores_channels_then_format_and_ends_with_default() {
        let supported = [
            range(1, 8000, 192000, SampleFormat::F32),
            range(2, 8000, 192000, SampleFormat::I16),
            range(6, 8000, 192000, SampleFormat::F32),
            range(2, 8000, 192000, SampleFormat::I24),
            range(2, 8000, 44100, SampleFormat::F32), // no 48 kHz
            range(2, 8000, 192000, SampleFormat::DsdU8),
        ];
        let default = range(2, 8000, 192000, SampleFormat::I16).with_sample_rate(48000);
        let got: Vec<_> = attempt_list(&supported, &default)
            .into_iter()
            .map(|(f, c)| (c.channels, f, c.buffer_size))
            .collect();
        let fixed = BufferSize::Fixed(BUFFER_FRAMES);
        let def = BufferSize::Default;
        assert_eq!(
            got,
            [
                (2, SampleFormat::I24, fixed),
                (2, SampleFormat::I24, def),
                (2, SampleFormat::I16, fixed),
                (2, SampleFormat::I16, def),
                (6, SampleFormat::F32, fixed),
                (6, SampleFormat::F32, def),
                (1, SampleFormat::F32, fixed),
                (1, SampleFormat::F32, def),
            ]
        );
    }

    #[test]
    fn attempt_list_falls_back_to_default_without_ranges() {
        let default = range(2, 8000, 192000, SampleFormat::DsdU16).with_sample_rate(44100);
        let got = attempt_list(&[], &default);
        assert_eq!(got.len(), 2);
        assert!(
            got.iter()
                .all(|(f, c)| *f == SampleFormat::F32 && c.channels == 2 && c.sample_rate == 44100)
        );
        assert_eq!(got[1].1.buffer_size, BufferSize::Default);
    }

    const RATE: u32 = 48000;

    /// A stereo callback at 48 kHz on plain ring ends. Returns the engine side
    /// of the ring, the UI side of the tap and the state under test.
    fn callback(
        shared: &Arc<Shared>,
        ring_len: usize,
        tap_len: usize,
    ) -> (rtrb::Producer<f32>, rtrb::Consumer<f32>, CallbackState) {
        callback_ch(shared, ring_len, tap_len, 2)
    }

    /// Like `callback` with `channels` output channels.
    fn callback_ch(
        shared: &Arc<Shared>,
        ring_len: usize,
        tap_len: usize,
        channels: usize,
    ) -> (rtrb::Producer<f32>, rtrb::Consumer<f32>, CallbackState) {
        let (ring_tx, ring_rx) = rtrb::RingBuffer::<f32>::new(ring_len);
        let (tap_tx, tap_rx) = rtrb::RingBuffer::<f32>::new(tap_len);
        let st = CallbackState::new(
            shared.clone(),
            ring_rx,
            tap_tx,
            RATE,
            channels,
            Arc::new(AtomicBool::new(false)),
        );
        (ring_tx, tap_rx, st)
    }

    fn push(ring: &mut rtrb::Producer<f32>, frames: &[(f32, f32)]) {
        for &(l, r) in frames {
            ring.push(l).unwrap();
            ring.push(r).unwrap();
        }
    }

    /// Runs the callback over an empty ring long enough for the fade-in to finish.
    fn warm_up(st: &mut CallbackState) {
        st.fill(&mut vec![0.0f32; 2048 * st.channels]);
        assert_eq!(st.fade, 1.0);
    }

    #[test]
    fn fill_flush_ack_clears_ring_and_flag() {
        let shared = Arc::new(Shared::new(1.0, 0.0));
        let (mut ring, _tap, mut st) = callback(&shared, 1024, 64);
        push(&mut ring, &[(0.5, 0.5); 100]);
        shared.flush.store(true, Ordering::Release);

        let mut out = [1.0f32; 64];
        st.fill(&mut out);

        assert!(!shared.flush.load(Ordering::Acquire));
        assert_eq!(ring.slots(), 1024, "ring still holds samples");
        assert_eq!(shared.consumed.load(Ordering::Acquire), 0);
        assert!(out.iter().all(|&s| s == 0.0));
    }

    /// Frames in one fade ramp at the test rate.
    const FADE_FRAMES: usize = (RATE as f32 * FADE_SECONDS) as usize;

    fn tone(n: usize) -> f32 {
        0.5 * (2.0 * std::f32::consts::PI * 440.0 * n as f32 / RATE as f32).sin()
    }

    /// A playing callback with 4096 tone frames queued and 256 already played.
    fn playing_tone(shared: &Arc<Shared>) -> (rtrb::Producer<f32>, CallbackState) {
        let (mut ring, _tap, mut st) = callback(shared, 8192, 4096);
        warm_up(&mut st);
        let frames: Vec<(f32, f32)> = (0..4096).map(|n| (tone(n), tone(n))).collect();
        push(&mut ring, &frames);
        st.fill(&mut [0.0f32; 256 * 2]);
        (ring, st)
    }

    #[test]
    fn fill_flush_ramps_old_audio_down_before_ack() {
        let shared = Arc::new(Shared::new(1.0, 0.0));
        let (ring, mut st) = playing_tone(&shared);
        shared.flush.store(true, Ordering::Release);

        let frames = FADE_FRAMES + 224;
        let mut out = vec![1.0f32; frames * 2];
        st.fill(&mut out);

        for i in 0..frames {
            let want = tone(256 + i) * (1.0 - (i + 1) as f32 / FADE_FRAMES as f32).max(0.0);
            assert!(
                (out[i * 2] - want).abs() < 1e-3,
                "frame {i}: {} vs {want}",
                out[i * 2]
            );
        }
        assert!(out[FADE_FRAMES * 2..].iter().all(|&s| s == 0.0));
        assert!(!shared.flush.load(Ordering::Acquire));
        assert_eq!(ring.slots(), 8192, "ring not cleared");
        assert_eq!(shared.consumed.load(Ordering::Acquire), 256 + frames as u64);
    }

    #[test]
    fn fill_flush_ramp_spans_small_buffers() {
        let shared = Arc::new(Shared::new(1.0, 0.0));
        let (_ring, mut st) = playing_tone(&shared);
        shared.flush.store(true, Ordering::Release);

        let calls = FADE_FRAMES.div_ceil(64) + 1;
        for call in 1..=calls {
            let mut out = [0.0f32; 64 * 2];
            st.fill(&mut out);
            let peak = out.iter().step_by(2).fold(0.0f32, |m, s| m.max(s.abs()));
            let envelope = 1.0 - ((call - 1) * 64) as f32 / FADE_FRAMES as f32;
            assert!(peak <= envelope * 0.5 + 1e-3, "call {call}: peak {peak}");
            assert_eq!(
                shared.flush.load(Ordering::Acquire),
                call < calls,
                "flush state after call {call}"
            );
        }
    }

    #[test]
    fn fill_stops_at_play_until() {
        let shared = Arc::new(Shared::new(1.0, 0.0));
        let (ring, mut st) = playing_tone(&shared);
        shared.play_until.store(256 + 100, Ordering::Release);

        let mut out = vec![1.0f32; 200 * 2];
        st.fill(&mut out);

        assert_eq!(shared.consumed.load(Ordering::Acquire), 356);
        for i in 0..100 {
            assert!((out[i * 2] - tone(256 + i)).abs() < 1e-3, "frame {i}");
        }
        assert!(out[100 * 2..].iter().all(|&s| s == 0.0));
        assert_eq!(
            ring.slots(),
            8192 - (4096 - 356) * 2,
            "ring frames lost before the mark"
        );
    }

    #[test]
    fn fill_honors_limit_set_between_load_and_pop() {
        let shared = Arc::new(Shared::new(1.0, 0.0));
        let (ring, mut st) = playing_tone(&shared);
        // playing_tone has consumed 256 frames. The limit arrives after the
        // callback computed `avail` and before it pops.
        st.before_pop = Some(Box::new(|shared| {
            shared.play_until.store(356, Ordering::Release);
        }));

        let mut out = vec![1.0f32; 200 * 2];
        st.fill(&mut out);

        assert_eq!(shared.consumed.load(Ordering::Acquire), 356);
        for i in 0..100 {
            assert!((out[i * 2] - tone(256 + i)).abs() < 1e-3, "frame {i}");
        }
        assert!(out[100 * 2..].iter().all(|&s| s == 0.0));
        assert_eq!(
            ring.slots(),
            8192 - (4096 - 456) * 2,
            "popped frames not dropped"
        );
    }

    #[test]
    fn revoke_between_pop_and_commit_wins() {
        let shared = Arc::new(Shared::new(1.0, 0.0));
        let (ring, mut st) = playing_tone(&shared);
        // playing_tone has consumed 256 frames. The revoke arrives after the
        // pop and before the commit.
        st.before_commit = Some(Box::new(|shared| {
            assert!(shared.revoke_at(356), "revoke before the commit is late");
        }));

        let mut out = vec![1.0f32; 200 * 2];
        st.fill(&mut out);

        assert_eq!(shared.consumed.load(Ordering::Acquire), 356);
        for i in 0..100 {
            assert!((out[i * 2] - tone(256 + i)).abs() < 1e-3, "frame {i}");
        }
        assert!(out[100 * 2..].iter().all(|&s| s == 0.0));
        assert_eq!(
            ring.slots(),
            8192 - (4096 - 456) * 2,
            "popped frames not dropped"
        );
    }

    #[test]
    fn revoke_between_commit_and_consumed_is_late() {
        let shared = Arc::new(Shared::new(1.0, 0.0));
        let (_ring, mut st) = playing_tone(&shared);
        // The commit covers frame 456 while `consumed` still reads 256.
        st.after_commit = Some(Box::new(|shared| {
            assert!(!shared.revoke_at(356), "revoke after the commit won");
        }));

        let mut out = vec![1.0f32; 200 * 2];
        st.fill(&mut out);

        assert_eq!(shared.consumed.load(Ordering::Acquire), 456);
        for i in 0..200 {
            assert!((out[i * 2] - tone(256 + i)).abs() < 1e-3, "frame {i}");
        }
        assert_eq!(shared.play_limit(), None);
    }

    #[test]
    fn flush_ack_clears_play_until() {
        let shared = Arc::new(Shared::new(1.0, 0.0));
        let (_ring, mut st) = playing_tone(&shared);
        shared.play_until.store(300, Ordering::Release);
        shared.flush.store(true, Ordering::Release);
        let hooked = Arc::new(AtomicBool::new(false));
        let flag = hooked.clone();
        st.before_flush_ack = Some(Box::new(move |shared| {
            assert!(
                shared.flush.load(Ordering::Acquire),
                "flush acknowledged before play_until was cleared"
            );
            assert_eq!(
                shared.play_until.load(Ordering::Acquire),
                u64::MAX,
                "play_until not cleared before the flush acknowledgement"
            );
            flag.store(true, Ordering::Release);
        }));

        let mut out = vec![1.0f32; (FADE_FRAMES + 224) * 2];
        st.fill(&mut out);

        assert!(hooked.load(Ordering::Acquire), "flush ack hook never ran");
        assert_eq!(shared.play_until.load(Ordering::Acquire), u64::MAX);
        assert!(!shared.flush.load(Ordering::Acquire));
    }

    #[test]
    fn fill_flush_while_paused_acks_at_once() {
        let shared = Arc::new(Shared::new(1.0, 0.0));
        let (mut ring, _tap, mut st) = callback(&shared, 1024, 64);
        warm_up(&mut st);
        shared.paused.store(true, Ordering::Relaxed);
        st.fill(&mut vec![0.0f32; (FADE_FRAMES + 64) * 2]);
        push(&mut ring, &[(0.5, 0.5); 100]);
        shared.flush.store(true, Ordering::Release);

        let mut out = [1.0f32; 64 * 2];
        st.fill(&mut out);

        assert!(!shared.flush.load(Ordering::Acquire));
        assert_eq!(ring.slots(), 1024);
        assert!(out.iter().all(|&s| s == 0.0));
    }

    #[test]
    fn stream_error_mapping() {
        use cpal::ErrorKind::{BackendError, DeviceChanged, RealtimeDenied, Xrun};
        let live = AtomicBool::new(false);
        let shared = Shared::new(1.0, 0.0);
        let report = |shared: &Shared, retired: &AtomicBool, kind| {
            on_stream_error(shared, retired, &cpal::Error::new(kind))
        };
        let lost = |shared: &Shared| shared.device_lost.load(Ordering::Acquire);
        let xruns = |shared: &Shared| shared.xruns.load(Ordering::Relaxed);

        assert!(!report(&shared, &live, Xrun));
        assert_eq!(xruns(&shared), 1);
        assert!(!lost(&shared));

        assert!(!report(&shared, &live, DeviceChanged));
        assert!(!report(&shared, &live, RealtimeDenied));
        assert_eq!(xruns(&shared), 1);
        assert!(!lost(&shared));

        assert!(report(&shared, &live, BackendError));
        assert!(!report(&shared, &live, BackendError));
        assert!(lost(&shared));

        let fresh = Shared::new(1.0, 0.0);
        assert!(!report(&fresh, &AtomicBool::new(true), BackendError));
        assert!(!lost(&fresh));
    }

    #[test]
    fn fill_retired_outputs_silence_and_touches_nothing() {
        let shared = Arc::new(Shared::new(1.0, 0.0));
        let (mut ring, _tap, mut st) = callback(&shared, 1024, 64);
        push(&mut ring, &[(0.5, 0.5); 100]);
        shared.flush.store(true, Ordering::Release);
        let slots = ring.slots();
        st.retired.store(true, Ordering::Release);

        let mut f = [1.0f32; 64];
        st.fill(&mut f);
        let mut u = [1u16; 64];
        st.fill(&mut u);

        assert!(f.iter().all(|&s| s == f32::EQUILIBRIUM));
        assert!(u.iter().all(|&s| s == u16::EQUILIBRIUM));
        assert!(shared.flush.load(Ordering::Acquire));
        assert_eq!(shared.consumed.load(Ordering::Acquire), 0);
        assert_eq!(ring.slots(), slots);
    }

    #[test]
    fn fill_mono_output_averages_and_six_channels_zero_fill() {
        let shared = Arc::new(Shared::new(1.0, 0.0));
        let frames = [(0.6f32, 0.2f32); 32];

        let (mut ring, _tap, mut st) = callback_ch(&shared, 1024, 64, 1);
        warm_up(&mut st);
        push(&mut ring, &frames);
        let mut out = [9.0f32; 32];
        st.fill(&mut out);
        let g = st.gain.0;
        let want = (soft_clip(0.6 * g) + soft_clip(0.2 * g)) * 0.5;
        assert!(
            out.iter().all(|&s| (s - want).abs() < 1e-6),
            "{out:?} vs {want}"
        );

        let (mut ring, _tap, mut st) = callback_ch(&shared, 1024, 64, 6);
        warm_up(&mut st);
        push(&mut ring, &frames);
        let mut f = [9.0f32; 32 * 6];
        st.fill(&mut f);
        let g = st.gain.0;
        for frame in f.as_chunks::<6>().0 {
            assert!((frame[0] - soft_clip(0.6 * g)).abs() < 1e-6, "{frame:?}");
            assert!((frame[1] - soft_clip(0.2 * g)).abs() < 1e-6, "{frame:?}");
            assert!(
                frame[2..].iter().all(|&s| s == f32::EQUILIBRIUM),
                "{frame:?}"
            );
        }

        let (mut ring, _tap, mut st) = callback_ch(&shared, 1024, 64, 6);
        warm_up(&mut st);
        push(&mut ring, &frames);
        let mut u = [9u16; 32 * 6];
        st.fill(&mut u);
        let g = st.gain.0;
        let want = [0.6f32, 0.2].map(|v| u16::from_sample(soft_clip(v * g)));
        for frame in u.as_chunks::<6>().0 {
            assert!(
                frame[2..].iter().all(|&s| s == u16::EQUILIBRIUM),
                "{frame:?}"
            );
            for (got, want) in frame[..2].iter().zip(want) {
                assert!(got.abs_diff(want) <= 1, "{frame:?} want {want}");
            }
        }
    }

    #[test]
    fn fill_fades_in_after_flush_ack() {
        let shared = Arc::new(Shared::new(1.0, 0.0));
        let (mut ring, mut st) = playing_tone(&shared);
        shared.flush.store(true, Ordering::Release);
        st.fill(&mut vec![0.0f32; (FADE_FRAMES + 224) * 2]);
        assert!(!shared.flush.load(Ordering::Acquire));

        push(&mut ring, &[(0.5, 0.5); 600]);
        let mut out = vec![0.0f32; 600 * 2];
        st.fill(&mut out);
        let g = st.gain.0;
        assert!(out[0] < 0.01, "first sample {}", out[0]);
        for i in 0..600 {
            let ramp = ((i + 1) as f32 / FADE_FRAMES as f32).min(1.0);
            let want = soft_clip(0.5 * g * ramp);
            assert!(
                (out[i * 2] - want).abs() < 1e-3,
                "frame {i}: {} vs {want}",
                out[i * 2]
            );
            if i > 0 {
                assert!(out[i * 2] >= out[(i - 1) * 2], "frame {i} decreased");
            }
        }
    }

    #[test]
    fn fill_pause_ramps_down_then_consumes_nothing() {
        let shared = Arc::new(Shared::new(1.0, 0.0));
        let (_ring, mut st) = playing_tone(&shared);
        shared.paused.store(true, Ordering::Relaxed);

        let frames = FADE_FRAMES + 64;
        let mut out = vec![1.0f32; frames * 2];
        st.fill(&mut out);
        for i in 0..frames {
            let want = tone(256 + i) * (1.0 - (i + 1) as f32 / FADE_FRAMES as f32).max(0.0);
            assert!(
                (out[i * 2] - want).abs() < 1e-3,
                "frame {i}: {} vs {want}",
                out[i * 2]
            );
        }

        let consumed = shared.consumed.load(Ordering::Acquire);
        let mut again = vec![1.0f32; 128 * 2];
        st.fill(&mut again);
        assert!(again.iter().all(|&s| s == 0.0));
        assert_eq!(shared.consumed.load(Ordering::Acquire), consumed);
    }

    #[test]
    fn drop_detached_returns_false_when_drop_blocks() {
        struct Slow(crossbeam_channel::Receiver<()>);
        impl Drop for Slow {
            fn drop(&mut self) {
                let _ = self.0.recv();
            }
        }
        let (tx, rx) = crossbeam_channel::unbounded();
        assert!(!drop_detached(Slow(rx), Duration::from_millis(50)));
        // Release the detached thread.
        tx.send(()).unwrap();
        assert!(drop_detached(5u32, Duration::from_millis(500)));
    }

    #[test]
    fn fill_paused_at_fade_zero_outputs_equilibrium_and_consumes_nothing() {
        let shared = Arc::new(Shared::new(1.0, 0.0));
        let (mut ring, _tap, mut st) = callback(&shared, 1024, 64);
        push(&mut ring, &[(0.5, 0.5); 64]);
        shared.paused.store(true, Ordering::Relaxed);

        // u16 silence is the midpoint, not 0.
        let mut out = [0u16; 64];
        st.fill(&mut out);

        assert!(out.iter().all(|&s| s == u16::EQUILIBRIUM));
        assert_eq!(ring.slots(), 1024 - 128);
        assert_eq!(shared.consumed.load(Ordering::Acquire), 0);
    }

    #[test]
    fn fill_underrun_zero_fills_and_counts_only_popped_frames() {
        let shared = Arc::new(Shared::new(1.0, 0.0));
        let (mut ring, _tap, mut st) = callback(&shared, 1024, 64);
        push(&mut ring, &[(0.5, -0.5); 10]);

        let mut out = [1.0f32; 64 * 2];
        st.fill(&mut out);

        assert_eq!(shared.consumed.load(Ordering::Acquire), 10);
        assert_eq!(ring.slots(), 1024);
        assert!(out[..20].iter().all(|&s| s != 0.0));
        assert!(out[20..].iter().all(|&s| s == 0.0));
    }

    #[test]
    fn fill_taps_mono_post_eq_and_counts_tap_overflow() {
        let shared = Arc::new(Shared::new(0.5, 0.0));
        let params = EqParams {
            enabled: true,
            preamp_db: -6.0,
            bands_db: [0.0; BANDS],
        };
        shared.set_eq(&params);
        let (mut ring, mut tap, mut st) = callback(&shared, 1024, 16);
        let input: Vec<(f32, f32)> = (0..64)
            .map(|i| {
                let x = (i as f32 * 0.3).sin();
                (0.6 * x, 0.2 * x)
            })
            .collect();
        push(&mut ring, &input);

        st.fill(&mut [0.0f32; 64 * 2]);

        // Same EQ run separately on the same input: the tap must match it exactly.
        let mut expect: Vec<f32> = input.iter().flat_map(|&(l, r)| [l, r]).collect();
        Equalizer::new(RATE as f64).process(&mut expect, &params);
        let got: Vec<f32> = std::iter::from_fn(|| tap.pop().ok()).collect();
        assert_eq!(got.len(), 16);
        for (i, &s) in got.iter().enumerate() {
            let want = (expect[i * 2] + expect[i * 2 + 1]) * 0.5;
            let raw = (input[i].0 + input[i].1) * 0.5;
            assert!((s - want).abs() < 1e-6, "frame {i}: {s} vs {want}");
            if raw.abs() > 0.05 {
                assert!((s - raw).abs() > 1e-3, "frame {i} is not post-EQ");
            }
        }
        assert_eq!(shared.tap_overflow.load(Ordering::Relaxed), 64 - 16);
    }

    #[test]
    fn fill_i16_maps_full_scale_through_soft_clip() {
        let shared = Arc::new(Shared::new(1.0, 0.0));
        let (mut ring, _tap, mut st) = callback(&shared, 1024, 64);
        warm_up(&mut st);
        push(&mut ring, &[(1.0, -1.0); 16]);

        let mut out = [0i16; 16 * 2];
        st.fill(&mut out);

        let want = soft_clip(1.0) * i16::MAX as f32;
        for &[l, r] in out.as_chunks::<2>().0 {
            assert!((l as f32 - want).abs() <= 2.0, "{} vs {want}", l);
            assert!((r as f32 + want).abs() <= 2.0, "{} vs -{want}", r);
        }
    }

    #[test]
    fn fill_ramps_volume_step_over_ten_ms() {
        let shared = Arc::new(Shared::new(0.0, 0.0));
        let (mut ring, _tap, mut st) = callback(&shared, 4096, 64);
        warm_up(&mut st);
        assert_eq!(st.gain, (0.0, 0.0));
        shared.volume.store(1.0);
        push(&mut ring, &[(0.5, 0.5); 600]);

        let mut out = [0.0f32; 600 * 2];
        st.fill(&mut out);

        let left: Vec<f32> = out.iter().step_by(2).copied().collect();
        assert!(left[0] < 0.002, "first frame {}", left[0]);
        assert!((left[240] - 0.25).abs() < 0.005, "mid-ramp {}", left[240]);
        assert!((left[480] - 0.5).abs() < 1e-6, "frame 480 {}", left[480]);
        assert!(left.windows(2).all(|w| w[1] >= w[0]));
    }

    #[test]
    fn fill_nan_volume_ramps_to_silence_not_noise() {
        let shared = Arc::new(Shared::new(1.0, 0.0));
        let (mut ring, _tap, mut st) = callback(&shared, 4096, 64);
        warm_up(&mut st);
        shared.volume.store(f32::NAN);
        push(&mut ring, &[(0.5, 0.5); 600]);

        let mut out = [0.0f32; 600 * 2];
        st.fill(&mut out);

        assert!(out.iter().all(|s| s.is_finite() && s.abs() <= 0.5));
        assert_eq!(out[599 * 2], 0.0);
    }

    #[test]
    fn fill_longer_than_work_buffer_does_not_grow_it() {
        let shared = Arc::new(Shared::new(1.0, 0.0));
        let (mut ring, _tap, mut st) = callback(&shared, 2 * 12000, 64);
        warm_up(&mut st);
        push(&mut ring, &[(0.5, 0.5); 10000]);
        let before = shared.consumed.load(Ordering::Acquire);

        let mut out = vec![0.0f32; 10000 * 2];
        st.fill(&mut out);

        assert_eq!(st.work.len(), WORK_FRAMES * 2);
        assert_eq!(shared.consumed.load(Ordering::Acquire) - before, 10000);
        let want = soft_clip(0.5 * st.gain.0);
        for (i, s) in out.iter().enumerate() {
            assert!((s - want).abs() < 1e-6, "sample {i}: {s} vs {want}");
        }
    }

    #[test]
    fn fill_scales_by_sleep_gain() {
        let shared = Arc::new(Shared::new(1.0, 0.0));
        let (mut ring, _tap, mut st) = callback(&shared, 4096, 64);
        warm_up(&mut st);
        shared.sleep_gain.store(0.5);
        push(&mut ring, &[(0.5, 0.5); 600]);

        let mut out = [0.0f32; 600 * 2];
        st.fill(&mut out);

        let left: Vec<f32> = out.iter().step_by(2).copied().collect();
        assert!((left[0] - 0.5).abs() < 5e-3, "frame 0 {}", left[0]);
        assert!((left[480] - 0.25).abs() < 1e-3, "frame 480 {}", left[480]);
    }

    #[test]
    fn fill_applies_db_taper() {
        let shared = Arc::new(Shared::new(0.5, 0.0));
        let (mut ring, _tap, mut st) = callback(&shared, 4096, 64);
        warm_up(&mut st);
        push(&mut ring, &[(0.5, 0.5); 600]);

        let mut out = [0.0f32; 600 * 2];
        st.fill(&mut out);

        let want = 0.5 * 0.056234;
        assert!(
            (out[480 * 2] - want).abs() < 1e-4,
            "frame 480 {}",
            out[480 * 2]
        );
    }

    #[test]
    fn callback_outputs_finite_on_nan_input() {
        let run = |input: &[(f32, f32)]| -> Vec<f32> {
            let shared = Arc::new(Shared::new(1.0, 0.0));
            let mut bands = [0.0f32; BANDS];
            bands[0] = 6.0;
            shared.set_eq(&EqParams {
                enabled: true,
                preamp_db: -3.0,
                bands_db: bands,
            });
            let (mut ring, _tap, mut st) = callback(&shared, 2048, 64);
            warm_up(&mut st);
            push(&mut ring, input);
            let mut out = vec![0.0f32; input.len() * 2];
            st.fill(&mut out);
            out
        };
        let mut frames = vec![(f32::NAN, f32::INFINITY), (f32::NEG_INFINITY, 0.5)];
        frames.extend_from_slice(&[(0.5, 0.5); 400]);
        let got = run(&frames);

        assert!(
            got.iter().all(|s| s.is_finite()),
            "non-finite output: {:?}",
            got.iter()
                .enumerate()
                .filter(|(_, s)| !s.is_finite())
                .take(4)
                .collect::<Vec<_>>()
        );
        let mut clean = vec![(0.0, 0.0), (0.0, 0.5)];
        clean.extend_from_slice(&[(0.5, 0.5); 400]);
        assert_eq!(
            got,
            run(&clean),
            "bad samples polluted the following output"
        );
    }
}
