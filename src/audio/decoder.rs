//! symphonia 0.6 wrapper producing interleaved stereo f32. Opus decodes through
//! the libopus adapter.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use anyhow::{Context, anyhow};
use symphonia::core::codecs::audio::well_known::{
    CODEC_ID_AAC, CODEC_ID_MP1, CODEC_ID_MP2, CODEC_ID_MP3, CODEC_ID_OPUS,
};
use symphonia::core::codecs::audio::{AudioCodecParameters, AudioDecoder, AudioDecoderOptions};
use symphonia::core::codecs::registry::CodecRegistry;
use symphonia::core::errors::{Error, SeekErrorKind};
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::well_known::{
    FORMAT_ID_FLAC, FORMAT_ID_ISOMP4, FORMAT_ID_MKV, FORMAT_ID_OGG,
};
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, Track, TrackType};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::packet::Packet;
use symphonia::core::units::{Duration as Ticks, TimeBase, Timestamp};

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

/// Plain words for an error, put around it with `context` where it is made: `{e:#}` gives the
/// words and then the raw chain.
pub(crate) struct Plain(pub(crate) &'static str);

impl std::fmt::Display for Plain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::fmt::Debug for Plain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(self, f)
    }
}

/// What to tell the user of `e`: its words, or the whole chain of an error without any.
pub(crate) fn plain_words(e: &anyhow::Error) -> String {
    match e.downcast_ref::<Plain>() {
        Some(words) => words.to_string(),
        None => format!("{e:#}"),
    }
}

const MISSING: Plain = Plain("The file is missing");
const NO_PERMISSION: Plain = Plain("No permission to read the file");
const CANNOT_READ: Plain = Plain("The file cannot be read");
const EMPTY: Plain = Plain("The file is empty");
const NOT_SUPPORTED: Plain = Plain("Not a supported audio file, or damaged");
pub(crate) const NO_SOUND: Plain = Plain("The file has no sound");
const NO_KNOWN_SOUND: Plain = Plain("The file has no sound in a supported format");
const AAC_CHANNELS: Plain = Plain("AAC with more than two channels is not supported");
const AAC_KIND: Plain = Plain("This kind of AAC (often HE-AAC) is not supported");
const OPUS_CHANNELS: Plain = Plain("Opus with more than two channels is not supported");
const OTHER_CODEC: Plain = Plain("The sound format of this file is not supported");
pub(crate) const DAMAGED: &str = "The file is damaged";
const ENDS_EARLIER: Plain = Plain("Cannot go there: the file ends earlier");
const CANNOT_MOVE: Plain = Plain("Cannot move the position in this file");

/// The words for a file that cannot be opened.
fn open_words(kind: std::io::ErrorKind) -> Plain {
    match kind {
        std::io::ErrorKind::NotFound => MISSING,
        std::io::ErrorKind::PermissionDenied => NO_PERMISSION,
        _ => CANNOT_READ,
    }
}

/// `File::open`, `stat` or `seek` of `path` failed.
fn open_error(e: std::io::Error, what: &str, path: &Path) -> anyhow::Error {
    let words = open_words(e.kind());
    anyhow::Error::new(e)
        .context(format!("{what} {}", path.display()))
        .context(words)
}

/// The words for a reader without an audio track. A track without parameters is sound of a codec
/// that symphonia does not know, or data.
fn no_audio_words(reader: &dyn FormatReader) -> Plain {
    if reader.tracks().iter().any(|t| t.codec_params.is_none()) {
        NO_KNOWN_SOUND
    } else {
        NO_SOUND
    }
}

/// A seek of a reader failed.
fn seek_error(e: Error) -> anyhow::Error {
    let words = match &e {
        Error::SeekError(SeekErrorKind::OutOfRange) => ENDS_EARLIER,
        Error::IoError(io) if io.kind() == std::io::ErrorKind::UnexpectedEof => ENDS_EARLIER,
        _ => CANNOT_MOVE,
    };
    anyhow!("seek failed: {e}").context(words)
}

#[derive(Debug, Clone, PartialEq)]
pub struct TrackInfo {
    pub path: PathBuf,
    /// `None` while nothing names it, never 0; the first packet tells it.
    pub sample_rate: Option<u32>,
    /// `None` while nothing names it, never 0; the first packet tells it.
    pub channels: Option<usize>,
    pub duration: Option<Duration>,
    /// Average bitrate in kbps over the duration: of the audio samples for mp4, else of the file.
    pub kbps: Option<u32>,
    pub codec: String,
}

/// One logical link of a chained Ogg file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OggLink {
    /// Byte offset of the link's first BOS page.
    pub offset: u64,
    /// Sum of the durations of all earlier links.
    pub start: Duration,
    /// (last granule - origin) / rate of the link's audio stream.
    pub duration: Duration,
}

const OGG_HEADER_LEN: usize = 27;
const OGG_MAX_PAGE: usize = OGG_HEADER_LEN + 255 + 255 * 255;

struct PageHeader {
    bos: bool,
    granule: i64,
    serial: u32,
    /// Header (27 + lacing bytes) plus body.
    header_len: u64,
    body_len: u64,
}

/// Reads one page header. `Ok(None)` at a clean EOF before the first byte.
fn read_page_header<R: Read>(r: &mut R) -> std::io::Result<Option<PageHeader>> {
    let mut h = [0u8; OGG_HEADER_LEN];
    let mut got = 0;
    while got < h.len() {
        match r.read(&mut h[got..])? {
            0 if got == 0 => return Ok(None),
            0 => return Err(std::io::ErrorKind::UnexpectedEof.into()),
            n => got += n,
        }
    }
    if &h[..4] != b"OggS" || h[4] != 0 {
        return Err(std::io::Error::other("not an ogg page"));
    }
    let mut lacing = [0u8; 255];
    let lacing = &mut lacing[..h[26] as usize];
    r.read_exact(lacing)?;
    Ok(Some(PageHeader {
        bos: h[5] & 0x02 != 0,
        granule: i64::from_le_bytes(h[6..14].try_into().unwrap()),
        serial: u32::from_le_bytes(h[14..18].try_into().unwrap()),
        header_len: (OGG_HEADER_LEN + lacing.len()) as u64,
        body_len: lacing.iter().map(|&b| b as u64).sum(),
    }))
}

/// Serial of the last page when it ends exactly at the end of `r` (`len` bytes), or else of
/// the last complete page when the bytes behind it begin another page.
fn last_page_serial<R: Read + Seek>(r: &mut R, len: u64) -> Option<u32> {
    let tail_len = len.min(2 * OGG_MAX_PAGE as u64);
    r.seek(SeekFrom::Start(len - tail_len)).ok()?;
    let mut tail = vec![0u8; tail_len as usize];
    r.read_exact(&mut tail).ok()?;
    let page = |i: usize| -> Option<(usize, u32)> {
        if &tail[i..i + 4] != b"OggS" || tail[i + 4] != 0 {
            return None;
        }
        let ns = tail[i + 26] as usize;
        let lacing = tail.get(i + OGG_HEADER_LEN..i + OGG_HEADER_LEN + ns)?;
        let body: usize = lacing.iter().map(|&b| b as usize).sum();
        let end = i + OGG_HEADER_LEN + ns + body;
        let serial = u32::from_le_bytes(tail[i + 14..i + 18].try_into().unwrap());
        Some((end, serial))
    };
    let starts = 0..tail.len().saturating_sub(OGG_HEADER_LEN - 1);
    if let Some((_, serial)) = starts.clone().rev().find_map(|i| {
        let (end, serial) = page(i)?;
        (end == tail.len()).then_some((end, serial))
    }) {
        return Some(serial);
    }
    let (end, serial) = starts.rev().find_map(|i| {
        let (end, serial) = page(i)?;
        (end <= tail.len()).then_some((end, serial))
    })?;
    let rest = &tail[end..];
    let another = if rest.len() < 4 {
        !rest.is_empty() && b"OggS".starts_with(rest)
    } else {
        rest.starts_with(b"OggS")
    };
    another.then_some(serial)
}

fn frames_to_duration(frames: u64, rate: u32) -> Duration {
    let rate = rate as u64;
    let nanos = (frames % rate) as u128 * 1_000_000_000 / rate as u128;
    Duration::new(frames / rate, nanos as u32)
}

struct LinkScan {
    offset: u64,
    /// (serial, rate, origin) of the first Vorbis or Opus stream.
    audio: Option<(u32, u32, u64)>,
    last_granule: Option<i64>,
    /// End of the first page whose granule is above 0.
    head_end: Option<u64>,
}

/// The origin of `link` as `Timing` sees it, from the bytes up to `head_end`.
fn link_origin<R: Read + Seek>(r: &mut R, link: &LinkScan) -> Option<u64> {
    const MAX_HEAD: u64 = 16 * 1024 * 1024;
    let head_end = link.head_end?;
    let len = head_end.checked_sub(link.offset)?;
    if len > MAX_HEAD {
        return None;
    }
    let len = usize::try_from(len).ok()?;
    r.seek(SeekFrom::Start(link.offset)).ok()?;
    let mut head = vec![0u8; len];
    r.read_exact(&mut head).ok()?;
    let reader = probe(Path::new("link.ogg"), Box::new(std::io::Cursor::new(head))).ok()?;
    let (serial, _, _) = link.audio?;
    let track = reader
        .tracks()
        .iter()
        .find(|t| t.id == serial && t.codec_params.as_ref().and_then(|p| p.audio()).is_some())?;
    let params = track.codec_params.as_ref()?.audio()?;
    u64::try_from(Timing::new(reader.as_ref(), track, params).origin).ok()
}

/// Links of a chained Ogg; `None` when not Ogg, fewer than 2 links, first and last page
/// serial equal, a link without a Vorbis or Opus stream or without a granule, or a malformed
/// page or read error. A last page cut short is not an error: the complete pages before the
/// cut count. Reader position afterwards is unspecified.
pub fn scan_chain<R: Read + Seek>(r: &mut R) -> Option<Vec<OggLink>> {
    let len = r.seek(SeekFrom::End(0)).ok()?;
    r.seek(SeekFrom::Start(0)).ok()?;
    let first = read_page_header(r).ok()??;
    if last_page_serial(r, len)? == first.serial {
        return None;
    }
    r.seek(SeekFrom::Start(0)).ok()?;
    let mut scans: Vec<LinkScan> = Vec::new();
    let mut prev_bos = false;
    let mut pos = 0u64;
    let mut cut = false;
    loop {
        let page = match read_page_header(r) {
            Ok(Some(page)) => page,
            Ok(None) => break,
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                cut = true;
                break;
            }
            Err(_) => return None,
        };
        if pos + page.header_len + page.body_len > len {
            cut = true;
            break;
        }
        if page.bos {
            if !prev_bos {
                scans.push(LinkScan {
                    offset: pos,
                    audio: None,
                    last_granule: None,
                    head_end: None,
                });
            }
            let mut body = vec![0u8; page.body_len as usize];
            r.read_exact(&mut body).ok()?;
            let link = scans.last_mut()?;
            if link.audio.is_none() {
                if body.starts_with(b"\x01vorbis") && body.len() >= 16 {
                    let rate = u32::from_le_bytes(body[12..16].try_into().unwrap());
                    link.audio = Some((page.serial, rate, 0));
                } else if body.starts_with(b"OpusHead") && body.len() >= 12 {
                    let skip = u16::from_le_bytes(body[10..12].try_into().unwrap());
                    link.audio = Some((page.serial, 48000, skip as u64));
                }
            }
            if link.audio.is_some_and(|(s, _, _)| s == page.serial)
                && page.granule > 0
                && link.head_end.is_none()
            {
                link.head_end = Some(pos + page.header_len + page.body_len);
            }
        } else {
            r.seek(SeekFrom::Current(page.body_len as i64)).ok()?;
            let link = scans.last_mut()?;
            if link.audio.is_some_and(|(s, _, _)| s == page.serial) && page.granule != -1 {
                link.last_granule = Some(page.granule);
                if page.granule > 0 && link.head_end.is_none() {
                    link.head_end = Some(pos + page.header_len + page.body_len);
                }
            }
        }
        prev_bos = page.bos;
        pos += page.header_len + page.body_len;
    }
    if cut && scans.last().is_some_and(|s| s.head_end.is_none()) {
        scans.pop();
    }
    if scans.len() < 2 {
        return None;
    }
    for s in &mut scans {
        let origin = link_origin(r, s);
        if let (Some(origin), Some(audio)) = (origin, &mut s.audio) {
            audio.2 = origin;
        }
    }
    build_links(scans)
}

/// Link offsets and durations from scanned links; `None` when a link lacks a Vorbis or Opus
/// stream or a granule, has rate 0, or the running total overflows `Duration`.
fn build_links(scans: Vec<LinkScan>) -> Option<Vec<OggLink>> {
    let mut start = Duration::ZERO;
    let mut links = Vec::with_capacity(scans.len());
    for s in scans {
        let (_, rate, origin) = s.audio?;
        if rate == 0 {
            return None;
        }
        let frames = (s.last_granule?.max(0) as u64).saturating_sub(origin);
        let duration = frames_to_duration(frames, rate);
        links.push(OggLink {
            offset: s.offset,
            start,
            duration,
        });
        start = start.checked_add(duration)?;
    }
    Some(links)
}

/// Opens `path` and calls `scan_chain`; `None` on open failure.
pub fn scan_chain_path(path: &Path) -> Option<Vec<OggLink>> {
    let file = File::open(path).ok()?;
    scan_chain(&mut std::io::BufReader::new(file))
}

/// `last.start + last.duration`; `Duration::ZERO` for an empty slice.
pub fn chain_duration(links: &[OggLink]) -> Duration {
    links
        .last()
        .map_or(Duration::ZERO, |l| l.start + l.duration)
}

pub struct Decoder {
    reader: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track_id: u32,
    timing: Timing,
    pub info: TrackInfo,
    tmp: Vec<f32>,
    /// Frames of the last decoded packet; `None` before the first.
    last_decoded: Option<i64>,
    /// Frames of silence given in a row at the current rate.
    silent_frames: i64,
    /// Tick behind the last packet of an Ogg or FLAC stream, for readers that drop damaged data.
    /// Counted as the `pts` of `next_frames`.
    due: Option<i64>,
    /// `due` is the target of a seek: any gap behind it is silence.
    due_is_target: bool,
    /// Native FLAC: the tick of the first packet, not 0 when a file was cut without encoding.
    flac_start: Option<i64>,
    /// A seek landed behind a hole: the next packet is the first the decoder gets.
    unprimed: bool,
    /// Frames before this tick are dropped: the lead of a seek, the pre-skip of Opus.
    skip_until: Option<i64>,
    /// Opus in mkv, at the start: `skip_until` counts from the first packet, which can come late.
    skip_from_first: bool,
    /// The next packet, when it is read already.
    head: Option<Packet>,
    /// The reader came to the end, or a seek of it failed.
    spent: bool,
    /// Set for an mp4 track with an edit list; positions count from `edit.start`.
    edit: Option<Window>,
    /// Links of a chained Ogg file; `None` for everything else.
    chain: Option<Vec<OggLink>>,
    /// Index into `chain` of the link the reader is in; 0 when not chained.
    link: usize,
    /// Packets read from the reader; only tests count them.
    #[cfg(test)]
    packets: u64,
}

/// Bytes `start..start + len` of a file, presented as a whole stream.
struct OffsetSource {
    file: File,
    start: u64,
    len: u64,
}

impl Read for OffsetSource {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.file.read(buf)
    }
}

impl Seek for OffsetSource {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        let target = match pos {
            SeekFrom::Start(n) => self
                .file
                .seek(SeekFrom::Start(self.start.saturating_add(n)))?,
            SeekFrom::Current(d) => self.file.seek(SeekFrom::Current(d))?,
            SeekFrom::End(d) => {
                let end = (self.start + self.len) as i64;
                match end.checked_add(d).and_then(|t| u64::try_from(t).ok()) {
                    Some(t) => self.file.seek(SeekFrom::Start(t))?,
                    None => return Err(std::io::ErrorKind::InvalidInput.into()),
                }
            }
        };
        match target.checked_sub(self.start) {
            Some(p) => Ok(p),
            None => {
                self.file.seek(SeekFrom::Start(self.start))?;
                Err(std::io::ErrorKind::InvalidInput.into())
            }
        }
    }
}

impl MediaSource for OffsetSource {
    fn is_seekable(&self) -> bool {
        true
    }
    fn byte_len(&self) -> Option<u64> {
        Some(self.len)
    }
}

fn probe(path: &Path, source: Box<dyn MediaSource>) -> anyhow::Result<Box<dyn FormatReader>> {
    let mss = MediaSourceStream::new(source, Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    symphonia::default::get_probe()
        .probe(
            &hint,
            mss,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(|e| {
            // A file that ends early is damaged, not unreadable.
            let words = match &e {
                Error::IoError(io) if io.kind() != std::io::ErrorKind::UnexpectedEof => CANNOT_READ,
                _ => NOT_SUPPORTED,
            };
            anyhow!("unsupported format: {e}").context(words)
        })
}

fn is_regular_file(file: &File) -> bool {
    file.metadata().is_ok_and(|m| m.is_file())
}

/// A track length in seconds as a `Duration`; `None` when it is not positive or does not fit one.
pub(crate) fn track_duration(secs: Option<f64>) -> Option<Duration> {
    secs.filter(|s| s.is_finite() && *s > 0.0)
        .and_then(|s| Duration::try_from_secs_f64(s).ok())
}

/// Length of an Ogg audio track from its granule range, with the start offset and pre-skip
/// removed. `None` for another container, a missing audio track or time base, or a length below
/// the origin.
pub(crate) fn ogg_length(reader: &dyn FormatReader) -> Option<Duration> {
    if reader.format_info().format != FORMAT_ID_OGG {
        return None;
    }
    let track = reader.default_track(TrackType::Audio)?;
    let params = track.codec_params.as_ref()?.audio()?;
    let origin = Timing::new(reader, track, params).origin;
    let end = i64::try_from(track.duration?.get()).ok()?;
    let ticks = end.checked_sub(origin).filter(|&t| t >= 0)?;
    let dur = track.time_base?.calc_duration(Ticks::new(ticks as u64))?;
    track_duration(Some(dur.as_secs_f64()))
}

impl Decoder {
    /// Opens a file and, when its edit starts far into it, seeks to the start of the edit at
    /// once instead of decoding everything before it.
    pub fn open(path: &Path) -> anyhow::Result<Self> {
        let mut d = Self::open_plain(path)?;
        if let Some(w) = d.edit
            && let Some(clock) = d.timing.clock
            && w.start.saturating_sub(d.timing.first) > ticks_in(clock, FAR_START_MS)
            && d.seek(Duration::ZERO).is_err()
        {
            return Self::open_plain(path);
        }
        Ok(d)
    }

    fn open_plain(path: &Path) -> anyhow::Result<Self> {
        let mut file = File::open(path).map_err(|e| open_error(e, "open", path))?;
        let size = file.metadata().map(|m| m.len()).unwrap_or(0);
        // Of a regular file only: a named pipe has no size.
        let empty = size == 0 && is_regular_file(&file);
        // A named pipe cannot be scanned or rewound; Symphonia probes it as it is.
        let (chain, hide, mp4) = if is_regular_file(&file) {
            let chain = scan_chain(&mut file);
            let (hide, mp4) = if chain.is_none() {
                (
                    super::mp4::traks_to_hide(&mut file, size),
                    super::mp4::audio_traks(&mut file, size),
                )
            } else {
                (None, Vec::new())
            };
            file.seek(SeekFrom::Start(0))
                .map_err(|e| open_error(e, "seek", path))?;
            (chain, hide, mp4)
        } else {
            (None, None, Vec::new())
        };
        let source: Box<dyn MediaSource> = match hide {
            Some(offs) => Box::new(super::mp4::HideTraks::new(file, size, offs)),
            None => Box::new(file),
        };
        let opened = Self::from_source(path, source, size, chain, mp4);
        if empty {
            opened.map_err(|e| e.context(EMPTY))
        } else {
            opened
        }
    }

    /// Test seam: opens an in-memory or failing source as if it were `path`.
    #[cfg(test)]
    pub(crate) fn open_source(path: &Path, source: Box<dyn MediaSource>) -> anyhow::Result<Self> {
        let size = source.byte_len().unwrap_or(0);
        // The edit list of an mp4 is read from the file at `path`, as `open` does.
        let mp4 = File::open(path)
            .ok()
            .filter(is_regular_file)
            .map(|mut file| {
                let len = file.metadata().map(|m| m.len()).unwrap_or(0);
                super::mp4::audio_traks(&mut file, len)
            })
            .unwrap_or_default();
        Self::from_source(path, source, size, None, mp4)
    }

    /// Test seam: `open_source` with the links of a chained Ogg at `path`, as `open` finds
    /// them. A seek into another link opens the file itself, past `source`.
    #[cfg(test)]
    pub(crate) fn open_chained_source(
        path: &Path,
        source: Box<dyn MediaSource>,
    ) -> anyhow::Result<Self> {
        let size = source.byte_len().unwrap_or(0);
        let chain = scan_chain(&mut File::open(path)?);
        Self::from_source(path, source, size, chain, Vec::new())
    }

    fn from_source(
        path: &Path,
        source: Box<dyn MediaSource>,
        size: u64,
        chain: Option<Vec<OggLink>>,
        mp4: Vec<super::mp4::AudioTrak>,
    ) -> anyhow::Result<Self> {
        let reader = probe(path, source)?;
        let track = reader
            .default_track(TrackType::Audio)
            .ok_or_else(|| anyhow!("no audio track").context(no_audio_words(reader.as_ref())))?;
        let track_id = track.id;
        let time_base = track.time_base;
        let params = track
            .codec_params
            .as_ref()
            .and_then(|p| p.audio())
            .ok_or_else(|| anyhow!("no audio codec parameters").context(OTHER_CODEC))?
            .clone();
        let mut timing = Timing::new(reader.as_ref(), track, &params);
        let mkv = reader.format_info().format == FORMAT_ID_MKV;
        let trak = mp4.iter().find(|t| t.id == track_id);
        // Without a time base the ticks of an edit cannot be placed.
        let edit = time_base
            .and_then(|_| Window::new(trak?.edit?))
            .map(|w| match track.duration {
                Some(d) => w.clamped(d.get()),
                None => w,
            });
        let secs = match edit {
            Some(w) => {
                let ticks = match w.end {
                    Some(end) => Some((end - w.start) as u64),
                    None => track
                        .duration
                        .map(|d| d.get().saturating_sub(w.start as u64)),
                };
                time_base
                    .zip(ticks)
                    .and_then(|(tb, t)| tb.calc_duration(Ticks::new(t)))
                    .map(|t| t.as_secs_f64())
            }
            None => time_base
                .zip(track.duration)
                .and_then(|(tb, d)| tb.calc_duration(d))
                .map(|t| t.as_secs_f64())
                .or_else(|| {
                    let n = track.num_frames?;
                    let r = params.sample_rate?;
                    Some(n as f64 / r as f64)
                })
                // An mkv gives the length of the file only, in its own time base.
                .or_else(|| {
                    let media = reader.media_info();
                    let tb = media.time_base.filter(|_| mkv)?;
                    Some(tb.calc_duration(media.duration?)?.as_secs_f64())
                }),
        };
        let duration = ogg_length(reader.as_ref()).or_else(|| track_duration(secs));
        let duration = chain.as_deref().map(chain_duration).or(duration);
        if let Some(w) = edit {
            // Never before the end of the pre-skip, which the decoder does not cut. An edit one
            // tick short of it is the pre-skip rounded down.
            if w.start >= timing.origin - 1 {
                timing.origin = w.start;
            }
        }
        let decoder = make_decoder(&params)?;
        // An mp4's sample table leaves out video, cover art and the container. It counts the
        // whole media, also what an edit crops away.
        let media = trak.and_then(|t| t.media);
        let (bytes, span) =
            bitrate_source(trak.and_then(|t| t.sample_bytes), media, size, duration);
        // The size of an mkv counts its video too.
        let kbps = span.filter(|_| !mkv).and_then(|d| average_kbps(bytes, d));
        let codec = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_uppercase();
        let info = TrackInfo {
            path: path.to_path_buf(),
            sample_rate: named_rate(&params),
            channels: named_channels(&params),
            duration,
            kbps,
            codec,
        };
        Ok(Self {
            reader,
            decoder,
            track_id,
            skip_until: timing.start_skip(),
            skip_from_first: timing.coarse.is_some(),
            timing,
            info,
            tmp: Vec::new(),
            last_decoded: None,
            silent_frames: 0,
            due: None,
            due_is_target: false,
            flac_start: None,
            unprimed: false,
            head: None,
            spent: false,
            edit,
            chain,
            link: 0,
            #[cfg(test)]
            packets: 0,
        })
    }

    /// Decodes the next packet and appends interleaved stereo frames to `out`.
    /// Returns `Ok(false)` at end of stream.
    pub fn next_frames(&mut self, out: &mut Vec<f32>) -> anyhow::Result<bool> {
        loop {
            let packet = match self.head.take() {
                Some(p) => Ok(Some(p)),
                None => {
                    let read = self.reader.next_packet();
                    #[cfg(test)]
                    if matches!(&read, Ok(Some(_))) {
                        self.packets += 1;
                    }
                    read
                }
            };
            let packet = match packet {
                Ok(Some(p)) => p,
                Ok(None) => {
                    self.spent = true;
                    return Ok(false);
                }
                // Chained Ogg: a new physical stream starts with its own
                // track list and possibly another rate or channel count.
                Err(Error::ResetRequired) => {
                    if let Some(c) = &self.chain {
                        self.link = (self.link + 1).min(c.len() - 1);
                    }
                    if self.reset_track()? {
                        continue;
                    }
                    return Ok(false);
                }
                Err(Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                    self.spent = true;
                    return Ok(false);
                }
                Err(e) => {
                    let words = match e {
                        Error::IoError(_) => CANNOT_READ,
                        _ => Plain(DAMAGED),
                    };
                    return Err(anyhow!("read error: {e}").context(words));
                }
            };
            if packet.track_id != self.track_id {
                continue;
            }
            let pts = self.timing.ticks(packet.pts) + packet.trim_start.get() as i64;
            if std::mem::take(&mut self.skip_from_first) {
                self.skip_until = self.skip_until.map(|origin| origin.saturating_add(pts));
            }
            // The edit ends here: the reader is not spent and can seek again.
            if let Some(w) = self.edit
                && w.end.is_some_and(|end| pts >= end)
            {
                // Put back: further calls answer the same without reading on.
                self.head = Some(packet);
                return Ok(false);
            }
            let format = self.reader.format_info().format;
            let drops = format == FORMAT_ID_OGG || format == FORMAT_ID_FLAC;
            let mkv = format == FORMAT_ID_MKV;
            let dur = packet.dur.get() as i64;
            if format == FORMAT_ID_FLAC {
                self.flac_start.get_or_insert(pts);
            }
            if drops {
                // Ogg and FLAC readers drop damaged data without an error: a jump in packet
                // times is the hole, and the packet with the later time goes back for next time.
                // Not every hole shows at its place: symphonia's Ogg reader (0.6.1) times the
                // first page behind a lost one as if nothing were lost, so that page comes one
                // page early and the silence follows it, or none when no page comes after it.
                // After a seek `due` is the target, and a packet that begins behind it has a
                // hole before it, however short.
                if let Some(due) = self.due
                    && let Some(rate) = self.info.sample_rate
                    && let Some(least) = if self.due_is_target {
                        Some(1)
                    } else {
                        self.last_decoded
                    }
                {
                    let gap_ticks = pts.saturating_sub(due);
                    if gap_ticks > 0 {
                        let gap = ticks_to_frames(gap_ticks, self.timing.clock, rate);
                        if gap >= least && gap <= hole_frames(rate) {
                            self.head = Some(packet);
                            self.due = None;
                            self.unprimed = self.due_is_target;
                            if self.emit_silence(out, due, gap, rate) {
                                return Ok(true);
                            }
                            continue;
                        }
                    }
                }
                if dur > 0 || self.due.is_some() {
                    self.due = Some(pts.saturating_add(dur));
                    self.due_is_target = false;
                }
            }
            let buf = match self.decoder.decode(&packet) {
                Ok(b) => b,
                Err(Error::DecodeError(e)) => {
                    tracing::debug!("decode error (replaced by silence): {e}");
                    if self.silence_for_error(out, pts, dur, mkv) {
                        return Ok(true);
                    }
                    continue;
                }
                Err(Error::IoError(e)) => {
                    tracing::debug!("decode io error (replaced by silence): {e}");
                    if self.silence_for_error(out, pts, dur, mkv) {
                        return Ok(true);
                    }
                    continue;
                }
                Err(e) => return Err(anyhow!("decode error: {e}").context(Plain(DAMAGED))),
            };
            let frames = buf.frames();
            let unprimed = std::mem::take(&mut self.unprimed);
            if frames == 0 {
                // Vorbis gives nothing for the first packet after a reset. Behind a hole no
                // packet of a lead takes that place, so its time is silence too.
                if unprimed && let Some(rate) = self.info.sample_rate {
                    let n = ticks_to_frames(dur, self.timing.clock, rate);
                    if self.emit_silence(out, pts, n, rate) {
                        return Ok(true);
                    }
                }
                continue;
            }
            let frames = frames as i64;
            let ch = buf.spec().channels().count().max(1);
            let rate = buf.spec().rate();
            // Never stored: 0 names no rate, and nothing can be played at it.
            if rate == 0 {
                return Err(anyhow!("decode error: sample rate 0").context(Plain(DAMAGED)));
            }
            self.info.channels.get_or_insert(ch);
            if Some(rate) != self.info.sample_rate {
                // The first packet of a file that names no rate, or a chained stream; the engine
                // reacts to the change.
                self.info.sample_rate = Some(rate);
                self.silent_frames = 0;
            }
            buf.copy_to_vec_interleaved(&mut self.tmp);
            self.last_decoded = Some(frames);
            self.silent_frames = 0;

            // Frames of this packet to keep: `lo..hi`.
            let Some((lo, hi)) = self.trim(pts, frames, rate) else {
                continue;
            };
            let start = out.len();
            mix_to_stereo(&self.tmp[lo * ch..hi * ch], ch, out);
            sanitize(&mut out[start..]);
            return Ok(true);
        }
    }

    /// Frames of a packet at `pts` to keep: `lo..hi`, after the edit window and the seek lead.
    fn trim(&mut self, pts: i64, frames: i64, rate: u32) -> Option<(usize, usize)> {
        let clock = self.timing.clock;
        let frames_to = |tick: i64| ticks_to_frames(tick.saturating_sub(pts), clock, rate);
        let mut lo = 0;
        let mut hi = frames;
        if let Some(w) = self.edit {
            lo = frames_to(w.start);
            if let Some(end) = w.end {
                hi = hi.min(frames_to(end));
            }
        }
        if let Some(until) = self.skip_until {
            let behind = frames_to(until);
            if behind >= frames {
                return None;
            }
            lo = lo.max(behind);
            self.skip_until = None;
        }
        let lo = lo.clamp(0, frames) as usize;
        let hi = hi.clamp(0, frames) as usize;
        (lo < hi).then_some((lo, hi))
    }

    /// Silence for a packet the decoder could not decode: its length in frames. Skipped before
    /// the first decoded packet, and once a run of silence reaches `MAX_HOLE_MS`.
    fn silence_for_error(&mut self, out: &mut Vec<f32>, pts: i64, dur: i64, mkv: bool) -> bool {
        let (Some(last), Some(rate)) = (self.last_decoded, self.info.sample_rate) else {
            return false;
        };
        let n = if mkv {
            last
        } else {
            ticks_to_frames(dur, self.timing.clock, rate)
        };
        self.emit_silence(out, pts, n, rate)
    }

    /// Appends the silence for `n` frames of damaged data at `pts`, trimmed like sound and
    /// capped at `MAX_HOLE_MS` in a row. Returns false when nothing is kept.
    fn emit_silence(&mut self, out: &mut Vec<f32>, pts: i64, n: i64, rate: u32) -> bool {
        let room = hole_frames(rate).saturating_sub(self.silent_frames);
        let n = n.min(room);
        if n <= 0 {
            return false;
        }
        self.silent_frames += n;
        let Some((lo, hi)) = self.trim(pts, n, rate) else {
            return false;
        };
        out.resize(out.len() + (hi - lo) * 2, 0.0);
        true
    }

    /// Re-selects the audio track after `ResetRequired` and rebuilds the
    /// codec for its parameters. Returns `Ok(false)` when no audio track is
    /// left. `info.duration` describes the whole chain (see `scan_chain`), not the first stream.
    fn reset_track(&mut self) -> anyhow::Result<bool> {
        let Some(setup) = TrackSetup::new(self.reader.as_ref())? else {
            return Ok(false);
        };
        self.apply_setup(setup);
        Ok(true)
    }

    fn apply_setup(&mut self, setup: TrackSetup) {
        self.decoder = setup.decoder;
        self.track_id = setup.track_id;
        self.timing = setup.timing;
        self.edit = None;
        self.last_decoded = None;
        self.silent_frames = 0;
        self.due = None;
        self.head = None;
        self.info.sample_rate = setup.rate.or(self.info.sample_rate);
        self.info.channels = setup.channels.or(self.info.channels);
        self.skip_until = self.timing.start_skip();
        tracing::debug!(
            "{}: new stream, {:?} Hz, {:?} ch",
            self.info.path.display(),
            self.info.sample_rate,
            self.info.channels
        );
    }

    /// Opens the file at the start of chain link `k` and selects its audio track. Nothing in
    /// `self` is touched.
    fn open_link(&self, k: usize) -> anyhow::Result<(Box<dyn FormatReader>, TrackSetup)> {
        let offset = self.chain.as_ref().and_then(|c| c.get(k)).map(|l| l.offset);
        let offset = offset.ok_or_else(|| anyhow!("no link {k}").context(Plain(DAMAGED)))?;
        let path = &self.info.path;
        let mut file = File::open(path).map_err(|e| open_error(e, "open", path))?;
        let len = file
            .metadata()
            .map_err(|e| open_error(e, "stat", path))?
            .len()
            .saturating_sub(offset);
        file.seek(SeekFrom::Start(offset))
            .map_err(|e| open_error(e, "seek", path))?;
        let source = OffsetSource {
            file,
            start: offset,
            len,
        };
        let reader = probe(path, Box::new(source))?;
        let setup = TrackSetup::new(reader.as_ref())?.ok_or_else(|| {
            anyhow!("no audio track in link {k}").context(no_audio_words(reader.as_ref()))
        })?;
        Ok((reader, setup))
    }

    /// The file opened anew. Not a named pipe, as its open waits for a writer.
    fn reopen(&self) -> anyhow::Result<Self> {
        let path = &self.info.path;
        let meta = std::fs::metadata(path).map_err(|e| open_error(e, "open", path))?;
        if !meta.is_file() {
            return Err(anyhow!("{} is not a file", path.display()).context(CANNOT_READ));
        }
        Self::open_plain(path)
    }

    /// Seeks to `pos`; returns the position of the first frame `next_frames` then gives. A failed
    /// seek into another link, or one that opens the file anew (mkv, an mp4 read to its end),
    /// leaves `self` unchanged; another failed seek may move the reader.
    pub fn seek(&mut self, pos: Duration) -> anyhow::Result<Duration> {
        match self.reader.format_info().format {
            FORMAT_ID_MKV => {
                let mut fresh = self.open_mkv_at(pos)?;
                fresh.last_decoded = self.last_decoded;
                let until = fresh.timing.target(pos)?;
                let reached = fresh.sought(until);
                *self = fresh;
                Ok(reached)
            }
            // symphonia's mp4 reader (0.6.1) gives no packets after its end.
            FORMAT_ID_ISOMP4 if self.spent => {
                let mut fresh = self.reopen().context(CANNOT_MOVE)?;
                fresh.last_decoded = self.last_decoded;
                let reached = fresh.seek_reader(pos)?;
                *self = fresh;
                Ok(reached)
            }
            _ => self.seek_reader(pos),
        }
    }

    /// The file opened anew, its next packet the first one of the lead of `pos`. symphonia's mkv
    /// reader (0.6.1) gives packets wrong times after a seek, up to the next cluster, and keeps
    /// old packets. So a new reader is sent [`MKV_CLUSTER_TICKS`] before the lead, and the packets
    /// up to there are skipped. A cue at or before that place is in a cluster whose wrong times
    /// are at most the cue plus `i16::MAX`: none of them passes for a time in the lead.
    fn open_mkv_at(&self, pos: Duration) -> anyhow::Result<Self> {
        let t = self.timing;
        let clock = t
            .clock
            .context("seek failed: no time base")
            .context(CANNOT_MOVE)?;
        // The longest Opus packet is 0.06 s, or 0.12 s when it joins several.
        let from = t.target(pos)? - t.lead - ticks_in(clock, 60);
        let ts = t.reader_tick(from).saturating_sub(MKV_CLUSTER_TICKS);
        let mut fresh = self.reopen().context(CANNOT_MOVE)?;
        if ts >= 0 {
            // The reader multiplies `ts` by the numerator of its time base before it looks for a
            // cue, whose time is in plain ticks.
            let numer = t.coarse.unwrap_or(clock).numer.get();
            let to = SeekTo::Timestamp {
                ts: Timestamp::new(ts / i64::from(numer)),
                track_id: fresh.track_id,
            };
            match fresh.reader.seek(SeekMode::Accurate, to) {
                Ok(at) if t.ticks(at.actual_ts) <= from => {}
                // Read from the start; the seek may have moved the reader.
                _ => fresh = self.reopen().context(CANNOT_MOVE)?,
            }
        }
        loop {
            let packet = fresh.reader.next_packet();
            match packet.map_err(seek_error)? {
                Some(p) if p.track_id == fresh.track_id && t.ticks(p.pts) >= from => {
                    fresh.head = Some(p);
                    return Ok(fresh);
                }
                Some(_) => {}
                None => return Err(anyhow!("seek failed: past the end").context(ENDS_EARLIER)),
            }
        }
    }

    /// `seek` with the present reader, or with a new one for another link.
    fn seek_reader(&mut self, pos: Duration) -> anyhow::Result<Duration> {
        let mut base = Duration::ZERO;
        let mut pos = pos;
        let mut k = self.link;
        if let Some(links) = &self.chain {
            // The time of a link's first frame, cut to nanoseconds, can lie before the link.
            let at = pos.saturating_add(Duration::from_micros(1));
            k = links.iter().rposition(|l| l.start <= at).unwrap_or(0);
            base = links[k].start;
            pos = pos.saturating_sub(base);
        }
        let until = if k == self.link {
            if self.flac_start.is_none()
                && self.reader.format_info().format == FORMAT_ID_FLAC
                && let Ok(Some(first)) = self.reader.next_packet()
            {
                self.flac_start = Some(first.pts.get());
            }
            let until = self.timing.seek(self.reader.as_mut(), self.track_id, pos);
            // The reader may have moved, also when the seek failed: what belongs to its old
            // place is forgotten.
            self.head = None;
            self.due = None;
            self.silent_frames = 0;
            self.spent |= until.is_err();
            until?
        } else {
            let (mut reader, setup) = self.open_link(k).context(CANNOT_MOVE)?;
            let until = setup.timing.seek(reader.as_mut(), setup.track_id, pos)?;
            self.reader = reader;
            self.link = k;
            self.apply_setup(setup);
            until
        };
        Ok(base.saturating_add(self.sought(until)))
    }

    /// The reader stands before `until`: drops the frames up to there. Returns its position.
    fn sought(&mut self, until: i64) -> Duration {
        self.decoder.reset();
        // Nothing is missing before the first packet of a stream.
        let known = match self.reader.format_info().format {
            FORMAT_ID_OGG => true,
            FORMAT_ID_FLAC => self.flac_start.is_some_and(|start| start <= until),
            _ => false,
        };
        self.due = known.then_some(until);
        self.due_is_target = self.due.is_some();
        self.unprimed = false;
        self.silent_frames = 0;
        self.skip_until = Some(until);
        self.skip_from_first = false;
        self.timing.position(until)
    }
}

/// A packet of an mkv is at most `i16::MAX` ticks after its cluster; with some room.
const MKV_CLUSTER_TICKS: i64 = i16::MAX as i64 + 1000;

/// An edit that starts this far into a file is reached by a seek at opening.
const FAR_START_MS: i64 = 2000;
/// Decoded and dropped before the target of a seek, until the codec has settled.
const LEAD_MS: i64 = 200;
const OPUS_LEAD_MS: i64 = 400;
/// An MPEG audio frame at a low rate can take its bits from many frames back.
const MP3_LOW_LEAD_MS: i64 = 2500;
/// The longest run of silence given for damaged data.
const MAX_HOLE_MS: i64 = 5000;
/// A file can claim any sample rate: the silence is counted at this one at most.
const MAX_HOLE_RATE: u32 = 768_000;

fn hole_frames(rate: u32) -> i64 {
    i64::from(rate.min(MAX_HOLE_RATE)) * MAX_HOLE_MS / 1000
}

/// The rate `params` name; a 0 names none.
fn named_rate(params: &AudioCodecParameters) -> Option<u32> {
    params.sample_rate.filter(|r| *r > 0)
}

/// The channel count `params` name; a 0 names none.
fn named_channels(params: &AudioCodecParameters) -> Option<usize> {
    params
        .channels
        .as_ref()
        .map(|c| c.count())
        .filter(|c| *c > 0)
}

fn make_decoder(params: &AudioCodecParameters) -> anyhow::Result<Box<dyn AudioDecoder>> {
    let mut params = params.clone();
    if params.codec == CODEC_ID_OPUS {
        // The adapter would cut the pre-skip from the first packet only; `Timing` places it.
        params.extra_data = None;
    }
    codecs()
        .make_audio_decoder(&params, &AudioDecoderOptions::default())
        .map_err(|e| {
            let many = named_channels(&params).is_some_and(|c| c > 2);
            let words = match params.codec {
                CODEC_ID_AAC if many => AAC_CHANNELS,
                CODEC_ID_AAC => AAC_KIND,
                CODEC_ID_OPUS if many => OPUS_CHANNELS,
                _ => OTHER_CODEC,
            };
            anyhow!("unsupported codec: {e}").context(words)
        })
}

fn ticks_in(clock: TimeBase, ms: i64) -> i64 {
    ms * i64::from(clock.denom.get()) / i64::from(clock.numer.get()) / 1000
}

/// Places the packets of a track in time.
#[derive(Debug, Clone, Copy)]
struct Timing {
    /// The unit of all ticks here: the track's, 1/48000 for Opus in mkv.
    clock: Option<TimeBase>,
    /// The tick of position 0.
    origin: i64,
    /// Where the reader's packets begin.
    first: i64,
    /// Decoded and dropped before the target of a seek.
    lead: i64,
    /// Opus: the frames before the content, from `OpusHead`.
    pre_skip: i64,
    /// Opus in mkv: the unit of the packet times, too coarse to count frames.
    coarse: Option<TimeBase>,
}

impl Timing {
    fn new(reader: &dyn FormatReader, track: &Track, params: &AudioCodecParameters) -> Self {
        let codec = params.codec;
        let opus = codec == CODEC_ID_OPUS;
        let mpeg = [CODEC_ID_MP1, CODEC_ID_MP2, CODEC_ID_MP3].contains(&codec);
        let mkv = reader.format_info().format == FORMAT_ID_MKV;
        let ogg = reader.format_info().format == FORMAT_ID_OGG;
        let coarse = track.time_base.filter(|_| opus && mkv);
        let clock = match coarse {
            Some(_) => TimeBase::try_from_recip(48000),
            None => track.time_base,
        };
        // "OpusHead", version, channels, then the pre-skip. symphonia's mp4 reader (0.6.1) puts
        // the magic before the `dOps` box, whose numbers are big-endian.
        let mp4 = reader.format_info().format == FORMAT_ID_ISOMP4;
        let pre_skip = match params.extra_data.as_deref() {
            Some(head) if opus && head.starts_with(b"OpusHead") => {
                head.get(10..12).map_or(0, |b| {
                    let read = if mp4 {
                        u16::from_be_bytes
                    } else {
                        u16::from_le_bytes
                    };
                    i64::from(read([b[0], b[1]]))
                })
            }
            _ => 0,
        };
        let start = track.start_ts.get();
        // An mp3's first packets come before 0, which `start_ts` leaves out.
        let delay = if mpeg { track.delay.unwrap_or(0) } else { 0 };
        let low_rate = params.sample_rate.is_some_and(|r| r < 32_000);
        let lead_ms = if opus {
            OPUS_LEAD_MS
        } else if mpeg && low_rate {
            MP3_LOW_LEAD_MS
        } else if mpeg || codec == CODEC_ID_AAC {
            LEAD_MS
        } else {
            0
        };
        Timing {
            clock,
            // The pre-skip is in frames of 48 kHz; an mp4 counts its ticks at its own rate.
            origin: if opus {
                start + clock.map_or(pre_skip, |c| frames_to_ticks(pre_skip, c, 48000))
            } else if ogg {
                start
                    .saturating_add(i64::from(track.delay.unwrap_or(0)))
                    .max(0)
            } else {
                0
            },
            first: start - i64::from(delay),
            // Ogg counts its length from `start_ts`: without this its last frames are out of range.
            lead: clock.map_or(0, |c| ticks_in(c, lead_ms)) + (-start).max(0),
            pre_skip,
            coarse,
        }
    }

    /// `skip_until` of a decode from the start.
    fn start_skip(&self) -> Option<i64> {
        (self.pre_skip > 0).then_some(self.origin)
    }

    /// mkv: the pre-skip in the reader's unit, which it has taken off each packet time.
    fn coarse_delay(&self, tb: TimeBase) -> i64 {
        self.pre_skip * i64::from(tb.denom.get()) / i64::from(tb.numer.get()) / 48000
    }

    /// The tick of a packet time.
    fn ticks(&self, pts: Timestamp) -> i64 {
        let Some(tb) = self.coarse else {
            return pts.get();
        };
        // An Opus packet lasts a multiple of 2.5 ms, 120 frames.
        let time = pts.get().saturating_add(self.coarse_delay(tb));
        (ticks_to_frames(time, Some(tb), 48000) + 60).div_euclid(120) * 120
    }

    /// The packet time of a tick.
    fn reader_tick(&self, tick: i64) -> i64 {
        let Some(tb) = self.coarse else { return tick };
        let time =
            i128::from(tick) * i128::from(tb.denom.get()) / i128::from(tb.numer.get()) / 48000;
        let time = time.clamp(i64::MIN.into(), i64::MAX.into()) as i64;
        time.saturating_sub(self.coarse_delay(tb))
    }

    /// The tick of position `pos`, rounded to nearest.
    fn target(&self, pos: Duration) -> anyhow::Result<i64> {
        let tb = self
            .clock
            .context("seek failed: no time base")
            .context(CANNOT_MOVE)?;
        let tick = (|| {
            let d = u128::from(tb.numer.get()) * 1_000_000_000;
            let n = pos.as_nanos().checked_mul(u128::from(tb.denom.get()))?;
            i64::try_from((n + d / 2) / d)
                .ok()?
                .checked_add(self.origin)
        })();
        tick.ok_or_else(|| anyhow!("seek time out of range: {pos:?}").context(ENDS_EARLIER))
    }

    fn position(&self, tick: i64) -> Duration {
        let ticks = Timestamp::new(tick.saturating_sub(self.origin));
        self.clock
            .and_then(|tb| tb.calc_time(ticks))
            .and_then(|t| Duration::try_from_secs_f64(t.as_secs_f64().max(0.0)).ok())
            .unwrap_or_default()
    }

    /// Sends `reader` one lead before `pos`; returns the tick of `pos`.
    fn seek(
        &self,
        reader: &mut dyn FormatReader,
        track_id: u32,
        pos: Duration,
    ) -> anyhow::Result<i64> {
        let target = self.target(pos)?;
        let from = (target - self.lead).max(self.first).min(target);
        let to = SeekTo::Timestamp {
            ts: Timestamp::new(self.reader_tick(from)),
            track_id,
        };
        reader.seek(SeekMode::Accurate, to).map_err(seek_error)?;
        Ok(target)
    }
}

/// Codec and stream parameters of a reader's default audio track.
struct TrackSetup {
    decoder: Box<dyn AudioDecoder>,
    track_id: u32,
    timing: Timing,
    rate: Option<u32>,
    channels: Option<usize>,
}

impl TrackSetup {
    /// `Ok(None)` when the reader has no usable audio track.
    fn new(reader: &dyn FormatReader) -> anyhow::Result<Option<Self>> {
        let Some(track) = reader.default_track(TrackType::Audio) else {
            return Ok(None);
        };
        let Some(params) = track.codec_params.as_ref().and_then(|p| p.audio()) else {
            return Ok(None);
        };
        Ok(Some(Self {
            decoder: make_decoder(params)?,
            track_id: track.id,
            timing: Timing::new(reader, track, params),
            rate: named_rate(params),
            channels: named_channels(params),
        }))
    }
}

/// The part of a track its mp4 edit list plays, in track ticks.
#[derive(Debug, Clone, Copy)]
struct Window {
    start: i64,
    /// `None`: to the end of the track.
    end: Option<i64>,
}

impl Window {
    /// `None` when the edit does not fit in the timestamp range.
    fn new(edit: super::mp4::Edit) -> Option<Self> {
        let start = i64::try_from(edit.start).ok()?;
        let end = match edit.len {
            Some(len) => Some(start.checked_add_unsigned(len)?),
            None => None,
        };
        Some(Window { start, end })
    }

    /// Ends the window no later than `media`, the length of the track in ticks.
    fn clamped(self, media: u64) -> Self {
        let media = i64::try_from(media).unwrap_or(i64::MAX).max(self.start);
        Window {
            end: self.end.map(|e| e.min(media)),
            ..self
        }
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

/// Maps non-finite samples to silence and clamps finite ones to [-1.0, 1.0],
/// so no DSP or output stage ever sees NaN, Inf or a huge float.
fn sanitize(s: &mut [f32]) {
    for x in s {
        if x.is_finite() {
            *x = x.clamp(-1.0, 1.0);
        } else {
            *x = 0.0;
        }
    }
}

/// Average rate of `bytes` over `span`; `None` for half a second or less and when it rounds to 0.
fn average_kbps(bytes: u64, span: Duration) -> Option<u32> {
    Some(span.as_secs_f64())
        .filter(|&s| s > 0.5)
        .map(|s| (bytes as f64 * 8.0 / s / 1000.0).round() as u32)
        .filter(|&k| k > 0)
}

/// Average kbps of the first audio track of an mp4, as `Decoder` reports it. Blocking
/// file I/O.
pub(crate) fn mp4_audio_kbps(path: &Path) -> Option<u32> {
    // Checked before the open, which would wait for a writer on a FIFO.
    if !std::fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let mut file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    // The first trak only: a later one would give another track's rate.
    let trak = super::mp4::audio_traks(&mut file, len).into_iter().next()?;
    average_kbps(trak.sample_bytes?, trak.media?)
}

/// The byte count and time span that the average bitrate divides: the sample bytes over the whole
/// media, which they count, else the file size over the playback duration.
fn bitrate_source(
    sample_bytes: Option<u64>,
    media: Option<Duration>,
    size: u64,
    duration: Option<Duration>,
) -> (u64, Option<Duration>) {
    match (sample_bytes, media) {
        (Some(bytes), Some(media)) => (bytes, Some(media)),
        _ => (size, duration),
    }
}

/// Converts `frames` at `rate` to ticks of `tb`, rounded to nearest.
fn frames_to_ticks(frames: i64, tb: TimeBase, rate: u32) -> i64 {
    let n = i128::from(frames) * i128::from(tb.denom.get());
    let d = i128::from(tb.numer.get()) * i128::from(rate);
    ((n + d / 2) / d) as i64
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
    use std::cell::OnceCell;
    use std::io::{Cursor, Read, Seek, SeekFrom};
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

    use symphonia::core::io::MediaSource;

    /// In-memory media source whose reads fail once the position reaches `fail_at`.
    pub(crate) struct TestSource {
        cur: Cursor<Vec<u8>>,
        fail_at: Option<u64>,
        seekable: bool,
    }

    impl TestSource {
        pub(crate) fn new(bytes: Vec<u8>, fail_at: Option<u64>, seekable: bool) -> TestSource {
            TestSource {
                cur: Cursor::new(bytes),
                fail_at,
                seekable,
            }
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

    /// In-memory media source that counts the bytes its `read` gives.
    pub(crate) struct CountingSource {
        cur: Cursor<Vec<u8>>,
        read: Arc<AtomicU64>,
    }

    impl CountingSource {
        pub(crate) fn new(bytes: Vec<u8>) -> (CountingSource, Arc<AtomicU64>) {
            let read = Arc::new(AtomicU64::new(0));
            (
                CountingSource {
                    cur: Cursor::new(bytes),
                    read: Arc::clone(&read),
                },
                read,
            )
        }
    }

    impl Read for CountingSource {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = self.cur.read(buf)?;
            self.read.fetch_add(n as u64, Ordering::Relaxed);
            Ok(n)
        }
    }

    impl Seek for CountingSource {
        fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
            self.cur.seek(pos)
        }
    }

    impl MediaSource for CountingSource {
        fn is_seekable(&self) -> bool {
            true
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

    /// Mono 32-bit IEEE float WAV with the given samples at `rate` Hz.
    pub(crate) fn write_float_wav(path: &Path, rate: u32, samples: &[f32]) {
        let align = 4u16;
        let data_len = samples.len() as u32 * align as u32;
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + data_len).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&3u16.to_le_bytes()); // IEEE float
        b.extend_from_slice(&1u16.to_le_bytes()); // mono
        b.extend_from_slice(&rate.to_le_bytes());
        b.extend_from_slice(&(rate * align as u32).to_le_bytes()); // byte rate
        b.extend_from_slice(&align.to_le_bytes());
        b.extend_from_slice(&32u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&data_len.to_le_bytes());
        for &s in samples {
            b.extend_from_slice(&s.to_le_bytes());
        }
        std::fs::write(path, b).unwrap();
    }

    /// The directory of the fixtures of one test, removed when that test ends.
    fn fixture_dir() -> PathBuf {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        thread_local! {
            static DIR: OnceCell<PathBuf> = const { OnceCell::new() };
        }
        DIR.with(|dir| {
            dir.get_or_init(|| {
                let n = NEXT.fetch_add(1, Ordering::Relaxed);
                let dir =
                    std::env::temp_dir().join(format!("khz-fixture-{}-{n}", std::process::id()));
                let _ = std::fs::remove_dir_all(&dir);
                std::fs::create_dir_all(&dir).unwrap();
                crate::config::remove_at_test_end(&dir);
                dir
            })
            .clone()
        })
    }

    /// Runs ffmpeg with `args` writing `name` in the test's fixture directory.
    /// `None` (skip) only when the ffmpeg binary is missing; a failing ffmpeg panics.
    pub(crate) fn ffmpeg_fixture(args: &[&str], name: &str) -> Option<PathBuf> {
        let out = fixture_dir().join(name);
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

    /// mp4 with aac 4.0 s, h264 3.5 s, a two-chapter text track over 0-1.0 s and a png cover.
    /// `None` only when ffmpeg is missing.
    pub(crate) fn mp4_extra_tracks(name: &str) -> Option<PathBuf> {
        let dir = fixture_dir();
        let cover_args = [
            "-f",
            "lavfi",
            "-i",
            "color=c=red:size=32x32",
            "-frames:v",
            "1",
        ];
        let cover = ffmpeg_fixture(&cover_args, &format!("{name}.png"))?;
        let cover_s = cover.to_str().unwrap().to_string();
        let meta = dir.join(format!("{name}.ffmeta"));
        std::fs::write(
            &meta,
            ";FFMETADATA1\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=500\ntitle=one\n\
             [CHAPTER]\nTIMEBASE=1/1000\nSTART=500\nEND=1000\ntitle=two\n",
        )
        .unwrap();
        let meta = meta.to_str().unwrap().to_string();
        let args = [
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=160x120:rate=25:duration=3.5",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000:duration=4",
            "-i",
            &cover_s,
            "-f",
            "ffmetadata",
            "-i",
            &meta,
            "-map",
            "0:v",
            "-map",
            "1:a",
            "-map",
            "2:v",
            "-map_chapters",
            "3",
            "-c:v:0",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-c:v:1",
            "png",
            "-disposition:v:1",
            "attached_pic",
            "-c:a",
            "aac",
            "-ac",
            "2",
        ];
        let r = ffmpeg_fixture(&args, name);
        let _ = std::fs::remove_file(&meta);
        let _ = std::fs::remove_file(&cover);
        r
    }

    /// Concatenates one ffmpeg Ogg per `(codec, sample_rate, secs)` into `name`.
    /// `None` when ffmpeg is missing.
    pub(crate) fn chained_fixture(links: &[(&str, u32, &str)], name: &str) -> Option<PathBuf> {
        let mut bytes = Vec::new();
        let mut dir = None;
        for (i, (codec, rate, secs)) in links.iter().enumerate() {
            let src = format!("sine=frequency=440:sample_rate={rate}:duration={secs}");
            let part = ffmpeg_fixture(
                &["-f", "lavfi", "-i", &src, "-c:a", codec, "-f", "ogg"],
                &format!("{name}.{i}.part"),
            )?;
            bytes.extend(std::fs::read(&part).unwrap());
            let _ = std::fs::remove_file(&part);
            dir = part.parent().map(Path::to_path_buf);
        }
        let out = dir?.join(name);
        std::fs::write(&out, bytes).unwrap();
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::fixtures::{TestSource, write_wav_ch};
    use super::*;
    use std::sync::atomic::Ordering;

    #[test]
    fn track_duration_drops_out_of_range() {
        for secs in [
            None,
            Some(f64::NAN),
            Some(f64::INFINITY),
            Some(0.0),
            Some(-1.0),
            Some(1e30),
            Some(u64::MAX as f64),
        ] {
            assert_eq!(track_duration(secs), None, "{secs:?}");
        }
        assert_eq!(track_duration(Some(2.5)), Some(Duration::from_millis(2500)));
    }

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
        [
            "-f", "lavfi", "-i", &src, "-ac", "2", "-c:a", "libopus", "-b:a", "96k",
        ]
        .map(String::from)
        .to_vec()
    }

    fn fixture(secs: &str, name: &str) -> Option<PathBuf> {
        let args = sine(secs);
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        fixtures::ffmpeg_fixture(&refs, name)
    }

    fn near(d: Duration, secs: f64) -> bool {
        (d.as_secs_f64() - secs).abs() <= 0.001
    }

    #[test]
    fn chained_vorbis_duration_sums_links_at_their_own_rates() {
        let links = [("libvorbis", 44100, "20"), ("libvorbis", 32000, "20")];
        let Some(p) = fixtures::chained_fixture(&links, "chain-vorbis.ogg") else {
            return;
        };
        let scan = scan_chain_path(&p);
        let bytes = std::fs::read(&p).unwrap();
        let opened = Decoder::open(&p);
        let _ = std::fs::remove_file(&p);
        let scan = scan.expect("chain");
        assert_eq!(scan.len(), 2);
        assert_eq!(scan[0].offset, 0);
        assert!(bytes[scan[1].offset as usize..].starts_with(b"OggS"));
        assert!(near(scan[0].duration, 20.0), "{:?}", scan[0]);
        assert!(near(scan[1].duration, 20.0), "{:?}", scan[1]);
        assert!(near(scan[1].start, 20.0), "{:?}", scan[1]);
        assert!(near(opened.unwrap().info.duration.unwrap(), 40.0));
    }

    #[test]
    fn chained_seek_forward_into_second_link() {
        let links = [("libvorbis", 44100, "20"), ("libvorbis", 32000, "20")];
        let Some(p) = fixtures::chained_fixture(&links, "chain-seek.ogg") else {
            return;
        };
        let mut d = Decoder::open(&p).unwrap();
        let reached = d.seek(Duration::from_secs(30)).unwrap();
        let rate = d.info.sample_rate.unwrap();
        let frames = decode_all(&mut d);
        let _ = std::fs::remove_file(&p);
        assert!((reached.as_secs_f64() - 30.0).abs() <= 0.02, "{reached:?}");
        assert_eq!(rate, 32000);
        assert!(frames.abs_diff(320_000) <= 2048, "{frames}");
    }

    /// Decodes until the reader crosses into the 32 kHz link.
    fn cross_into_link_1(d: &mut Decoder) {
        let mut out = Vec::new();
        while d.info.sample_rate != Some(32000) {
            assert!(d.next_frames(&mut out).unwrap(), "ended before link 1");
            out.clear();
        }
    }

    #[test]
    fn chained_ogg_key_check() {
        let links = [("libvorbis", 44100, "20"), ("libvorbis", 32000, "20")];
        let Some(p) = fixtures::chained_fixture(&links, "chain-key.ogg") else {
            return;
        };
        let mut d = Decoder::open(&p).unwrap();
        assert!(
            near(d.info.duration.unwrap(), 40.0),
            "{:?}",
            d.info.duration
        );
        cross_into_link_1(&mut d);

        let reached = d.seek(Duration::from_secs(5)).unwrap();
        let rate = d.info.sample_rate.unwrap();
        let frames = decode_all(&mut d);
        assert!((reached.as_secs_f64() - 5.0).abs() <= 0.02, "{reached:?}");
        assert_eq!(rate, 44100);
        assert!(frames.abs_diff(15 * 44100 + 20 * 32000) <= 4096, "{frames}");

        let mut d = Decoder::open(&p).unwrap();
        cross_into_link_1(&mut d);
        let reached = d.seek(Duration::from_secs(25)).unwrap();
        let rate = d.info.sample_rate.unwrap();
        let frames = decode_all(&mut d);
        let _ = std::fs::remove_file(&p);
        assert!((reached.as_secs_f64() - 25.0).abs() <= 0.02, "{reached:?}");
        assert_eq!(rate, 32000);
        assert!(frames.abs_diff(480_000) <= 2048, "{frames}");
    }

    #[test]
    fn failed_cross_link_seek_leaves_decoder_untouched() {
        let links = [("libvorbis", 44100, "20"), ("libvorbis", 32000, "20")];
        let Some(p) = fixtures::chained_fixture(&links, "chain-fail.ogg") else {
            return;
        };
        let mut d = Decoder::open(&p).unwrap();
        // Past the end of the last link: link 1 opens and probes, the in-link seek fails.
        let res = d.seek(Duration::from_secs(10_000));
        let (link, rate) = (d.link, d.info.sample_rate.unwrap());
        let frames = decode_all(&mut d);
        let _ = std::fs::remove_file(&p);
        assert!(res.is_err(), "{res:?}");
        assert_eq!(link, 0);
        assert_eq!(rate, 44100);
        assert!(frames.abs_diff(20 * 44100 + 20 * 32000) <= 4096, "{frames}");
    }

    #[cfg(unix)]
    #[test]
    fn open_does_not_scan_a_named_pipe() {
        let dir = std::env::temp_dir().join(format!("khz-fifo-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let fifo = dir.join("pipe.ogg");
        let ok = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .is_ok_and(|s| s.success());
        if ok {
            // Held open for reading and writing so `open` neither blocks nor sees EOF.
            let f = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&fifo)
                .unwrap();
            assert!(!is_regular_file(&f));
        }
        let _ = std::fs::remove_dir_all(&dir);
        let f = File::open(file!()).unwrap();
        assert!(is_regular_file(&f));
    }

    #[cfg(unix)]
    #[test]
    fn mp4_bitrate_does_not_open_a_named_pipe() {
        let dir = crate::config::test_dir("mp4-kbps-fifo");
        let fifo = dir.join("pipe.mp4");
        let made = std::process::Command::new("mkfifo").arg(&fifo).status();
        assert!(made.is_ok_and(|s| s.success()));
        // On its own thread: an open with no writer never returns and would hang the suite.
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || tx.send(mp4_audio_kbps(&fifo)));
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Ok(None));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn huge_link_durations_reject_the_chain_instead_of_overflowing() {
        let link = |offset| LinkScan {
            offset,
            audio: Some((offset as u32, 1, 0)),
            last_granule: Some(i64::MAX),
            head_end: None,
        };
        assert!(build_links(vec![link(0), link(1), link(2)]).is_none());
        assert_eq!(
            build_links(vec![link(0), link(1)]).map(|l| l.len()),
            Some(2)
        );
    }

    #[test]
    fn frames_to_duration_does_not_wrap_on_huge_granules() {
        let d = frames_to_duration(i64::MAX as u64, 48000);
        assert_eq!(d.as_secs(), i64::MAX as u64 / 48000);
        assert_eq!(
            frames_to_duration(48000 + 24000, 48000),
            Duration::from_millis(1500)
        );
    }

    #[test]
    fn chained_opus_uses_48k_minus_pre_skip() {
        let links = [("libopus", 48000, "3"), ("libopus", 24000, "2")];
        let Some(p) = fixtures::chained_fixture(&links, "chain-opus.opus") else {
            return;
        };
        let scan = scan_chain_path(&p);
        let _ = std::fs::remove_file(&p);
        let total = chain_duration(&scan.expect("chain"));
        assert!(near(total, 5.0), "{total:?}");
    }

    #[test]
    fn plain_ogg_is_not_a_chain() {
        if let Some(p) = fixture("1", "plain-chain.opus") {
            let scan = scan_chain_path(&p);
            let _ = std::fs::remove_file(&p);
            assert_eq!(scan, None);
        }
        let args = [
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=44100:duration=1",
        ];
        let args = [&args[..], &["-c:a", "libvorbis", "-f", "ogg"]].concat();
        if let Some(p) = fixtures::ffmpeg_fixture(&args, "plain-chain.ogg") {
            let scan = scan_chain_path(&p);
            let _ = std::fs::remove_file(&p);
            assert_eq!(scan, None);
        }
    }

    #[test]
    fn codecs_include_opus() {
        use symphonia::core::codecs::audio::well_known::CODEC_ID_OPUS;
        assert!(codecs().get_audio_decoder(CODEC_ID_OPUS).is_some());
    }

    #[test]
    fn opus_decodes_exactly_the_samples_ffmpeg_wrote() {
        let Some(p) = fixture("1", "gapless.opus") else {
            return;
        };
        let mut d = Decoder::open(&p).unwrap();
        assert_eq!(d.info.sample_rate, Some(48000));
        assert_eq!(d.info.codec, "OPUS");
        let n = decode_all(&mut d);
        let _ = std::fs::remove_file(&p);
        assert_eq!(n, 48000);
    }

    #[test]
    fn webm_opus_decodes_within_one_frame_of_the_source() {
        let Some(p) = fixture("1", "gapless.webm") else {
            return;
        };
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
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=160x120:rate=25:duration=1",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000:duration=1",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-shortest",
        ];
        let Some(p) = fixtures::ffmpeg_fixture(&args, "s5-dec-video.mp4") else {
            return;
        };
        let mut d = Decoder::open(&p).unwrap();
        assert_eq!(d.info.sample_rate, Some(48000));
        let frames = decode_all(&mut d);
        let _ = std::fs::remove_file(&p);
        assert!((45600..=50400).contains(&frames), "{frames}");
    }

    #[test]
    fn mp4_seek_past_short_tracks() {
        let Some(p) = fixtures::mp4_extra_tracks("s2-extra.mp4") else {
            return;
        };
        let mut failed = Vec::new();
        for secs in [0.5, 2.0, 3.8] {
            let mut d = Decoder::open(&p).unwrap();
            let r = d.seek(Duration::from_secs_f64(secs));
            println!("seek {secs}: {r:?}");
            if r.is_err() {
                failed.push(secs);
            }
        }
        assert!(failed.is_empty(), "seeks failed: {failed:?}");
        let _ = std::fs::remove_file(&p);
    }

    /// Seeks a fresh decoder on `p` to `secs`; returns (reached seconds, frames skipped vs `total`).
    fn seek_skipped(p: &Path, total: usize, secs: f64) -> (f64, i64) {
        let mut d = Decoder::open(p).unwrap();
        let reached = d.seek(Duration::from_secs_f64(secs)).unwrap();
        let rest = decode_all(&mut d);
        (reached.as_secs_f64(), total as i64 - rest as i64)
    }

    #[test]
    fn mp4_seek_lands_on_target() {
        let Some(p) = fixtures::mp4_extra_tracks("s2t2-lands.mp4") else {
            return;
        };
        let total = decode_all(&mut Decoder::open(&p).unwrap());
        for secs in [0.0, 0.7, 2.0, 3.0, 3.8] {
            let (reached, skipped) = seek_skipped(&p, total, secs);
            assert!(
                (reached - secs).abs() <= 0.025,
                "target {secs}: reached {reached}"
            );
            let want = (secs * 48000.0) as i64;
            assert!(
                (skipped - want).abs() <= 2048,
                "target {secs}: skipped {skipped}"
            );
        }
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn mp4_seek_does_not_clamp_to_short_track_end() {
        let Some(p) = fixtures::mp4_extra_tracks("s2t2-clamp.mp4") else {
            return;
        };
        let total = decode_all(&mut Decoder::open(&p).unwrap());
        let (_, skipped) = seek_skipped(&p, total, 2.0);
        let _ = std::fs::remove_file(&p);
        assert!(
            (skipped - 48000).abs() > 2048,
            "clamped to chapter end: skipped {skipped}"
        );
        assert!((skipped - 96000).abs() <= 2048, "skipped {skipped}");
    }

    #[test]
    fn single_track_m4a_opens_unwrapped_and_seeks_exactly() {
        let args = [
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000:duration=3",
            "-c:a",
            "aac",
            "-ac",
            "2",
        ];
        let Some(p) = fixtures::ffmpeg_fixture(&args, "s2-plain.m4a") else {
            return;
        };
        let mut f = std::fs::File::open(&p).unwrap();
        let len = f.metadata().unwrap().len();
        assert_eq!(crate::audio::mp4::traks_to_hide(&mut f, len), None);
        let total = decode_all(&mut Decoder::open(&p).unwrap());
        let (reached, skipped) = seek_skipped(&p, total, 1.5);
        let _ = std::fs::remove_file(&p);
        assert!(
            (reached - 1.5).abs() <= 0.001,
            "target 1.5: reached {reached}"
        );
        assert!(
            (skipped - 72000).abs() <= 1,
            "target 1.5: skipped {skipped}"
        );
    }

    #[test]
    fn aac_m4a_decodes_exactly_the_samples_ffmpeg_wrote() {
        let Some(p) = sine_fixture("aac", "1", "trim-1s.m4a") else {
            return;
        };
        let mut d = Decoder::open(&p).unwrap();
        let frames = decode_all(&mut d);
        let _ = std::fs::remove_file(&p);
        assert_eq!(frames, 48000);
        assert!(near(d.info.duration.unwrap(), 1.0), "{:?}", d.info.duration);
    }

    #[test]
    fn mp4_with_video_trims_audio_by_its_edit() {
        let Some(p) = fixtures::mp4_extra_tracks("trim-video.mp4") else {
            return;
        };
        let mut d = Decoder::open(&p).unwrap();
        let frames = decode_all(&mut d);
        let _ = std::fs::remove_file(&p);
        assert!(frames.abs_diff(192_000) <= 1, "{frames}");
        assert!(near(d.info.duration.unwrap(), 4.0), "{:?}", d.info.duration);
    }

    #[test]
    fn mp4_kbps_counts_only_the_audio_stream() {
        let Some(p) = fixtures::mp4_extra_tracks("kbps-video.mp4") else {
            return;
        };
        let d = Decoder::open(&p).unwrap();
        let _ = std::fs::remove_file(&p);
        // ffprobe: the AAC stream is 123 kbps.
        assert!(
            d.info.kbps.is_some_and(|k| (98..=148).contains(&k)),
            "{:?}",
            d.info.kbps
        );
    }

    fn wav_2s(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("khz-s7t1-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(name);
        fixtures::write_wav_ch(&p, 16000, 8000, 1);
        p
    }

    #[test]
    fn unrepresentable_seek_time_fails_and_keeps_position() {
        let p = wav_2s("seek-range.wav");
        // The fixture is silence; a ramp makes every chunk distinct.
        let mut bytes = std::fs::read(&p).unwrap();
        for (i, c) in bytes[44..].chunks_mut(2).enumerate() {
            c.copy_from_slice(&((i % 30000) as i16).to_le_bytes());
        }
        std::fs::write(&p, bytes).unwrap();
        let mut d = Decoder::open(&p).unwrap();
        let mut out = Vec::new();
        d.next_frames(&mut out).unwrap();
        let bad = d.seek(Duration::MAX);
        let mut after = Vec::new();
        d.next_frames(&mut after).unwrap();
        let mut fresh = Decoder::open(&p).unwrap();
        let mut first = Vec::new();
        fresh.next_frames(&mut first).unwrap();
        let mut want = Vec::new();
        fresh.next_frames(&mut want).unwrap();
        let ok = d.seek(Duration::from_secs(1));
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
        assert!(bad.is_err());
        assert!(!want.is_empty());
        assert_ne!(
            first, want,
            "chunks must differ for the check to mean anything"
        );
        assert_eq!(after, want, "failed seek moved the reader");
        let reached = ok.unwrap().as_secs_f64();
        assert!((reached - 1.0).abs() <= 0.05, "{reached}");
    }

    #[test]
    fn next_frames_sanitizes_float_samples() {
        let dir = std::env::temp_dir().join(format!("khz-ry27-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("float.wav");
        let mut samples = vec![0.25f32; 4800];
        samples[100] = f32::NAN;
        samples[200] = f32::INFINITY;
        samples[300] = f32::NEG_INFINITY;
        samples[400] = 1e20;
        samples[500] = -3.0;
        fixtures::write_float_wav(&p, 48000, &samples);
        let mut d = Decoder::open(&p).unwrap();
        let mut out = Vec::new();
        while d.next_frames(&mut out).unwrap() {}
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(out.len(), 4800 * 2);
        assert!(
            out.iter()
                .all(|s| s.is_finite() && (-1.0..=1.0).contains(s)),
            "out-of-range or non-finite sample"
        );
        for frame in [100, 200, 300] {
            assert_eq!(out[frame * 2], 0.0, "frame {frame}");
            assert_eq!(out[frame * 2 + 1], 0.0, "frame {frame}");
        }
        assert_eq!(out[400 * 2], 1.0);
        assert_eq!(out[400 * 2 + 1], 1.0);
        assert_eq!(out[500 * 2], -1.0);
        assert_eq!(out[500 * 2 + 1], -1.0);
        assert_eq!(out[0], 0.25);
        assert_eq!(out[1], 0.25);
    }

    #[test]
    fn zero_size_gives_no_kbps() {
        let p = wav_2s("kbps.wav");
        let bytes = std::fs::read(&p).unwrap();
        let _ = std::fs::remove_dir_all(p.parent().unwrap());
        let zero = Decoder::from_source(
            &p,
            Box::new(fixtures::TestSource::new(bytes.clone(), None, true)),
            0,
            None,
            Vec::new(),
        )
        .unwrap();
        assert_eq!(zero.info.kbps, None);
        let size = bytes.len() as u64;
        let full = Decoder::from_source(
            &p,
            Box::new(fixtures::TestSource::new(bytes, None, true)),
            size,
            None,
            Vec::new(),
        )
        .unwrap();
        assert!(
            full.info.kbps.is_some_and(|k| k > 0),
            "{:?}",
            full.info.kbps
        );
    }

    #[test]
    fn sample_bytes_are_never_divided_by_the_edited_duration() {
        let media = Some(Duration::from_secs(100));
        let edited = Some(Duration::from_secs(10));
        assert_eq!(bitrate_source(Some(800), media, 900, edited), (800, media));
        assert_eq!(bitrate_source(Some(800), None, 900, edited), (900, edited));
        assert_eq!(bitrate_source(None, media, 900, edited), (900, edited));
    }

    #[test]
    fn average_kbps_limits() {
        let second = Duration::from_secs(1);
        assert_eq!(average_kbps(16_000, second), Some(128));
        assert_eq!(average_kbps(16_000, second / 2), None);
        assert_eq!(average_kbps(1, second * 10), None);
    }

    /// Copy of the mp4 at `p` with the duration of its one-entry `elst` mapped by `f`.
    fn with_segment_duration(p: &Path, name: &str, f: impl Fn(u32) -> u32) -> PathBuf {
        let mut bytes = std::fs::read(p).unwrap();
        let at = bytes.windows(4).rposition(|w| w == b"elst").unwrap() + 4;
        // Version 0 and one entry.
        assert_eq!(bytes[at..at + 8], [0, 0, 0, 0, 0, 0, 0, 1]);
        let old = u32::from_be_bytes(bytes[at + 8..at + 12].try_into().unwrap());
        bytes[at + 8..at + 12].copy_from_slice(&f(old).to_be_bytes());
        let out = p.with_file_name(name);
        std::fs::write(&out, bytes).unwrap();
        out
    }

    /// Copy of the mp4 at `p` with the start and length of its one-entry `elst` replaced.
    fn with_segment(p: &Path, name: &str, start: u32, len: u32) -> PathBuf {
        let mut bytes = std::fs::read(p).unwrap();
        let at = bytes.windows(4).rposition(|w| w == b"elst").unwrap() + 4;
        // Version 0 and one entry.
        assert_eq!(bytes[at..at + 8], [0, 0, 0, 0, 0, 0, 0, 1]);
        bytes[at + 8..at + 12].copy_from_slice(&len.to_be_bytes());
        bytes[at + 12..at + 16].copy_from_slice(&start.to_be_bytes());
        let out = p.with_file_name(name);
        std::fs::write(&out, bytes).unwrap();
        out
    }

    /// The timescale and duration of the single `mdhd` of an mp4 (version 0).
    fn media_clock(bytes: &[u8]) -> (u32, u32) {
        let at = bytes.windows(4).rposition(|w| w == b"mdhd").unwrap() + 4;
        assert_eq!(bytes[at], 0, "mdhd version");
        let get = |o: usize| u32::from_be_bytes(bytes[o..o + 4].try_into().unwrap());
        (get(at + 12), get(at + 16))
    }

    /// Asserts that two interleaved stereo buffers are equal, naming the first frame that differs.
    fn assert_same_frames(got: &[f32], want: &[f32], what: &str) {
        if let Some(i) = got.iter().zip(want).position(|(a, b)| a != b) {
            panic!(
                "{what}: frame {} differs: {} against {}",
                i / 2,
                got[i],
                want[i]
            );
        }
        assert_eq!(got.len() / 2, want.len() / 2, "{what}: frames");
    }

    #[test]
    fn edit_longer_than_the_media_reports_the_media_duration() {
        let Some(p) = sine_fixture("aac", "1", "over.m4a") else {
            return;
        };
        let over = with_segment_duration(&p, "over-patched.m4a", |_| i32::MAX as u32);
        // The media duration of `mdhd` version 0: 49152 frames, or 49024 from ffmpeg 6, which
        // writes the last packet short.
        let bytes = std::fs::read(&over).unwrap();
        let at = bytes.windows(4).rposition(|w| w == b"mdhd").unwrap() + 4;
        assert_eq!(bytes[at], 0);
        let media = u32::from_be_bytes(bytes[at + 16..at + 20].try_into().unwrap());
        assert!([49024, 49152].contains(&media), "{media}");
        let frames = decode_all(&mut Decoder::open(&over).unwrap());
        let duration = Decoder::open(&over).unwrap().info.duration;
        for p in [p, over] {
            let _ = std::fs::remove_file(p);
        }
        // All media frames but the 1024 of priming.
        let expected = media - 1024;
        assert_eq!(frames as u64, u64::from(expected));
        assert!(
            near(duration.unwrap(), f64::from(expected) / 48000.0),
            "{duration:?}"
        );
    }

    #[test]
    fn mp4_kbps_of_a_cropped_track_is_the_media_bitrate() {
        let Some(p) = sine_fixture("aac", "10", "crop.m4a") else {
            return;
        };
        let cropped = with_segment_duration(&p, "crop-patched.m4a", |d| d / 10);
        let full = Decoder::open(&p).unwrap().info;
        let crop = Decoder::open(&cropped).unwrap().info;
        for p in [p, cropped] {
            let _ = std::fs::remove_file(p);
        }
        assert!(near(crop.duration.unwrap(), 1.0), "{:?}", crop.duration);
        let (full, crop) = (full.kbps.unwrap(), crop.kbps.unwrap());
        assert!(
            crop.abs_diff(full) <= full / 50 + 1,
            "{crop} against {full}"
        );
    }

    fn sine_fixture(codec: &str, secs: &str, name: &str) -> Option<PathBuf> {
        let src = format!("sine=frequency=440:sample_rate=48000:duration={secs}");
        fixtures::ffmpeg_fixture(
            &["-f", "lavfi", "-i", &src, "-ac", "2", "-c:a", codec],
            name,
        )
    }

    #[test]
    fn lame_mp3_decodes_exactly_and_seeks_exactly() {
        let Some(short) = sine_fixture("libmp3lame", "1", "pin-1s.mp3") else {
            return;
        };
        let Some(long) = sine_fixture("libmp3lame", "3", "pin-3s.mp3") else {
            return;
        };
        let frames = decode_all(&mut Decoder::open(&short).unwrap());
        let total = decode_all(&mut Decoder::open(&long).unwrap());
        let (reached, skipped) = seek_skipped(&long, total, 1.5);
        let _ = std::fs::remove_file(&short);
        let _ = std::fs::remove_file(&long);
        assert_eq!(frames, 48000);
        assert_eq!(skipped, 72000);
        assert!((reached - 1.5).abs() <= 0.001, "reached {reached}");
    }

    #[test]
    fn flac_decodes_exactly_and_seeks_exactly() {
        let Some(short) = sine_fixture("flac", "1", "pin-1s.flac") else {
            return;
        };
        let Some(long) = sine_fixture("flac", "3", "pin-3s.flac") else {
            return;
        };
        let frames = decode_all(&mut Decoder::open(&short).unwrap());
        let total = decode_all(&mut Decoder::open(&long).unwrap());
        let (reached, skipped) = seek_skipped(&long, total, 1.5);
        let _ = std::fs::remove_file(&short);
        let _ = std::fs::remove_file(&long);
        assert_eq!(frames, 48000);
        assert_eq!(skipped, 72000);
        assert!((reached - 1.5).abs() <= 0.001, "reached {reached}");
    }

    /// 3 s of an AAC sine in an M4A; `flags` go to the muxer.
    fn m4a(flags: &[&str], name: &str) -> Option<PathBuf> {
        let src = "sine=frequency=440:sample_rate=48000:duration=3";
        let mut args = vec!["-f", "lavfi", "-i", src, "-c:a", "aac", "-ac", "2"];
        args.extend_from_slice(flags);
        fixtures::ffmpeg_fixture(&args, name)
    }

    #[test]
    fn an_m4a_read_to_its_end_seeks_again_and_again() {
        let Some(p) = m4a(&[], "seek-end.m4a") else {
            return;
        };
        let mut d = Decoder::open(&p).unwrap();
        decode_all(&mut d);
        d.seek(Duration::from_secs(1)).unwrap();
        assert!(!d.spent, "the new reader is not spent");
        assert!(d.next_frames(&mut Vec::new()).unwrap());
        let reached = d.seek(Duration::from_secs(2)).unwrap();
        assert!(near(reached, 2.0), "{reached:?}");
        let frames = decode_all(&mut d);
        assert!(frames.abs_diff(48_000) <= 4096, "{frames}");
    }

    #[test]
    fn a_failed_seek_of_a_fragmented_m4a_does_not_stop_the_next() {
        let flags = [
            "-movflags",
            "+frag_keyframe+empty_moov",
            "-frag_duration",
            "500000",
        ];
        let Some(p) = m4a(&flags, "seek-frag.m4a") else {
            return;
        };
        let mut d = Decoder::open(&p).unwrap();
        assert!(d.seek(Duration::from_secs(1000)).is_err());
        d.seek(Duration::from_secs(1)).unwrap();
        assert!(d.next_frames(&mut Vec::new()).unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn an_ended_m4a_that_is_gone_or_a_named_pipe_fails_to_seek() {
        let Some(p) = m4a(&[], "seek-gone.m4a") else {
            return;
        };
        let mut d = Decoder::open(&p).unwrap();
        decode_all(&mut d);
        std::fs::remove_file(&p).unwrap();
        assert!(d.seek(Duration::from_secs(1)).is_err());
        assert!(!d.next_frames(&mut Vec::new()).unwrap());

        let made = std::process::Command::new("mkfifo").arg(&p).status();
        assert!(made.is_ok_and(|s| s.success()));
        // On its own thread: an open with no writer never returns and would hang the suite.
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let failed = d.seek(Duration::from_secs(1)).is_err();
            let more = d.next_frames(&mut Vec::new()).unwrap();
            tx.send((failed, more))
        });
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Ok((true, false)));
        std::fs::remove_file(&p).unwrap();
    }

    /// An edited mp4 stops before the packet behind its edit; the packet that holds the end is
    /// trimmed to the frame, as in 0.9.1.
    #[test]
    fn an_edited_mp4_stops_at_the_end_of_its_edit() {
        let Some(p) = noise("120", 44100, 1, "", &AAC, "edit-end.m4a") else {
            return;
        };
        let mut plain = Decoder::open(&p).unwrap();
        let mut want = Vec::new();
        while plain.next_frames(&mut want).unwrap() {}
        let (_, media) = media_clock(&std::fs::read(&p).unwrap());
        for (name, len) in [
            ("edit-10000.m4a", 10_000u32),
            ("edit-border.m4a", 10_240),
            ("edit-long.m4a", i32::MAX as u32),
        ] {
            let patched = with_segment(&p, name, 1024, len);
            let bytes = std::fs::read(&patched).unwrap();
            let (source, read) = fixtures::CountingSource::new(bytes);
            let mut d = Decoder::open_source(&patched, Box::new(source)).unwrap();
            let mut got = Vec::new();
            let last_read = loop {
                let before = read.load(Ordering::Relaxed);
                let more = d.next_frames(&mut got).unwrap();
                let now = read.load(Ordering::Relaxed);
                if !more {
                    break now - before;
                }
            };
            let short = len != i32::MAX as u32;
            assert!(
                last_read < 256 * 1024,
                "{name}: the last call read {last_read} bytes"
            );
            if short {
                assert_same_frames(&got, &want[..len as usize * 2], name);
                assert!(!d.spent, "{name}: the edit end is not the end of the file");
            } else {
                let common = got.len().min(want.len());
                assert_same_frames(&got[..common], &want[..common], name);
                assert_eq!(
                    got.len() / 2,
                    media as usize - 1024,
                    "{name}: frames to the media end"
                );
            }
            assert!(!d.next_frames(&mut got).unwrap(), "{name}: a second call");
            assert_eq!(
                d.seek(Duration::ZERO).unwrap(),
                Duration::ZERO,
                "{name}: seek(0)"
            );
            let mut again = Vec::new();
            while d.next_frames(&mut again).unwrap() {}
            assert_same_frames(&again, &got, &format!("{name}: after seek(0)"));
        }
    }

    /// An edit that starts 100 s in is reached by a seek at open, not by decoding before it.
    #[test]
    fn an_edit_that_starts_far_in_seeks_to_it_at_open() {
        let Some(p) = noise("120", 44100, 1, "", &AAC, "far-edit.m4a") else {
            return;
        };
        let mut plain = Decoder::open(&p).unwrap();
        let mut all = Vec::new();
        while plain.next_frames(&mut all).unwrap() {}
        let bytes = std::fs::read(&p).unwrap();
        let at = bytes.windows(4).rposition(|w| w == b"elst").unwrap() + 4;
        let old_len = u32::from_be_bytes(bytes[at + 8..at + 12].try_into().unwrap());
        let old_start = u32::from_be_bytes(bytes[at + 12..at + 16].try_into().unwrap());
        let (scale, _) = media_clock(&bytes);
        // 100 s into the media, ending where the unpatched edit ends.
        let start = 100 * scale;
        let len = old_start + old_len - start;
        let patched = with_segment(&p, "far-edit-patched.m4a", start, len);
        let from = (start - old_start) as usize * 2;
        let before = u64::from(start / 1024);
        let mut d = Decoder::open(&patched).unwrap();
        let mut got = Vec::new();
        assert!(d.next_frames(&mut got).unwrap());
        let read = d.packets;
        assert!(
            read < before / 3,
            "{read} packets of {before} before the edit"
        );
        while d.next_frames(&mut got).unwrap() {}
        assert_same_frames(&got, &all[from..], "frames from 100 s");
    }

    /// A failed seek at opening keeps the file opened from 0, as in 0.9.1.
    #[test]
    fn an_edit_that_starts_past_the_media_opens_from_the_start() {
        let Some(p) = m4a(&[], "past-edit.m4a") else {
            return;
        };
        let bytes = std::fs::read(&p).unwrap();
        let at = bytes.windows(4).rposition(|w| w == b"elst").unwrap() + 4;
        let old_len = u32::from_be_bytes(bytes[at + 8..at + 12].try_into().unwrap());
        let (scale, _) = media_clock(&bytes);
        let patched = with_segment(&p, "past-edit-patched.m4a", 100 * scale, old_len);
        let mut d = Decoder::open(&patched).unwrap();
        assert_eq!(decode_all(&mut d), 0);
        assert_eq!(d.info.duration, None);
    }

    /// A straight decode: its frames, and each rate with the first frame that has it, listed
    /// anew at each link of a chain.
    fn straight(p: &Path) -> (Vec<f32>, Vec<(usize, u32)>) {
        let mut d = Decoder::open(p).unwrap();
        let (mut out, mut rates) = (Vec::new(), Vec::<(usize, u32)>::new());
        let (mut from, mut link) = (0, 0);
        while d.next_frames(&mut out).unwrap() {
            if rates
                .last()
                .is_none_or(|r| r.1 != d.info.sample_rate.unwrap())
                || d.link != link
            {
                link = d.link;
                rates.push((from, d.info.sample_rate.unwrap()));
            }
            from = out.len() / 2;
        }
        (out, rates)
    }

    /// Seeks all over the file at `p` and compares the returned position and 1 s of frames with a
    /// straight decode.
    fn check_seeks(p: &Path, tolerance: f32) {
        let (all, rates) = straight(p);
        let total = all.len() / 2;
        // The time in the file and the rate at a frame.
        let time = |frame: usize| {
            let (mut t, mut last) = (0.0, rates[0]);
            for &r in rates.iter().take_while(|r| r.0 <= frame) {
                t += (r.0 - last.0) as f64 / f64::from(last.1);
                last = r;
            }
            (t + (frame - last.0) as f64 / f64::from(last.1), last.1)
        };
        let mut frames: Vec<usize> = [0, 480, 2400, 4800, 9100, 10_000].to_vec();
        let mut x = 99u64;
        for _ in 0..20 {
            x = x
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            frames.push((x >> 33) as usize % total);
        }
        frames.extend([24_000, 14_000, 4800, 480].map(|back| total - back));
        frames.extend(
            rates
                .iter()
                .flat_map(|r| [r.0, r.0 + 100, r.0.saturating_sub(100)]),
        );
        let mut bad = Vec::new();
        let mut check = |d: &mut Decoder, frame: usize, how: &str| {
            let (at, rate) = time(frame);
            let reached = match d.seek(Duration::from_secs_f64(at)) {
                Ok(r) => r.as_secs_f64(),
                Err(e) => return bad.push(format!("{how}{at:.4}: {e:#}")),
            };
            // The comparison starts at the frame of the returned time, at most one off.
            let first = (0..3)
                .map(|o| (frame + o).saturating_sub(1))
                .min_by(|a, b| {
                    let off = |f: &usize| (time(*f).0 - reached).abs();
                    off(a).total_cmp(&off(b))
                })
                .unwrap();
            let off = (time(first).0 - reached).abs() * f64::from(rate);
            let rest = &all[first * 2..];
            let want = rest.len().min(rate as usize * 2);
            let mut got = Vec::new();
            // To one frame past `want`, so that a frame past the end shows.
            while got.len() < want + 2 && d.next_frames(&mut got).unwrap() {}
            let most = got
                .iter()
                .zip(rest)
                .map(|(a, b)| (a - b).abs())
                .fold(0.0, f32::max);
            if off > 0.01 || most > tolerance || got.len() > rest.len() || got.len() < want {
                bad.push(format!(
                    "{how}{at:.4}: {reached:.4}, {} of {want}, difference {most}",
                    got.len()
                ));
            }
        };
        let mut d = Decoder::open(p).unwrap();
        for &f in &frames {
            check(&mut d, f, "");
        }
        for f in [0, total / 2, total - 14_000] {
            let mut rest = Vec::new();
            while d.next_frames(&mut rest).unwrap() {}
            check(&mut d, f, "after the end, ");
        }
        assert!(bad.is_empty(), "{}: {bad:#?}", p.display());
    }

    /// Stereo noise at `rate`, put through `filter` and encoded with `args`.
    fn noise(
        secs: &str,
        rate: u32,
        seed: u32,
        filter: &str,
        args: &[&str],
        name: &str,
    ) -> Option<PathBuf> {
        let channel = |seed: u32| format!("anoisesrc=d={secs}:r={rate}:a=0.4:seed={seed}");
        let src = format!(
            "{}[l];{}[r];[l][r]amerge{filter}",
            channel(seed),
            channel(seed + 1)
        );
        let args = [&["-f", "lavfi", "-i", &src], args].concat();
        fixtures::ffmpeg_fixture(&args, name)
    }

    const PAUSES: &str = ",volume=0:enable='gt(mod(t,2),1)'";
    const OPUS: f32 = 0.0005;
    const AAC: [&str; 4] = ["-c:a", "aac", "-aac_pns", "0"];
    const LIBOPUS: [&str; 2] = ["-c:a", "libopus"];

    /// `check_seeks` on 6 s of noise.
    fn check_noise(rate: u32, filter: &str, args: &[&str], name: &str, tolerance: f32) {
        if let Some(p) = noise("6", rate, 1, filter, args, name) {
            check_seeks(&p, tolerance);
        }
    }

    /// Two links of 4 s, at `rates`.
    fn check_chain(codec: &str, rates: [u32; 2], ext: &str, tolerance: f32) {
        let [a, b] = [0, 1].map(|i| {
            let args = ["-c:a", codec];
            noise(
                "4",
                rates[i],
                7 + i as u32 * 2,
                "",
                &args,
                &format!("c{i}.{ext}"),
            )
        });
        let (Some(a), Some(b)) = (a, b) else { return };
        let bytes = [std::fs::read(&a).unwrap(), std::fs::read(b).unwrap()].concat();
        std::fs::write(&a, bytes).unwrap();
        check_seeks(&a, tolerance);
    }

    /// The length of a straight decode and its last rate.
    fn decoded_duration(p: &Path) -> (Duration, u32) {
        let (all, rates) = straight(p);
        let total = all.len() / 2;
        let (mut t, mut last) = (0.0f64, rates[0]);
        for &(from, rate) in rates.iter().skip(1) {
            t += (from - last.0) as f64 / f64::from(last.1);
            last = (from, rate);
        }
        t += (total - last.0) as f64 / f64::from(last.1);
        (Duration::from_secs_f64(t), last.1)
    }

    /// Asserts that the length `Decoder::open` reports is within one frame of the decoded one.
    fn assert_duration_matches_decode(p: &Path) {
        let mut d = Decoder::open(p).unwrap();
        let got = d.info.duration.expect("duration");
        let frames = decode_all(&mut d);
        let rate = d.info.sample_rate.unwrap();
        let want = Duration::from_secs_f64(frames as f64 / f64::from(rate));
        let frame = Duration::from_secs_f64(1.0 / f64::from(rate));
        assert!(
            got.as_nanos().abs_diff(want.as_nanos()) <= frame.as_nanos(),
            "{}: duration {got:?}, decoded {frames} frames = {want:?}",
            p.display()
        );
    }

    #[test]
    fn ogg_start_offset_seeks_and_length() {
        let formats = [
            ("libvorbis", 44100u32, "ogg", 0.0f32),
            ("flac", 44100, "oga", 0.0),
            ("libopus", 48000, "opus", OPUS),
        ];
        for (codec, rate, ext, tolerance) in formats {
            for offset in ["100", "0.5"] {
                let args = ["-c:a", codec, "-output_ts_offset", offset];
                let name = format!("off-{codec}-{offset}.{ext}");
                let Some(p) = noise("6", rate, 1, "", &args, &name) else {
                    return;
                };
                check_seeks(&p, tolerance);
                assert_duration_matches_decode(&p);
                let _ = std::fs::remove_file(&p);
            }
        }
        let Some(p) = noise("6", 48000, 1, "", &LIBOPUS, "plain.opus") else {
            return;
        };
        check_seeks(&p, OPUS);
        assert_duration_matches_decode(&p);
        let _ = std::fs::remove_file(&p);
    }

    /// Two 4 s Vorbis links, the offsets given, as `check_chain` builds a chain.
    fn offset_chain(offsets: [Option<&str>; 2], name: &str) -> Option<PathBuf> {
        let rates = [44100u32, 32000];
        let [a, b] = [0, 1].map(|i| {
            let mut args = vec!["-c:a", "libvorbis"];
            if let Some(offset) = offsets[i] {
                args.extend(["-output_ts_offset", offset]);
            }
            noise(
                "4",
                rates[i],
                7 + i as u32 * 2,
                "",
                &args,
                &format!("{name}-{i}.ogg"),
            )
        });
        let (Some(a), Some(b)) = (a, b) else {
            return None;
        };
        let bytes = [std::fs::read(&a).unwrap(), std::fs::read(b).unwrap()].concat();
        std::fs::write(&a, bytes).unwrap();
        Some(a)
    }

    #[test]
    fn chained_vorbis_with_offset_links() {
        for (offsets, name) in [
            ([Some("50"), None], "offchain-first.ogg"),
            ([None, Some("50")], "offchain-second.ogg"),
        ] {
            let Some(p) = offset_chain(offsets, name) else {
                return;
            };
            let links = scan_chain_path(&p).expect("chain");
            assert_eq!(links.len(), 2, "{name}");
            check_seeks(&p, 0.0);
            let got = Decoder::open(&p).unwrap().info.duration.expect("duration");
            let (want, rate) = decoded_duration(&p);
            let frame = Duration::from_secs_f64(1.0 / f64::from(rate));
            assert!(
                got.as_nanos().abs_diff(want.as_nanos()) <= frame.as_nanos(),
                "{name}: duration {got:?}, decoded {want:?}"
            );
            let _ = std::fs::remove_file(&p);
        }
    }

    /// Seeks `d` to `at`; the returned position is within one frame and the next second matches
    /// the straight decode `all`, whose rate changes are in `rates`.
    fn check_seek_at(
        d: &mut Decoder,
        all: &[f32],
        rates: &[(usize, u32)],
        at: Duration,
        tolerance: f32,
    ) {
        let reached = d.seek(at).unwrap();
        let total = all.len() / 2;
        let (mut acc, mut first, mut rate) = (0.0f64, 0usize, rates[0].1);
        for (j, &(from, r)) in rates.iter().enumerate() {
            let end = rates.get(j + 1).map_or(total, |n| n.0);
            let secs = (end - from) as f64 / f64::from(r);
            if reached.as_secs_f64() < acc + secs || j + 1 == rates.len() {
                let off = ((reached.as_secs_f64() - acc) * f64::from(r)).round() as usize;
                first = from + off.min(end - from);
                rate = r;
                break;
            }
            acc += secs;
        }
        // The position is cut to nanoseconds.
        assert!(
            (reached.as_secs_f64() - at.as_secs_f64()).abs() <= 1.0 / f64::from(rate) + 1e-9,
            "seek to {at:?} returned {reached:?}"
        );
        let want = (total - first).min(rate as usize) * 2;
        let mut got = Vec::new();
        // One frame past `want`, so that a frame past the end shows.
        while got.len() < want + 2 && d.next_frames(&mut got).unwrap() {}
        let rest = &all[first * 2..];
        let most = got
            .iter()
            .zip(rest)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max);
        assert!(
            most <= tolerance && got.len() <= rest.len() && got.len() >= want,
            "seek to {at:?}: {} frames of {want}, difference {most}",
            got.len()
        );
    }

    #[test]
    fn cut_chained_ogg_keeps_all_its_links() {
        let Some(base) = offset_chain([None, None], "cut-chain") else {
            return;
        };
        let bytes = std::fs::read(&base).unwrap();
        let last = bytes.windows(4).rposition(|w| w == b"OggS").unwrap();
        for (name, end) in [
            ("cut-chain-500.ogg", bytes.len() - 500),
            ("cut-chain-2.ogg", last + 2),
            ("cut-chain-20.ogg", last + 20),
        ] {
            let p = base.with_file_name(name);
            std::fs::write(&p, &bytes[..end]).unwrap();
            assert!(
                scan_chain_path(&p).is_some_and(|links| links.len() > 1),
                "{name}: not a chain for writing tags"
            );
            let (all, rates) = straight(&p);
            let total = all.len() / 2;
            let (want, rate) = decoded_duration(&p);
            let got = Decoder::open(&p).unwrap().info.duration.expect("duration");
            let frame = Duration::from_secs_f64(1.0 / f64::from(rate));
            assert!(
                got.as_nanos().abs_diff(want.as_nanos()) <= frame.as_nanos(),
                "{name}: duration {got:?}, decoded {want:?}"
            );
            let mut d = Decoder::open(&p).unwrap();
            check_seek_at(&mut d, &all, &rates, Duration::from_secs(5), 0.0);
            check_seek_at(&mut d, &all, &rates, want - Duration::from_millis(100), 0.0);
            let mut d = Decoder::open(&p).unwrap();
            assert!(
                d.seek(Duration::from_secs(1000)).is_err(),
                "{name}: seek past the end succeeded"
            );
            assert_eq!(decode_all(&mut d), total, "{name}: after failed seek");
            let _ = std::fs::remove_file(&p);
        }
        let _ = std::fs::remove_file(&base);
    }

    /// Complete Ogg pages of `bytes` as (offset, end, granule).
    fn ogg_pages(bytes: &[u8]) -> Vec<(usize, usize, i64)> {
        let mut pages = Vec::new();
        let mut pos = 0;
        while pos + OGG_HEADER_LEN <= bytes.len()
            && &bytes[pos..pos + 4] == b"OggS"
            && bytes[pos + 4] == 0
        {
            let ns = bytes[pos + 26] as usize;
            let Some(lacing) = bytes.get(pos + OGG_HEADER_LEN..pos + OGG_HEADER_LEN + ns) else {
                break;
            };
            let body: usize = lacing.iter().map(|&b| b as usize).sum();
            let end = pos + OGG_HEADER_LEN + ns + body;
            if end > bytes.len() {
                break;
            }
            let granule = i64::from_le_bytes(bytes[pos + 6..pos + 14].try_into().unwrap());
            pages.push((pos, end, granule));
            pos = end;
        }
        pages
    }

    #[test]
    fn cut_chain_without_sound_and_trailing_bytes_is_no_chain() {
        let Some(base) = offset_chain([None, None], "cut-edge") else {
            return;
        };
        let bytes = std::fs::read(&base).unwrap();
        let second = scan_chain_path(&base).expect("chain")[1].offset as usize;
        let header_end = ogg_pages(&bytes)
            .into_iter()
            .find(|&(pos, _, granule)| pos >= second && granule > 0)
            .expect("first page with sound")
            .0;
        // The second link keeps its header pages and one byte behind them.
        let header_cut = base.with_file_name("cut-edge-headers.ogg");
        std::fs::write(&header_cut, &bytes[..header_end + 1]).unwrap();
        assert!(
            scan_chain_path(&header_cut).is_none(),
            "a cut link without a page with sound must be dropped"
        );
        // 100 zero bytes behind a whole chain.
        let mut trailing = bytes.clone();
        trailing.extend_from_slice(&[0u8; 100]);
        let zeros = base.with_file_name("cut-edge-zeros.ogg");
        std::fs::write(&zeros, &trailing).unwrap();
        assert!(
            scan_chain_path(&zeros).is_none(),
            "trailing zero bytes must not look like a cut page"
        );
        let mut cursor = std::io::Cursor::new(trailing.as_slice());
        assert_eq!(
            last_page_serial(&mut cursor, trailing.len() as u64),
            None,
            "the last complete page is not followed by another page"
        );
        let _ = std::fs::remove_file(&header_cut);
        let _ = std::fs::remove_file(&zeros);
        let _ = std::fs::remove_file(&base);
    }

    #[test]
    fn key_check_seek_flac() {
        check_noise(44100, "", &[], "k.flac", 0.0);
    }

    #[test]
    fn key_check_seek_wav() {
        check_noise(44100, "", &[], "k.wav", 0.0);
    }

    #[test]
    fn key_check_seek_vorbis() {
        check_noise(44100, "", &["-c:a", "libvorbis"], "k.ogg", 0.0);
    }

    #[test]
    fn key_check_seek_alac() {
        check_noise(44100, "", &["-c:a", "alac"], "ka.m4a", 0.0);
    }

    #[test]
    fn key_check_seek_mp3_constant() {
        check_noise(44100, "", &["-b:a", "192k"], "k192.mp3", 0.0);
    }

    #[test]
    fn key_check_seek_mp3_48k() {
        check_noise(48000, "", &["-b:a", "128k"], "k128.mp3", 0.0);
    }

    #[test]
    fn key_check_seek_mp3_low() {
        check_noise(44100, "", &["-b:a", "32k"], "k32.mp3", 0.0);
    }

    #[test]
    fn key_check_seek_mp3_variable9() {
        check_noise(44100, PAUSES, &["-q:a", "9"], "kv9.mp3", 0.0);
    }

    #[test]
    fn key_check_seek_mp3_no_xing() {
        check_noise(
            44100,
            PAUSES,
            &["-q:a", "4", "-write_xing", "0"],
            "kx.mp3",
            0.0,
        );
    }

    #[test]
    fn key_check_seek_mp3_8k() {
        check_noise(8000, "", &["-b:a", "16k"], "k8.mp3", 0.0);
    }

    #[test]
    fn key_check_seek_mp3_16k() {
        check_noise(16000, PAUSES, &["-q:a", "9"], "k16.mp3", 0.0);
    }

    #[test]
    fn key_check_seek_m4a_48k() {
        let args = [&AAC[..], &["-b:a", "48k"]].concat();
        check_noise(44100, "", &args, "k48.m4a", 0.0);
    }

    #[test]
    fn key_check_seek_m4a_8k() {
        check_noise(8000, "", &AAC, "k8.m4a", 0.0);
    }

    #[test]
    fn key_check_seek_m4a_fragmented() {
        let args = [
            &AAC[..],
            &[
                "-movflags",
                "+frag_keyframe+empty_moov",
                "-frag_duration",
                "1000000",
            ],
        ]
        .concat();
        check_noise(44100, "", &args, "kf.m4a", 0.0);
    }

    #[test]
    fn key_check_seek_mp4_video() {
        let video = [
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=64x64:rate=25:duration=5",
            "-map",
            "0:a",
            "-map",
            "1:v",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
        ];
        let args = [&video[..], &AAC].concat();
        check_noise(48000, "", &args, "v.mp4", 0.0);
    }

    /// Noise bands (PNS) of an AAC are new noise at each decode: only the place is checked.
    #[test]
    fn key_check_seek_aac_noise_bands() {
        let args = ["-c:a", "aac", "-ac", "1", "-b:a", "48k"];
        let Some(p) = noise("6", 44100, 1, "", &args, "pns.m4a") else {
            return;
        };
        let all = straight(&p).0;
        let mut d = Decoder::open(&p).unwrap();
        for frame in [0, 480, 9100, 77_777, 100_000, 201_234, 230_000] {
            let target = Duration::from_secs_f64(frame as f64 / 44100.0);
            let at = (d.seek(target).unwrap().as_secs_f64() * 44100.0).round() as usize;
            assert!(at.abs_diff(frame) <= 1, "{at} for {frame}");
            let mut got = Vec::new();
            while got.len() < 20_000 && d.next_frames(&mut got).unwrap() {}
            let error = |from: usize| -> f64 {
                let pairs = got[..20_000].iter().zip(&all[from * 2..]);
                pairs.map(|(a, b)| f64::from(a - b).powi(2)).sum()
            };
            let near = at.saturating_sub(50)..=at + 50;
            let best = near.min_by(|a, b| error(*a).total_cmp(&error(*b)));
            assert_eq!(best, Some(at), "seek to frame {frame}");
        }
    }

    #[test]
    fn key_check_seek_opus_long() {
        let args = ["-c:a", "libopus", "-frame_duration", "60"];
        check_noise(48000, "", &args, "k60.opus", OPUS);
    }

    #[test]
    fn key_check_seek_opus_voip() {
        let args = ["-c:a", "libopus", "-application", "voip", "-b:a", "12k"];
        check_noise(48000, "", &args, "kvoip.opus", OPUS);
    }

    #[test]
    fn key_check_seek_opus_hybrid() {
        let args = ["-c:a", "libopus", "-application", "voip", "-b:a", "32k"];
        check_noise(48000, "", &args, "khyb.opus", OPUS);
    }

    #[test]
    fn key_check_seek_opus_offset() {
        let args = ["-c:a", "libopus", "-output_ts_offset", "100"];
        check_noise(48000, "", &args, "koff.opus", OPUS);
    }

    #[test]
    fn key_check_seek_mp4_opus_fragmented() {
        let args = [
            "-c:a",
            "libopus",
            "-movflags",
            "+frag_keyframe+empty_moov",
            "-frag_duration",
            "1000000",
        ];
        check_noise(48000, "", &args, "kof.mp4", OPUS);
    }

    #[test]
    fn key_check_seek_mp3_variable() {
        check_noise(44100, PAUSES, &["-q:a", "2"], "kv.mp3", 0.0);
    }

    #[test]
    fn key_check_seek_m4a() {
        check_noise(44100, "", &AAC, "k.m4a", 0.0);
    }

    #[test]
    fn key_check_seek_m4a_edited() {
        let Some(p) = noise("6", 44100, 1, "", &AAC, "e.m4a") else {
            return;
        };
        // The edit starts 45000 frames into the media and lasts two thirds as long.
        let mut bytes = std::fs::read(&p).unwrap();
        let at = bytes.windows(4).rposition(|w| w == b"elst").unwrap() + 4;
        let old = u32::from_be_bytes(bytes[at + 8..at + 12].try_into().unwrap());
        bytes[at + 8..at + 12].copy_from_slice(&(old / 3 * 2).to_be_bytes());
        bytes[at + 12..at + 16].copy_from_slice(&45_000u32.to_be_bytes());
        std::fs::write(&p, bytes).unwrap();
        check_seeks(&p, 0.0);
    }

    #[test]
    fn key_check_seek_opus() {
        check_noise(48000, "", &LIBOPUS, "k.opus", OPUS);
    }

    /// Packets shorter than the pre-skip.
    #[test]
    fn key_check_seek_opus_short() {
        let args = ["-c:a", "libopus", "-frame_duration", "2.5"];
        check_noise(48000, "", &args, "k25.opus", OPUS);
    }

    #[test]
    fn key_check_seek_mp4_opus() {
        check_noise(48000, "", &LIBOPUS, "ko.mp4", OPUS);
    }

    /// The `dOps` box of an mp4 is big-endian. With and without an edit list, position 0 is the
    /// same sample as in Ogg.
    #[test]
    fn mp4_opus_starts_after_its_pre_skip() {
        let flags = "+frag_keyframe+empty_moov";
        let fragmented = ["-c:a", "libopus", "-movflags", flags];
        let ogg = noise("1", 48000, 1, "", &LIBOPUS, "same.opus");
        let mp4 = noise("1", 48000, 1, "", &LIBOPUS, "same.mp4");
        let frag = noise("1", 48000, 1, "", &fragmented, "frag.mp4");
        let (Some(ogg), Some(mp4), Some(frag)) = (ogg, mp4, frag) else {
            return;
        };
        let want = straight(&ogg).0;
        assert!(straight(&mp4).0 == want);
        // Without an edit list the padding of the last packet stays.
        assert!(straight(&frag).0.starts_with(&want));
    }

    #[test]
    fn key_check_seek_webm() {
        check_noise(48000, "", &LIBOPUS, "k.webm", OPUS);
    }

    #[test]
    fn key_check_seek_webm_short() {
        let args = ["-c:a", "libopus", "-frame_duration", "2.5"];
        check_noise(48000, "", &args, "k25.webm", OPUS);
    }

    #[test]
    fn key_check_seek_webm_long() {
        let args = ["-c:a", "libopus", "-frame_duration", "60"];
        check_noise(48000, "", &args, "k60.webm", OPUS);
    }

    #[test]
    fn key_check_seek_mkv_opus() {
        check_noise(48000, "", &LIBOPUS, "k.mkv", OPUS);
    }

    /// Several clusters, so that the seeks far in go by the cues.
    #[test]
    fn key_check_seek_long_webm() {
        if let Some(p) = noise("110", 48000, 1, "", &LIBOPUS, "long.webm") {
            check_seeks(&p, OPUS);
        }
    }

    #[test]
    fn key_check_seek_webm_without_cues() {
        let args = ["-c:a", "libopus", "-live", "1"];
        let Some(p) = noise("110", 48000, 1, "", &args, "live.webm") else {
            return;
        };
        let bytes = std::fs::read(&p).unwrap();
        assert!(!bytes.windows(4).any(|w| w == [0x1c, 0x53, 0xbb, 0x6b]));
        check_seeks(&p, OPUS);
    }

    #[cfg(unix)]
    #[test]
    fn a_webm_that_is_gone_or_a_named_pipe_fails_to_seek_and_plays_on() {
        let Some(p) = noise("3", 48000, 1, "", &LIBOPUS, "gone.webm") else {
            return;
        };
        let all = straight(&p).0;
        let mut d = Decoder::open(&p).unwrap();
        let mut got = Vec::new();
        assert!(d.next_frames(&mut got).unwrap());
        let past = d.seek(Duration::from_secs(1000)).unwrap_err();
        assert_eq!(
            format!("{past:#}"),
            "Cannot go there: the file ends earlier: seek failed: past the end"
        );
        assert!(d.next_frames(&mut got).unwrap());
        std::fs::remove_file(&p).unwrap();
        assert!(d.seek(Duration::from_secs(1)).is_err());
        assert!(d.next_frames(&mut got).unwrap());
        let made = std::process::Command::new("mkfifo").arg(&p).status();
        assert!(made.is_ok_and(|s| s.success()));
        // On its own thread: an open with no writer never returns and would hang the suite.
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let failed = d.seek(Duration::from_secs(1)).is_err();
            while d.next_frames(&mut got).unwrap() {}
            tx.send((failed, got))
        });
        let (failed, got) = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(failed);
        assert!(got == all);
        std::fs::remove_file(&p).unwrap();
    }

    #[test]
    fn key_check_seek_chained_vorbis() {
        check_chain("libvorbis", [44100, 32000], "ogg", 0.0);
    }

    #[test]
    fn key_check_seek_chained_opus() {
        check_chain("libopus", [48000, 48000], "opus", OPUS);
    }

    /// ffmpeg cues every subtitle line, so clusters of 30 s get cues far inside them.
    #[test]
    fn key_check_seek_mkv_long_clusters() {
        let Some(audio) = noise("100", 48000, 1, "", &LIBOPUS, "audio.opus") else {
            return;
        };
        let srt: String = (1..100)
            .step_by(5)
            .map(|s| {
                let at = format!("00:{:02}:{:02}", s / 60, s % 60);
                format!("{s}\n{at},000 --> {at},500\nx\n\n")
            })
            .collect();
        let subs = audio.with_file_name("cues.srt");
        std::fs::write(&subs, srt).unwrap();
        let args = [
            "-i",
            audio.to_str().unwrap(),
            "-i",
            subs.to_str().unwrap(),
            "-c",
            "copy",
            "-cluster_time_limit",
            "30000",
            "-cluster_size_limit",
            "10000000",
        ];
        let clusters = fixtures::ffmpeg_fixture(&args, "clusters.mkv").unwrap();
        check_seeks(&clusters, OPUS);
        // mkvmerge gives a file with sound only a tick of about one frame, which is no whole part
        // of a second. Here a tick is 999,999 ns: 0.1 ms off at the end, less than a packet.
        let mut bytes = std::fs::read(&clusters).unwrap();
        let scale = [0x2a, 0xd7, 0xb1, 0x83, 0x0f, 0x42, 0x40];
        let at = bytes.windows(7).position(|w| w == scale).unwrap();
        bytes[at + 6] = 0x3f;
        std::fs::write(&clusters, bytes).unwrap();
        check_seeks(&clusters, OPUS);
    }

    #[test]
    fn a_webm_and_an_mkv_report_their_duration_and_no_bitrate() {
        for name in ["d.webm", "d.mkv"] {
            let Some(p) = noise("3", 48000, 1, "", &LIBOPUS, name) else {
                return;
            };
            let d = Decoder::open(&p).unwrap();
            let secs = d.info.duration.expect(name).as_secs_f64();
            assert!((secs - 3.0).abs() < 0.1, "{name}: {secs}");
            assert_eq!(d.info.kbps, None, "{name}");
        }
    }

    /// The pre-skip is counted at 48 kHz, the ticks of an mp4 at the rate of its `mdhd`.
    #[test]
    fn mp4_opus_with_a_millisecond_time_scale_drops_its_pre_skip() {
        let Some(p) = noise("1", 48000, 1, "", &LIBOPUS, "scale.mp4") else {
            return;
        };
        let want = straight(&p).0;
        let mut bytes = std::fs::read(&p).unwrap();
        let body = |b: &[u8], name: &[u8]| b.windows(4).rposition(|w| w == name).unwrap() + 4;
        let get = |b: &[u8], at: usize| u32::from_be_bytes(b[at..at + 4].try_into().unwrap());
        let put = |b: &mut [u8], at: usize, v: u32| b[at..at + 4].copy_from_slice(&v.to_be_bytes());
        // From 48000 ticks per second to 1000.
        let mdhd = body(&bytes, b"mdhd");
        put(&mut bytes, mdhd + 12, 1000);
        let duration = get(&bytes, mdhd + 16) / 48;
        put(&mut bytes, mdhd + 16, duration);
        let stts = body(&bytes, b"stts");
        for entry in 0..get(&bytes, stts + 4) as usize {
            let at = stts + 12 + entry * 8;
            let delta = get(&bytes, at) / 48;
            put(&mut bytes, at, delta);
        }
        let media_time = body(&bytes, b"elst") + 12;
        assert_eq!(get(&bytes, media_time), 312);
        // The pre-skip is 6.5 ticks. An edit of 6 wins over the rounded 7; an edit of 0 does not
        // hold the pre-skip, so 7 ticks, 336 frames, go.
        for (edit, frames) in [(6, 288), (0, 336)] {
            put(&mut bytes, media_time, edit);
            std::fs::write(&p, &bytes).unwrap();
            let got = straight(&p).0;
            // `want` starts at frame 312.
            let (got_from, want_from) = if frames < 312 {
                (312 - frames, 0)
            } else {
                (0, frames - 312)
            };
            let n = 40_000;
            assert!(
                got[got_from * 2..][..n] == want[want_from * 2..][..n],
                "edit {edit}"
            );
            let mut d = Decoder::open(&p).unwrap();
            assert_eq!(
                d.seek(Duration::from_millis(500)).unwrap(),
                Duration::from_millis(500)
            );
            let mut after = Vec::new();
            while after.len() < 2000 && d.next_frames(&mut after).unwrap() {}
            let off = after
                .iter()
                .zip(&got[48_000..])
                .map(|(a, b)| (a - b).abs())
                .fold(0.0, f32::max);
            assert!(off <= OPUS, "edit {edit}: {off}");
        }
    }

    /// Opus in mkv as `Timing::new` places it, with a pre-skip of 312 frames.
    fn mkv_timing() -> Timing {
        Timing {
            clock: TimeBase::try_from_recip(48000),
            origin: 312,
            first: 0,
            lead: 19_200,
            pre_skip: 312,
            coarse: TimeBase::try_from_recip(1000),
        }
    }

    /// What the window says of `p`, which must not open; `{e:#}` keeps `raw` behind the words.
    fn refused(p: &Path, raw: &str) -> String {
        let e = match Decoder::open(p) {
            Ok(_) => panic!("{} opens", p.display()),
            Err(e) => e,
        };
        let words = plain_words(&e);
        let chain = format!("{e:#}");
        assert!(
            chain.starts_with(&format!("{words}: ")) && chain.contains(raw),
            "{chain}"
        );
        words
    }

    #[test]
    fn a_file_that_does_not_open_is_named_in_plain_words() {
        let dir = crate::config::test_dir("decoder-plain-words");
        let [empty, text, missing] = ["empty.mp3", "text.flac", "missing.mp3"].map(|n| dir.join(n));
        std::fs::write(&empty, []).unwrap();
        std::fs::write(&text, &b"<html>not here</html>\n".repeat(200)[..4096]).unwrap();
        let below = text.join("below.mp3");
        let cases = [
            (&empty, "unsupported format: ", "The file is empty"),
            (
                &text,
                "unsupported format: ",
                "Not a supported audio file, or damaged",
            ),
            (&missing, "(os error 2)", "The file is missing"),
            (&below, "(os error 20)", "The file cannot be read"),
            (
                &dir,
                "unsupported format: ",
                "Not a supported audio file, or damaged",
            ),
        ];
        for (p, raw, words) in cases {
            assert_eq!(refused(p, raw), words, "{}", p.display());
        }

        let sine = [
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000:duration=1",
        ];
        let made =
            |name: &str, args: &[&str]| fixtures::ffmpeg_fixture(&[&sine[..], args].concat(), name);
        let Some(flac) = made("cut.flac", &[]) else {
            return;
        };
        let bytes = std::fs::read(&flac).unwrap();
        std::fs::write(&flac, &bytes[..30]).unwrap();
        assert_eq!(
            refused(&flac, "unsupported format: "),
            "Not a supported audio file, or damaged"
        );

        let six_aac = made("six.m4a", &["-ac", "6", "-c:a", "aac"]).unwrap();
        assert_eq!(
            refused(&six_aac, "unsupported codec: "),
            "AAC with more than two channels is not supported"
        );
        let six_opus = made("six.opus", &["-ac", "6", "-c:a", "libopus"]).unwrap();
        assert_eq!(
            refused(&six_opus, "unsupported codec: "),
            "Opus with more than two channels is not supported"
        );
        let ac3 = made("ac3.m4a", &["-c:a", "ac3", "-f", "mp4"]).unwrap();
        assert_eq!(
            refused(&ac3, "unsupported codec: "),
            "The sound format of this file is not supported"
        );
        let silent = fixtures::ffmpeg_fixture(
            &[
                "-f",
                "lavfi",
                "-i",
                "color=c=red:size=32x32:duration=1",
                "-an",
            ],
            "silent.mp4",
        )
        .unwrap();
        assert_eq!(refused(&silent, "no audio track"), "The file has no sound");
        // Sound of a codec that symphonia does not know leaves a track without parameters.
        let speex_mka = made("speex.mka", &["-ar", "16000", "-c:a", "libspeex"]).unwrap();
        let amr_args = [
            "-ar",
            "8000",
            "-ac",
            "1",
            "-c:a",
            "libopencore_amrnb",
            "-f",
            "3gp",
        ];
        let amr = made("amr.mp4", &amr_args).unwrap();
        for p in [&speex_mka, &amr] {
            assert_eq!(
                refused(p, "no audio track"),
                "The file has no sound in a supported format",
                "{}",
                p.display()
            );
        }
        // symphonia's Ogg reader (0.6.1) reads a stream of a codec it does not know to the end of
        // the file, and fails the probe there.
        let speex_ogg = made("speex.ogg", &["-ar", "16000", "-c:a", "libspeex"]).unwrap();
        assert_eq!(
            refused(&speex_ogg, "unsupported format: unexpected end of file"),
            "Not a supported audio file, or damaged"
        );

        // An LC file whose AudioSpecificConfig is made to name HE-AAC.
        let lc = made("he.m4a", &["-ar", "22050", "-ac", "2", "-c:a", "aac"]).unwrap();
        let mut bytes = std::fs::read(&lc).unwrap();
        let config = [0x13, 0x90, 0x56, 0xe5, 0x00];
        let at: Vec<usize> = (0..bytes.len() - 4)
            .filter(|&i| bytes[i..i + 5] == config)
            .collect();
        assert_eq!(at.len(), 1);
        bytes[at[0]..at[0] + 5].copy_from_slice(&[0x2b, 0x92, 0x08, 0x00, 0x00]);
        std::fs::write(&lc, bytes).unwrap();
        assert_eq!(
            refused(&lc, "unsupported codec: "),
            "This kind of AAC (often HE-AAC) is not supported"
        );
    }

    #[test]
    fn a_packet_rate_of_zero_is_an_error_and_is_not_stored() {
        let p = crate::config::test_dir("decoder-rate-zero").join("zero.wav");
        write_wav_ch(&p, 800, 0, 1);
        let mut d = Decoder::open(&p).unwrap();
        let mut out = Vec::new();
        let e = d.next_frames(&mut out).unwrap_err();
        assert_eq!(plain_words(&e), "The file is damaged", "{e:#}");
        assert!(format!("{e:#}").contains("sample rate 0"), "{e:#}");
        assert_eq!((d.info.sample_rate, out.len()), (None, 0));
    }

    #[cfg(unix)]
    #[test]
    fn an_empty_named_pipe_is_not_called_an_empty_file() {
        let pipe = crate::config::test_dir("decoder-plain-pipe").join("pipe.mp3");
        let made = std::process::Command::new("mkfifo").arg(&pipe).status();
        assert!(made.is_ok_and(|s| s.success()));
        let writer = {
            let pipe = pipe.clone();
            std::thread::spawn(move || drop(File::options().write(true).open(pipe)))
        };
        assert_eq!(
            refused(&pipe, "unsupported format: "),
            "Not a supported audio file, or damaged"
        );
        writer.join().unwrap();
    }

    #[test]
    fn an_error_of_the_disk_is_not_called_a_bad_file() {
        use std::io::ErrorKind;
        for (kind, words) in [
            (ErrorKind::NotFound, "The file is missing"),
            (
                ErrorKind::PermissionDenied,
                "No permission to read the file",
            ),
            (ErrorKind::Other, "The file cannot be read"),
        ] {
            assert_eq!(open_words(kind).0, words);
        }
        let p = crate::config::test_dir("decoder-plain-disk").join("a.wav");
        write_wav_ch(&p, 80_000, 8000, 1);
        let bytes = std::fs::read(&p).unwrap();
        let failing = |seekable| Box::new(TestSource::new(bytes.clone(), Some(65536), seekable));
        // Probing a seekable source reads its end for trailing tags.
        let e = Decoder::open_source(&p, failing(true)).err().unwrap();
        assert_eq!(plain_words(&e), "The file cannot be read", "{e:#}");
        let mut d = Decoder::open_source(&p, failing(false)).unwrap();
        let e = loop {
            match d.next_frames(&mut Vec::new()) {
                Ok(true) => {}
                Ok(false) => panic!("the error is not met"),
                Err(e) => break e,
            }
        };
        assert_eq!(plain_words(&e), "The file cannot be read", "{e:#}");
        assert!(format!("{e:#}").contains("injected read error"), "{e:#}");
        // An error without words keeps its own text.
        let bare = anyhow!("inner").context("outer");
        assert_eq!(plain_words(&bare), "outer: inner");
    }

    #[test]
    fn a_track_without_a_time_base_cannot_seek() {
        let timing = Timing {
            clock: None,
            coarse: None,
            ..mkv_timing()
        };
        for secs in [0, 1] {
            let e = timing.target(Duration::from_secs(secs)).unwrap_err();
            assert_eq!(
                format!("{e:#}"),
                "Cannot move the position in this file: seek failed: no time base"
            );
        }
    }

    #[test]
    fn the_reader_tick_of_a_huge_tick_does_not_overflow() {
        assert_eq!(mkv_timing().reader_tick(i64::MAX), i64::MAX / 48 - 6);
    }

    /// Copy of `p` with `len` zero bytes at `at`, in the same folder.
    fn zeroed(p: &Path, name: &str, at: usize, len: usize) -> PathBuf {
        let mut bytes = std::fs::read(p).unwrap();
        bytes[at..at + len].fill(0);
        let out = p.with_file_name(name);
        std::fs::write(&out, bytes).unwrap();
        out
    }

    /// Decoded frames and their rate for a single-rate file.
    fn decoded(p: &Path) -> (Vec<f32>, u32) {
        let (all, rates) = straight(p);
        (all, rates.last().expect("a rate").1)
    }

    /// Max difference over the last second of two decodes at `rate`.
    fn last_second_diff(got: &[f32], want: &[f32], rate: u32) -> f32 {
        let n = (rate as usize * 2).min(got.len()).min(want.len());
        got[got.len() - n..]
            .iter()
            .zip(&want[want.len() - n..])
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max)
    }

    /// The longest run of exactly silent stereo frames.
    fn longest_silence(samples: &[f32]) -> usize {
        silent_run(samples).1
    }

    /// Start and length, in frames, of the longest run of exactly silent stereo frames.
    fn silent_run(samples: &[f32]) -> (usize, usize) {
        let mut longest = (0, 0);
        let mut run = 0;
        for (i, frame) in samples.as_chunks::<2>().0.iter().enumerate() {
            if *frame == [0.0, 0.0] {
                run += 1;
                if run > longest.1 {
                    longest = (i + 1 - run, run);
                }
            } else {
                run = 0;
            }
        }
        longest
    }

    /// A first packet the decoder cannot read gives no silence and no panic.
    #[test]
    fn a_broken_first_packet_is_skipped_without_silence() {
        let Some(p) = noise("6", 44100, 1, "", &AAC, "first.aac") else {
            return;
        };
        let mut bytes = std::fs::read(&p).unwrap();
        // Past the 7-byte ADTS header of the first frame, so its length and sync stay valid. The
        // first element id stays 1 (a channel pair), as the decoder expects for stereo.
        bytes[7..23].fill(0);
        bytes[7] = 0x20;
        let damaged = p.with_file_name("first-bad.aac");
        std::fs::write(&damaged, bytes).unwrap();
        let (want, rate) = decoded(&p);
        let (got, got_rate) = decoded(&damaged);
        assert_eq!(got_rate, rate);
        assert!(got != want, "the first packet was not broken");
        // The intact file without that packet of 1024 frames.
        assert_eq!(got.len(), want.len() - 2048);
        for p in [p, damaged] {
            let _ = std::fs::remove_file(p);
        }
    }

    /// Garbage to the end of an `.aac` gives no panic. It has no sync word, so it gives no
    /// packets either: this proves nothing about the limit of the silence.
    #[test]
    fn garbage_to_the_end_of_an_aac_does_not_panic() {
        let Some(p) = noise("6", 44100, 1, "", &AAC, "tail.aac") else {
            return;
        };
        let mut bytes = std::fs::read(&p).unwrap();
        let mid = bytes.len() / 2;
        bytes[mid..].fill(0xA5);
        let damaged = p.with_file_name("tail-bad.aac");
        std::fs::write(&damaged, bytes).unwrap();
        let (want, rate) = decoded(&p);
        let (got, got_rate) = decoded(&damaged);
        assert_eq!(got_rate, rate);
        assert!(got != want, "the garbage changed nothing");
        assert!(longest_silence(&got) <= rate as usize * 5);
        for p in [p, damaged] {
            let _ = std::fs::remove_file(p);
        }
    }

    /// Noise of `secs` and a copy of it with `len` zero bytes at its middle.
    fn damaged_noise(
        secs: &str,
        rate: u32,
        args: &[&str],
        name: &str,
        len: impl Fn(usize) -> usize,
    ) -> Option<(PathBuf, PathBuf)> {
        let p = noise(secs, rate, 1, "", args, name)?;
        let size = std::fs::read(&p).unwrap().len();
        let len = len(size);
        let damaged = zeroed(&p, &format!("bad-{name}"), (size - len) / 2, len);
        Some((p, damaged))
    }

    /// Calls `next_frames` until it gives silence; returns the frames given before it.
    fn play_to_silence(d: &mut Decoder) -> usize {
        let mut frames = 0;
        loop {
            let mut out = Vec::new();
            assert!(d.next_frames(&mut out).unwrap(), "no silence came");
            if !out.is_empty() && out.iter().all(|&s| s == 0.0) {
                return frames;
            }
            frames += out.len() / 2;
        }
    }

    /// The packet behind a hole is put back for the next call; a seek forgets it.
    #[test]
    fn a_seek_after_the_silence_of_a_gap_forgets_the_packet_behind_it() {
        let formats: [(u32, &[&str], &str, f32); 4] = [
            (44100, &["-c:a", "flac"], "head.flac", 0.0),
            (44100, &["-c:a", "libvorbis"], "head.ogg", 0.0),
            (48000, &["-c:a", "libopus"], "head.opus", OPUS),
            (44100, &["-c:a", "flac"], "head.oga", 0.0),
        ];
        for (rate, args, name, tolerance) in formats {
            let Some((_, damaged)) = damaged_noise("6", rate, args, name, |_| 16) else {
                return;
            };
            let (all, rates) = straight(&damaged);
            // Forward past the hole and the first packet behind it.
            for step in [-1.0, 1.5] {
                let mut d = Decoder::open(&damaged).unwrap();
                let at = play_to_silence(&mut d) as f64 / f64::from(rate) + step;
                check_seek_at(&mut d, &all, &rates, Duration::from_secs_f64(at), tolerance);
            }
        }
        // Into the other link of a chain.
        let Some((_, first)) = damaged_noise("4", 44100, &["-c:a", "libvorbis"], "a.ogg", |_| 16)
        else {
            return;
        };
        let Some(second) = noise("4", 32000, 3, "", &["-c:a", "libvorbis"], "b.ogg") else {
            return;
        };
        let bytes = [
            std::fs::read(&first).unwrap(),
            std::fs::read(second).unwrap(),
        ]
        .concat();
        let chain = first.with_file_name("head-chain.ogg");
        std::fs::write(&chain, bytes).unwrap();
        let (all, rates) = straight(&chain);
        let mut d = Decoder::open(&chain).unwrap();
        play_to_silence(&mut d);
        check_seek_at(&mut d, &all, &rates, Duration::from_secs(5), 0.0);
    }

    /// The silence of a gap is cut at the target of a seek, as sound is: the lead of Opus finds
    /// the gap before the target. Not with Vorbis or Ogg FLAC: without a lead their reader lands
    /// behind the hole, where its times differ from those of a straight decode.
    #[test]
    fn a_seek_into_the_silence_of_a_gap_starts_at_its_target() {
        let formats: [(u32, &[&str], &str, f32); 2] = [
            (44100, &["-c:a", "flac"], "trim.flac", 0.0),
            (48000, &["-c:a", "libopus"], "trim.opus", OPUS),
        ];
        for (rate, args, name, tolerance) in formats {
            let Some((_, damaged)) = damaged_noise("6", rate, args, name, |_| 16) else {
                return;
            };
            let (all, rates) = straight(&damaged);
            let (start, len) = silent_run(&all);
            // Near the start of the silence, so that most of it is still to come.
            let into = (len / 2).min(rate as usize / 100);
            let at = Duration::from_secs_f64((start + into) as f64 / f64::from(rate));
            let mut d = Decoder::open(&damaged).unwrap();
            check_seek_at(&mut d, &all, &rates, at, tolerance);
        }
    }

    /// ffmpeg's stream copy keeps the frame numbers of the source, so the first packet of an
    /// intact FLAC can have a late time. That is no hole: a seek before it gives sound at once.
    #[test]
    fn a_seek_before_the_first_packet_of_a_cut_flac_gives_sound_at_once() {
        let Some(p) = noise("6", 44100, 1, "", &["-c:a", "flac"], "whole.flac") else {
            return;
        };
        let source = p.to_str().unwrap();
        let Some(cut) =
            fixtures::ffmpeg_fixture(&["-ss", "3", "-i", source, "-c", "copy"], "cut.flac")
        else {
            return;
        };
        for read_first in [false, true] {
            for secs in [0, 1] {
                let mut d = Decoder::open(&cut).unwrap();
                if read_first {
                    assert!(d.next_frames(&mut Vec::new()).unwrap());
                }
                d.seek(Duration::from_secs(secs)).unwrap();
                let mut out = Vec::new();
                while out.is_empty() {
                    assert!(d.next_frames(&mut out).unwrap());
                }
                let silent = out.chunks(2).take_while(|f| f[0] == 0.0).count();
                assert!(
                    silent < 10,
                    "seek to {secs} s, read before: {read_first}: {silent} silent frames"
                );
            }
        }
    }

    /// A seek into a hole, or just behind it, returns the position of the first frame given, and
    /// the sound from there stands at its place to the very end. An Ogg reader gives the page
    /// behind the hole one page early, so there the frames are compared behind that page's
    /// silence only.
    #[test]
    fn a_seek_into_a_hole_returns_where_its_first_frame_is() {
        let formats: [(u32, &[&str], &str, f32); 4] = [
            (44100, &["-c:a", "flac"], "hole.flac", 0.0),
            (44100, &["-c:a", "libvorbis"], "hole.ogg", 0.0),
            (48000, &["-c:a", "libopus"], "hole.opus", OPUS),
            (44100, &["-c:a", "flac"], "hole.oga", 0.0),
        ];
        let mut bad = Vec::new();
        for (rate, args, name, tolerance) in formats {
            let Some((p, damaged)) = damaged_noise("6", rate, args, name, |_| 16) else {
                return;
            };
            let (intact, _) = decoded(&p);
            let (all, _) = decoded(&damaged);
            // The hole itself, and the silence of the straight decode, which in Ogg comes later.
            let from = intact.iter().zip(&all).position(|(a, b)| a != b).unwrap() / 2;
            let (silence, len) = silent_run(&all);
            let (end, in_place) = (from + len, silence + len + rate as usize / 20);
            let total = intact.len() / 2;
            for (what, target) in [
                ("inside", (from + end) / 2),
                ("behind", end + rate as usize / 10),
            ] {
                let at = Duration::from_secs_f64(target as f64 / f64::from(rate));
                let mut d = Decoder::open(&damaged).unwrap();
                let reached = d.seek(at).unwrap();
                let mut got = Vec::new();
                while d.next_frames(&mut got).unwrap() {}
                let first = (reached.as_secs_f64() * f64::from(rate)).round() as usize;
                if first.abs_diff(target) > 1 || got.len() / 2 != total - first {
                    bad.push(format!(
                        "{name} {what}: {} frames from {first}, target {target}, total {total}",
                        got.len() / 2
                    ));
                    continue;
                }
                // Native FLAC has its hole at its place: silence up to its end.
                if name.ends_with(".flac") {
                    let silent = end.saturating_sub(first + rate as usize / 20);
                    if got[..silent * 2].iter().any(|&s| s != 0.0) {
                        bad.push(format!("{name} {what}: sound inside the hole"));
                    }
                }
                let sound = in_place.max(first);
                let most = got[(sound - first) * 2..]
                    .iter()
                    .zip(&all[sound * 2..])
                    .map(|(a, b)| (a - b).abs())
                    .fold(0.0, f32::max);
                if most > tolerance {
                    bad.push(format!(
                        "{name} {what}: differs from the damaged file by {most}"
                    ));
                }
            }
        }
        assert!(bad.is_empty(), "{bad:#?}");
    }

    /// Silence for damaged data ends at `MAX_HOLE_MS`: a longer run of broken packets is given
    /// as silence up to the limit, a longer gap between packets gives none.
    #[test]
    fn silence_for_damaged_data_has_a_limit() {
        let Some(p) = noise("16", 44100, 1, "", &AAC, "limit.m4a") else {
            return;
        };
        let mut bytes = std::fs::read(&p).unwrap();
        // The sample data, which ffmpeg writes before the sample table.
        let mdat = bytes.windows(4).position(|w| w == b"mdat").unwrap() + 4;
        let moov = bytes.windows(4).rposition(|w| w == b"moov").unwrap() - 4;
        let tenth = (moov - mdat) / 10;
        // About 8 s of the 16.
        bytes[mdat + tenth * 2..mdat + tenth * 7].fill(0);
        let damaged = p.with_file_name("limit-bad.m4a");
        std::fs::write(&damaged, bytes).unwrap();
        let (got, rate) = decoded(&damaged);
        let silent = longest_silence(&got);
        assert!(silent > 0 && silent <= rate as usize * 5, "{silent}");

        for (args, name) in [
            (["-c:a", "flac"], "limit.flac"),
            (["-c:a", "libvorbis"], "limit.ogg"),
        ] {
            let Some((p, damaged)) = damaged_noise("16", 44100, &args, name, |size| size * 2 / 5)
            else {
                return;
            };
            let (want, _) = decoded(&p);
            let (got, rate) = decoded(&damaged);
            let lost = (want.len() - got.len()) / 2;
            assert!(lost > rate as usize * 5, "{name}: a hole of {lost} frames");
            assert_eq!(longest_silence(&got), 0, "{name}");
        }
    }

    /// The sample rate comes from the file unchecked: the silence of 5 s stays bounded.
    #[test]
    fn the_silence_of_a_crafted_sample_rate_is_bounded() {
        assert_eq!(hole_frames(44_100), 220_500);
        assert_eq!(hole_frames(u32::MAX), 768_000 * 5);
    }

    /// An edit that ends early stops there; further calls read nothing.
    #[test]
    fn calls_at_the_end_of_an_edit_read_nothing_more() {
        let Some(p) = noise("30", 44100, 1, "", &AAC, "edit-end.m4a") else {
            return;
        };
        let edited = with_segment(&p, "edit-end-edited.m4a", 1024, 4410);
        let (source, read) = fixtures::CountingSource::new(std::fs::read(&edited).unwrap());
        let mut d = Decoder::open_source(&edited, Box::new(source)).unwrap();
        let mut out = Vec::new();
        while d.next_frames(&mut out).unwrap() {}
        let (bytes, packets) = (read.load(Ordering::Relaxed), d.packets);
        for _ in 0..20 {
            assert!(!d.next_frames(&mut out).unwrap());
        }
        assert_eq!(read.load(Ordering::Relaxed) - bytes, 0);
        assert_eq!(d.packets, packets, "packets read at the end");
        assert_eq!(out.len(), 4410 * 2);
        d.seek(Duration::ZERO).unwrap();
        let mut again = Vec::new();
        while d.next_frames(&mut again).unwrap() {}
        assert_eq!(again.len(), 4410 * 2);
    }

    /// A seek that opens the file anew keeps the length of the last decoded packet.
    #[test]
    fn a_seek_that_opens_the_file_anew_keeps_the_last_packet_length() {
        for name in ["last.mka", "last.m4a"] {
            let Some(p) = noise("3", 44100, 1, "", &AAC, name) else {
                return;
            };
            let mut d = Decoder::open(&p).unwrap();
            while d.next_frames(&mut Vec::new()).unwrap() {}
            let last = d.last_decoded;
            assert!(last.is_some(), "{name}");
            d.seek(Duration::from_secs(1)).unwrap();
            assert_eq!(d.last_decoded, last, "{name}");
        }
    }

    /// A seek that fails after it has moved the reader forgets what belonged to the old place.
    #[test]
    fn a_failed_seek_in_the_present_reader_forgets_the_old_place() {
        let Some((_, damaged)) = damaged_noise("6", 44100, &["-c:a", "flac"], "fail.flac", |_| 16)
        else {
            return;
        };
        let mut d = Decoder::open(&damaged).unwrap();
        play_to_silence(&mut d);
        assert!(d.head.is_some() && d.silent_frames > 0);
        assert!(d.seek(Duration::from_secs(1000)).is_err());
        assert!(d.head.is_none() && d.due.is_none() && d.silent_frames == 0);
    }

    /// A seek to before the damage gives the same frames as a straight damaged decode.
    #[test]
    fn a_seek_before_damage_keeps_its_place() {
        let formats: [(&str, u32, &[&str], &str, f32); 7] = [
            ("aac", 44100, &AAC, "seek.m4a", 0.0),
            ("aac", 44100, &AAC, "seek.aac", 0.0),
            ("aac", 44100, &AAC, "seek.mka", 0.0),
            ("flac", 44100, &["-c:a", "flac"], "seek.flac", 0.0),
            ("vorbis", 44100, &["-c:a", "libvorbis"], "seek.ogg", 0.0),
            ("opus", 48000, &["-c:a", "libopus"], "seek.opus", OPUS),
            ("flac", 44100, &["-c:a", "flac"], "seek.oga", 0.0),
        ];
        let mut bad = Vec::new();
        for (label, rate, args, name, tolerance) in formats {
            let Some(p) = noise("6", rate, 1, "", args, name) else {
                return;
            };
            let bytes = std::fs::read(&p).unwrap();
            let damaged = zeroed(&p, &format!("bad-{name}"), bytes.len() / 2, 16);
            let (intact, _) = decoded(&p);
            let (straight_bad, bad_rate) = decoded(&damaged);
            let first = intact
                .iter()
                .zip(&straight_bad)
                .position(|(a, b)| a != b)
                .expect("the damage changed nothing")
                / 2;
            let target = Duration::from_secs_f64(
                (first.saturating_sub(rate as usize / 2)) as f64 / f64::from(rate),
            );
            let mut d = Decoder::open(&damaged).unwrap();
            // A packet from the start leaves `due` behind the seek target.
            let mut one = Vec::new();
            d.next_frames(&mut one).unwrap();
            let reached = d.seek(target).unwrap();
            let mut after = Vec::new();
            while d.next_frames(&mut after).unwrap() {}
            if bad_rate != rate {
                bad.push(format!("{label}/{name}: damaged rate {bad_rate}"));
            }
            let silent = longest_silence(&after);
            if silent > rate as usize * 5 {
                bad.push(format!(
                    "{label}/{name}: {} frames of silence in a row",
                    silent
                ));
            }
            let diff = last_second_diff(&after, &intact, rate);
            if diff > tolerance {
                bad.push(format!("{label}/{name}: last second differs by {diff}"));
            }
            let at = (reached.as_secs_f64() * f64::from(rate)).round() as usize;
            let lead = (rate as usize)
                .min(after.len() / 2)
                .min((straight_bad.len() / 2).saturating_sub(at));
            let head_off = (0..lead)
                .map(|i| {
                    (after[i * 2] - straight_bad[(at + i) * 2])
                        .abs()
                        .max((after[i * 2 + 1] - straight_bad[(at + i) * 2 + 1]).abs())
                })
                .fold(0.0f32, f32::max);
            let drops = ["ogg", "opus", "flac", "oga"]
                .iter()
                .any(|e| name.ends_with(e));
            if drops && head_off > tolerance {
                bad.push(format!(
                    "{label}/{name}: frames after the seek differ by {head_off}"
                ));
            }
            for p in [p, damaged] {
                let _ = std::fs::remove_file(p);
            }
        }
        assert!(bad.is_empty(), "{bad:#?}");
    }

    /// A damaged packet or dropped page becomes silence of its own length, so the frames behind
    /// it keep their place. Only the count and the last second are compared: in Ogg the first
    /// page behind a lost one still comes one page early, as symphonia's reader (0.6.1) times
    /// it, and this test does not see that.
    #[test]
    fn damaged_place_becomes_silence_of_its_length() {
        let formats: [(&str, u32, &[&str], &str, f32); 7] = [
            ("aac", 44100, &AAC, "dmg.m4a", 0.0),
            ("aac", 44100, &AAC, "dmg.aac", 0.0),
            ("aac", 44100, &AAC, "dmg.mka", 0.0),
            ("flac", 44100, &["-c:a", "flac"], "dmg.flac", 0.0),
            ("vorbis", 44100, &["-c:a", "libvorbis"], "dmg.ogg", 0.0),
            ("opus", 48000, &["-c:a", "libopus"], "dmg.opus", OPUS),
            ("flac", 44100, &["-c:a", "flac"], "dmg.oga", 0.0),
        ];
        let mut bad = Vec::new();
        for (label, rate, args, name, tolerance) in formats {
            let Some(p) = noise("6", rate, 1, "", args, name) else {
                return;
            };
            let bytes = std::fs::read(&p).unwrap();
            let damaged = zeroed(&p, &format!("bad-{name}"), bytes.len() / 2, 16);
            let (want, want_rate) = decoded(&p);
            let (got, got_rate) = decoded(&damaged);
            if want_rate != rate || got_rate != rate {
                bad.push(format!("{label}/{name}: rates {want_rate} and {got_rate}"));
            }
            if want == got {
                bad.push(format!(
                    "{label}/{name}: the damage changed nothing; move it"
                ));
            }
            if got.len() != want.len() {
                bad.push(format!(
                    "{label}/{name}: {} damaged frames against {}",
                    got.len() / 2,
                    want.len() / 2
                ));
            } else {
                let diff = last_second_diff(&got, &want, rate);
                if diff > tolerance {
                    bad.push(format!("{label}/{name}: last second differs by {diff}"));
                }
            }
            for p in [p, damaged] {
                let _ = std::fs::remove_file(p);
            }
        }

        // An edit that ends inside the broken packet trims the silence like sound.
        let Some(p) = noise("6", 44100, 1, "", &AAC, "edit-dmg.m4a") else {
            return;
        };
        let bytes = std::fs::read(&p).unwrap();
        let damaged = zeroed(&p, "edit-dmg-bad.m4a", bytes.len() / 2, 16);
        let (want, _) = decoded(&p);
        let (damaged_all, _) = decoded(&damaged);
        let first = want
            .iter()
            .zip(&damaged_all)
            .position(|(a, b)| a != b)
            .expect("the damage changed nothing")
            / 2;
        let len = (first + 512) as u32;
        let edited_intact = with_segment(&p, "edit-dmg-intact.m4a", 1024, len);
        let edited_bad = with_segment(&damaged, "edit-dmg-edited.m4a", 1024, len);
        let (intact_edit, _) = decoded(&edited_intact);
        let (bad_edit, _) = decoded(&edited_bad);
        if bad_edit.len() / 2 != len as usize || intact_edit.len() / 2 != len as usize {
            bad.push(format!(
                "edited: {} damaged and {} intact frames, wanted {len}",
                bad_edit.len() / 2,
                intact_edit.len() / 2
            ));
        } else {
            if bad_edit[..first * 2] != intact_edit[..first * 2] {
                bad.push("edited: frames before the break differ".into());
            }
            if !bad_edit[first * 2..].iter().all(|&s| s == 0.0) {
                bad.push("edited: silence is not trimmed at the edit end".into());
            }
            if bad_edit != damaged_all[..len as usize * 2] {
                bad.push("edited: frames differ from the straight decode".into());
            }
        }
        for p in [p, damaged, edited_intact, edited_bad] {
            let _ = std::fs::remove_file(p);
        }
        assert!(bad.is_empty(), "{bad:#?}");
    }

    /// A video file can start its audio after 0: the pre-skip still goes from its first packet.
    #[test]
    fn mkv_opus_that_starts_late_drops_its_pre_skip() {
        let late = ["-c:a", "libopus", "-output_ts_offset", "0.1"];
        let on_time = noise("1", 48000, 1, "", &LIBOPUS, "on-time.mkv");
        let late = noise("1", 48000, 1, "", &late, "late.mkv");
        let (Some(on_time), Some(late)) = (on_time, late) else {
            return;
        };
        assert!(straight(&late).0 == straight(&on_time).0);
    }

    /// FNV-1a, 64 bit, over the bits of each sample.
    fn sample_hash(samples: &[f32]) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        for sample in samples {
            for b in sample.to_bits().to_le_bytes() {
                h ^= u64::from(b);
                h = h.wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
        h
    }

    /// The numbers the key check compares: length in ns, frames of a straight decode, and for
    /// seeks to 1234, 0, 3001, 2500 and 3900 ms in one decoder the position returned and the
    /// frames left. With `hash`, an FNV-1a hash of the sample bits follows each frame count.
    fn line(path: &Path, hash: bool) -> String {
        let mut d = Decoder::open(path).unwrap();
        let length = d
            .info
            .duration
            .map_or_else(|| "none".to_string(), |d| d.as_nanos().to_string());
        let mut out = format!("length {length}");
        let part = |d: &mut Decoder| {
            let mut samples = Vec::new();
            while d.next_frames(&mut samples).unwrap() {}
            let frames = samples.len() / 2;
            if hash {
                format!("frames {frames} hash {:016x}", sample_hash(&samples))
            } else {
                format!("frames {frames}")
            }
        };
        out.push_str(" straight ");
        out.push_str(&part(&mut d));
        for ms in [1234u64, 0, 3001, 2500, 3900] {
            let at = d.seek(Duration::from_millis(ms)).unwrap();
            out.push_str(&format!(" seek {ms} at {} ", at.as_nanos()));
            out.push_str(&part(&mut d));
        }
        out
    }

    /// 6 s of mono samples at 44100 Hz: `i16 / 32768` from the generator of `check_seeks`.
    fn lossless_wav(dir: &Path, name: &str) -> PathBuf {
        let mut x = 99u64;
        let mut samples = Vec::with_capacity(44100 * 6);
        for _ in 0..44100 * 6 {
            x = x
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            samples.push(f32::from((x >> 48) as i16) / 32768.0);
        }
        let p = dir.join(name);
        fixtures::write_float_wav(&p, 44100, &samples);
        p
    }

    /// Encodes the lossless WAV with ffmpeg; `None` only when ffmpeg is missing.
    fn lossless_fixture(
        wav: &Path,
        codec: Option<&str>,
        sample_fmt: &str,
        name: &str,
    ) -> Option<PathBuf> {
        let wav = wav.to_str().unwrap();
        let mut args = vec!["-i", wav];
        if let Some(codec) = codec {
            args.extend(["-c:a", codec]);
        }
        args.extend(["-sample_fmt", sample_fmt]);
        fixtures::ffmpeg_fixture(&args, name)
    }

    /// Two Vorbis links of 4 s, at 44100 and 32000 Hz, as `check_chain` makes them.
    fn vorbis_chain() -> Option<PathBuf> {
        let parts = [0u32, 1].map(|i| {
            noise(
                "4",
                [44100, 32000][i as usize],
                7 + i * 2,
                "",
                &["-c:a", "libvorbis"],
                &format!("chain-{i}.ogg"),
            )
        });
        let [Some(a), Some(b)] = parts else {
            return None;
        };
        let bytes = [std::fs::read(&a).unwrap(), std::fs::read(b).unwrap()].concat();
        std::fs::write(&a, bytes).unwrap();
        Some(a)
    }

    /// Every format of the key check: the numbers and samples of ordinary files as in 0.9.1.
    #[test]
    fn key_check_ordinary_files_as_in_0_9_1() {
        enum Made {
            Noise(u32, &'static [&'static str]),
            Lossless(Option<&'static str>, &'static str),
            Chain,
        }
        const PCM: &str = "length 6000000000 straight frames 264600 hash 046ec604326aa931 \
            seek 1234 at 1233990929 frames 210181 hash 1cbb7e62bf1a9e51 \
            seek 0 at 0 frames 264600 hash 046ec604326aa931 \
            seek 3001 at 3000997732 frames 132256 hash 2581bc785cd47a85 \
            seek 2500 at 2500000000 frames 154350 hash da05948d17084b35 \
            seek 3900 at 3900000000 frames 92610 hash 5e8014a2a8a1f099";
        // MP3, AAC in mp4 and Vorbis give the same line. 0.9.1 could not seek in the Vorbis file
        // with offset 100, so that file expects the line of the ordinary Vorbis file.
        const SIX_SECONDS: &str = "length 6000000000 straight frames 264600 \
            seek 1234 at 1233990929 frames 210181 \
            seek 0 at 0 frames 264600 \
            seek 3001 at 3000997732 frames 132256 \
            seek 2500 at 2500000000 frames 154350 \
            seek 3900 at 3900000000 frames 92610";
        let table: &[(&str, Made, &str)] = &[
            ("wav.wav", Made::Lossless(None, "s16"), PCM),
            ("aiff.aiff", Made::Lossless(None, "s16"), PCM),
            ("flac.flac", Made::Lossless(Some("flac"), "s16"), PCM),
            ("alac.m4a", Made::Lossless(Some("alac"), "s16p"), PCM),
            ("flac.oga", Made::Lossless(Some("flac"), "s16"), PCM),
            (
                "mka-flac.mka",
                Made::Lossless(Some("flac"), "s16"),
                "length 6000000000 straight frames 264600 hash 046ec604326aa931 \
                 seek 1234 at 1234000000 frames 210161 hash 1423cc71b6bc5511 \
                 seek 0 at 0 frames 264600 hash 046ec604326aa931 \
                 seek 3001 at 3001000000 frames 132249 hash ecb6807cbf3560f9 \
                 seek 2500 at 2500000000 frames 154008 hash 965f7e78cf8f3321 \
                 seek 3900 at 3900000000 frames 92568 hash 047cd356728ee495",
            ),
            (
                "mp3.mp3",
                Made::Noise(44100, &["-b:a", "192k"]),
                SIX_SECONDS,
            ),
            (
                "mp2.mp2",
                Made::Noise(44100, &["-c:a", "mp2"]),
                "length 6008163265 straight frames 264960 \
                 seek 1234 at 1233990929 frames 210541 \
                 seek 0 at 0 frames 264960 \
                 seek 3001 at 3000997732 frames 132616 \
                 seek 2500 at 2500000000 frames 154710 \
                 seek 3900 at 3900000000 frames 92970",
            ),
            (
                "aac.aac",
                Made::Noise(44100, &AAC),
                "length 6013968253 straight frames 266240 \
                 seek 1234 at 1233990929 frames 211821 \
                 seek 0 at 0 frames 266240 \
                 seek 3001 at 3000997732 frames 133896 \
                 seek 2500 at 2500000000 frames 155990 \
                 seek 3900 at 3900000000 frames 94250",
            ),
            ("aac.m4a", Made::Noise(44100, &AAC), SIX_SECONDS),
            (
                "vorbis.ogg",
                Made::Noise(44100, &["-c:a", "libvorbis"]),
                SIX_SECONDS,
            ),
            (
                "vorbis-offset.ogg",
                Made::Noise(44100, &["-c:a", "libvorbis", "-output_ts_offset", "100"]),
                SIX_SECONDS,
            ),
            // The length of Opus in Ogg is the 0.9.1 value, 6006500000 ns, with the pre-skip of
            // 312 samples at 48000 Hz taken off.
            (
                "opus.opus",
                Made::Noise(48000, &LIBOPUS),
                "length 6000000000 straight frames 288000 \
                 seek 1234 at 1234000000 frames 228768 \
                 seek 0 at 0 frames 288000 \
                 seek 3001 at 3001000000 frames 143952 \
                 seek 2500 at 2500000000 frames 168000 \
                 seek 3900 at 3900000000 frames 100800",
            ),
            (
                "webm.webm",
                Made::Noise(48000, &LIBOPUS),
                "length 6008000000 straight frames 288648 \
                 seek 1234 at 1234000000 frames 229416 \
                 seek 0 at 0 frames 288648 \
                 seek 3001 at 3001000000 frames 144600 \
                 seek 2500 at 2500000000 frames 168648 \
                 seek 3900 at 3900000000 frames 101448",
            ),
            (
                "opus.mp4",
                Made::Noise(48000, &LIBOPUS),
                "length 6000000000 straight frames 288000 \
                 seek 1234 at 1234000000 frames 228768 \
                 seek 0 at 0 frames 288000 \
                 seek 3001 at 3001000000 frames 143952 \
                 seek 2500 at 2500000000 frames 168000 \
                 seek 3900 at 3900000000 frames 100800",
            ),
            (
                "mka-vorbis.mka",
                Made::Noise(44100, &["-c:a", "libvorbis"]),
                "length 6003000000 straight frames 264704 \
                 seek 1234 at 1234000000 frames 210311 \
                 seek 0 at 0 frames 264704 \
                 seek 3001 at 3001000000 frames 132399 \
                 seek 2500 at 2500000000 frames 154486 \
                 seek 3900 at 3900000000 frames 92771",
            ),
            (
                "mka-mp3.mka",
                Made::Noise(44100, &["-c:a", "libmp3lame"]),
                "length 6025000000 straight frames 266112 \
                 seek 1234 at 1234000000 frames 210595 \
                 seek 0 at 0 frames 265009 \
                 seek 3001 at 3001000000 frames 132662 \
                 seek 2500 at 2500000000 frames 154770 \
                 seek 3900 at 3900000000 frames 93003",
            ),
            (
                "mka-aac.mka",
                Made::Noise(44100, &AAC),
                "length 6023000000 straight frames 266240 \
                 seek 1234 at 1234000000 frames 210812 \
                 seek 0 at 0 frames 265226 \
                 seek 3001 at 3001000000 frames 132855 \
                 seek 2500 at 2500000000 frames 154986 \
                 seek 3900 at 3900000000 frames 93238",
            ),
            (
                "chained-vorbis.ogg",
                Made::Chain,
                "length 8000000000 straight frames 304400 \
                 seek 1234 at 1233990929 frames 249981 \
                 seek 0 at 0 frames 304400 \
                 seek 3001 at 3000997732 frames 172056 \
                 seek 2500 at 2500000000 frames 194150 \
                 seek 3900 at 3900000000 frames 132410",
            ),
        ];
        let dir = crate::config::test_dir("key-check-ordinary-files");
        let wav = lossless_wav(&dir, "source.wav");
        let mut bad = Vec::new();
        for &(name, ref made, want) in table {
            let (path, hash) = match made {
                Made::Noise(rate, args) => {
                    let Some(p) = noise("6", *rate, 1, "", args, name) else {
                        return;
                    };
                    (p, false)
                }
                Made::Lossless(codec, sample_fmt) => {
                    let Some(p) = lossless_fixture(&wav, *codec, sample_fmt, name) else {
                        return;
                    };
                    (p, true)
                }
                Made::Chain => {
                    let Some(p) = vorbis_chain() else {
                        return;
                    };
                    (p, false)
                }
            };
            let got = line(&path, hash);
            if got != want {
                bad.push(format!("{name}\n  want {want}\n  got  {got}"));
            }
        }
        assert!(
            bad.is_empty(),
            "ordinary files differ from 0.9.1:\n{}",
            bad.join("\n")
        );
    }
}
