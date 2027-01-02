//! Reads tags and audio properties with lofty.

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

use lofty::config::{ParseOptions, ParsingMode};
use lofty::file::FileType;
use lofty::prelude::*;
use lofty::probe::Probe;
use lofty::tag::{Tag, TagType};
use symphonia::core::codecs::CodecParameters;
use symphonia::core::codecs::video::well_known::CODEC_ID_MJPEG;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, Track as SymTrack, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::{MetadataOptions, RawValue};

use super::formats::{self, Container};
use super::{Meta, ReplayGain, Track};

/// A file that folders, the library scan and its watcher pick up.
pub fn is_audio(path: &Path) -> bool {
    formats::of(path).is_some_and(|f| f.scanned)
}

/// `(mtime, size)`; `None` when the file cannot be stat'ed.
pub fn file_stamp(path: &Path) -> Option<(i64, i64)> {
    let m = std::fs::metadata(path).ok()?;
    let mtime = m
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    Some((mtime, m.len() as i64))
}

fn clean(s: Option<std::borrow::Cow<'_, str>>, legacy: bool) -> Option<String> {
    s.map(|v| {
        if legacy {
            fix_cp1251(v.trim())
        } else {
            v.trim().to_string()
        }
    })
    .filter(|v| !v.is_empty() && !is_lost(v))
}

/// Tags written through a lossy codepage come out as "???????"; nothing can be
/// recovered, so treat them as missing and let the file name show instead.
/// A lone "?" is a real title (XXXTentacion's album), so it takes two.
fn is_lost(s: &str) -> bool {
    s.matches('?').count() >= 2 && !s.chars().any(char::is_alphanumeric)
}

/// Old Russian rips store CP1251 bytes in tags declared as Latin-1, which decode
/// to strings like "ËÅÌÏÉÀÄÀ". Re-decode when the text is only Latin-1, at least 3
/// characters fall in the CP1251 Cyrillic range (0xC0..=0xFF) and they make up at
/// least half of the letters, and no word mixes ASCII letters with them. Short real
/// Latin-1 like "Café" or "Ça été" stays.
pub fn fix_cp1251(s: &str) -> String {
    if s.chars().any(|c| c as u32 > 0xFF) {
        return s.to_string();
    }
    let letters = s.chars().filter(|c| c.is_alphabetic()).count();
    let high = s
        .chars()
        .filter(|&c| (0xC0..=0xFF).contains(&(c as u32)))
        .count();
    if high < 3 || high * 2 < letters {
        return s.to_string();
    }
    // Latin-1 text puts accents inside Latin words; mojibake words have no ASCII letters.
    let mixed = s
        .split(|c: char| c.is_whitespace() || c.is_ascii_punctuation())
        .any(|w| {
            w.chars().any(|c| c.is_ascii_alphabetic())
                && w.chars().any(|c| (0xC0..=0xFF).contains(&(c as u32)))
        });
    if mixed {
        return s.to_string();
    }
    s.chars().map(|c| cp1251_char(c as u8)).collect()
}

/// Decodes raw CP1251 bytes (ASCII passes through).
pub fn decode_cp1251(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| cp1251_char(b)).collect()
}

/// Windows-1251 bytes `0x80..=0xBF` (0x98 is unassigned and stays U+0098).
const CP1251_HIGH: [char; 64] = [
    'Ђ', 'Ѓ', '‚', 'ѓ', '„', '…', '†', '‡', '€', '‰', 'Љ', '‹', 'Њ', 'Ќ', 'Ћ', 'Џ', //
    'ђ', '‘', '’', '“', '”', '•', '–', '—', '\u{98}', '™', 'љ', '›', 'њ', 'ќ', 'ћ', 'џ', //
    '\u{A0}', 'Ў', 'ў', 'Ј', '¤', 'Ґ', '¦', '§', 'Ё', '©', 'Є', '«', '¬', '\u{AD}', '®',
    'Ї', //
    '°', '±', 'І', 'і', 'ґ', 'µ', '¶', '·', 'ё', '№', 'є', '»', 'ј', 'Ѕ', 'ѕ', 'ї',
];

fn cp1251_char(b: u8) -> char {
    match b {
        0x80..=0xBF => CP1251_HIGH[usize::from(b - 0x80)],
        0xC0..=0xFF => char::from_u32(0x0410 + (b as u32 - 0xC0)).unwrap_or(char::from(b)),
        _ => char::from(b),
    }
}

/// Parses a ReplayGain value such as `-6.54 dB`, `+3.20 dB` or `0.988553`.
fn parse_rg(s: &str) -> Option<f32> {
    let s = s.trim();
    let n = s.len();
    let s = if n >= 2 && s.is_char_boundary(n - 2) && s[n - 2..].eq_ignore_ascii_case("db") {
        &s[..n - 2]
    } else {
        s
    };
    s.trim()
        .replace(',', ".")
        .parse::<f32>()
        .ok()
        .filter(|v| v.is_finite())
}

/// Beyond any real ReplayGain value (ID3 RVA2 tops out near +-64 dB); larger gains are dropped.
const MAX_TAG_GAIN_DB: f32 = 64.0;

/// Drops a gain beyond `MAX_TAG_GAIN_DB`; applied to tags read from disk and to stored rows.
pub(crate) fn limit_gain(g: Option<f32>) -> Option<f32> {
    g.filter(|g| g.abs() <= MAX_TAG_GAIN_DB)
}

fn replay_gain(tag: &Tag) -> ReplayGain {
    let get = |k: ItemKey| tag.get_string(k).and_then(parse_rg);
    let gain = |k: ItemKey| limit_gain(get(k));
    ReplayGain {
        track_gain_db: gain(ItemKey::ReplayGainTrackGain),
        track_peak: get(ItemKey::ReplayGainTrackPeak).filter(|p| *p >= 0.0),
        album_gain_db: gain(ItemKey::ReplayGainAlbumGain),
        album_peak: get(ItemKey::ReplayGainAlbumPeak).filter(|p| *p >= 0.0),
    }
}

fn apply_tag(t: &mut Track, tag: &Tag) {
    let legacy = matches!(tag.tag_type(), TagType::Id3v1 | TagType::Id3v2);
    t.title = clean(tag.title(), legacy);
    t.artist = clean(tag.artist(), legacy);
    t.album = clean(tag.album(), legacy);
    t.genre = clean(tag.genre(), legacy);
    t.track_no = tag.track();
    t.disc_no = tag.disk();
    t.year = tag.date().map(|d| d.year as u32).filter(|&y| y > 0);
    t.album_artist = clean(
        tag.get_string(ItemKey::AlbumArtist)
            .map(std::borrow::Cow::Borrowed),
        legacy,
    );
    t.replay_gain = replay_gain(tag);
}

/// Relaxed: skip malformed frames (e.g. a bogus TDRC date) instead of failing the file.
pub(super) fn parse_opts() -> ParseOptions {
    ParseOptions::new()
        .parsing_mode(ParsingMode::Relaxed)
        .read_cover_art(false)
        .max_junk_bytes(64 * 1024)
}

/// lofty's probe of `file` for a file whose content will be `name`'s, typed by the extension of
/// `name`. Ogg holds several codecs under one extension, so there the content is asked too.
pub(super) fn probe_as(
    file: &Path,
    name: &Path,
    opts: ParseOptions,
) -> Result<Probe<BufReader<File>>, lofty::error::FileParseError> {
    let probe = Probe::open(file)?.options(opts);
    let ogg = formats::of(name).is_some_and(|f| f.container == Container::Ogg);
    let kind = ogg
        .then(|| known_start(file))
        .flatten()
        .or_else(|| FileType::from_path(name));
    Ok(match kind {
        Some(kind) => probe.set_file_type(kind),
        None => probe,
    })
}

/// The type the first bytes of `file` name. Not `Probe::guess_file_type`: for a start it does not
/// know, as FLAC in Ogg, it searches on for an MPEG or AAC frame and finds one in the sound.
fn known_start(file: &Path) -> Option<FileType> {
    let mut start = Vec::new();
    File::open(file)
        .ok()?
        .take(36)
        .read_to_end(&mut start)
        .ok()?;
    FileType::from_buffer(&start)
}

/// Reads metadata; on failure returns a track with only path and file stamp,
/// so the title falls back to the file stem.
pub fn read(path: &Path) -> Track {
    read_as(path, path)
}

/// `read` for a file whose content will be `name`'s: the rules that go by the extension follow
/// `name`, which is also the path of the track; bytes and stamp come from `file`.
pub(super) fn read_as(file: &Path, name: &Path) -> Track {
    let (meta, size) = match file_stamp(file) {
        Some((mtime, size)) => (Meta::Read { mtime }, size),
        None => (Meta::Missing, 0),
    };
    let mut t = Track {
        path: name.to_path_buf(),
        meta,
        size,
        ..Default::default()
    };
    let container = formats::of(name).map(|f| f.container);
    let tagged = match probe_as(file, name, parse_opts()).and_then(Probe::read) {
        Ok(f) => f,
        Err(e) => {
            tracing::debug!("tags {}: {e}", file.display());
            // What lofty cannot read.
            match container {
                // The container still gives the length and the title.
                Some(Container::Matroska) => {
                    if let Some(mut reader) = open_format(file, name) {
                        apply_matroska(&mut t, reader.as_mut());
                    }
                    t.title = clean(
                        super::matroska::title(file).map(std::borrow::Cow::Owned),
                        false,
                    );
                }
                // FLAC: the granules still give the length.
                Some(Container::Ogg) => t.duration_ms = ogg_ms(file, name),
                Some(Container::Lofty) | None => {}
            }
            return t;
        }
    };
    let props = tagged.properties();
    let dur = props.duration();
    if !dur.is_zero() {
        t.duration_ms = Some(dur.as_millis() as u64);
    }
    // lofty divides the last link's granule by the first link's rate, so for a chained Ogg
    // the result is neither link's length: sum the links instead.
    if container == Some(Container::Ogg)
        && let Some(ms) = ogg_ms(file, name)
    {
        t.duration_ms = Some(ms);
    }
    // lofty's bitrate of an mp4 counts the picture too: ask for the audio track's own.
    let audio = (tagged.file_type() == FileType::Mp4)
        .then(|| crate::audio::decoder::mp4_audio_kbps(file))
        .flatten();
    t.bitrate = audio
        .or_else(|| props.audio_bitrate())
        .or_else(|| props.overall_bitrate());
    t.sample_rate = props.sample_rate();
    t.channels = props.channels();
    if let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) {
        apply_tag(&mut t, tag);
    }
    // mp3gain writes APEv2 next to ID3v2: take the gain from any tag that carries it.
    if t.replay_gain == ReplayGain::default() {
        t.replay_gain = pick_replay_gain(tagged.primary_tag(), tagged.tags());
    }
    t
}

/// The length of an Ogg file in ms: the sum of the links of a chain, else its granule range.
fn ogg_ms(file: &Path, name: &Path) -> Option<u64> {
    let len = crate::audio::decoder::scan_chain_path(file)
        .map(|links| crate::audio::decoder::chain_duration(&links))
        .or_else(|| crate::audio::decoder::ogg_length(open_format(file, name)?.as_ref()))?;
    Some(u64::try_from(len.as_millis()).unwrap_or(u64::MAX))
}

/// ReplayGain of the primary tag if it has any, else of the first other tag that does.
fn pick_replay_gain(primary: Option<&Tag>, all: &[Tag]) -> ReplayGain {
    primary
        .into_iter()
        .chain(all)
        .map(replay_gain)
        .find(|rg| *rg != ReplayGain::default())
        .unwrap_or_default()
}

/// Trimmed single-line value that starts with `http://` or `https://`.
fn is_url(s: &str) -> Option<String> {
    let s = s.trim();
    if s.is_empty() || s.contains(['\n', '\r']) {
        return None;
    }
    let low = s.get(..8).unwrap_or(s).to_ascii_lowercase();
    (low.starts_with("http://") || low.starts_with("https://")).then(|| s.to_string())
}

/// First URL among `PodcastUrl` (MP4 `purl`, ID3 `WFED`), `Comment`, then `Description`.
/// lofty 0.25 has no unknown-key item, so a Vorbis `PURL` comment is dropped; ffmpeg writes
/// the `comment` metadata of Ogg files as `DESCRIPTION`, which is the field that carries it.
fn url_from_tag(tag: &Tag) -> Option<String> {
    tag.get_strings(ItemKey::PodcastUrl)
        .find_map(is_url)
        .or_else(|| tag.get_strings(ItemKey::Comment).find_map(is_url))
        .or_else(|| tag.get_strings(ItemKey::Description).find_map(is_url))
}

/// Page URL a downloader (yt-dlp) wrote into the tags, if any. `.webm` has none (lofty
/// cannot read Matroska tags).
pub fn source_url(path: &Path) -> Option<String> {
    let tagged = match probe_as(path, path, parse_opts()).and_then(Probe::read) {
        Ok(f) => f,
        Err(e) => {
            tracing::debug!("source_url {}: {e}", path.display());
            return None;
        }
    };
    tagged
        .primary_tag()
        .and_then(url_from_tag)
        .or_else(|| tagged.tags().iter().find_map(url_from_tag))
        .or_else(|| {
            (tagged.file_type() == lofty::file::FileType::Mpeg)
                .then(|| id3_user_url(path))
                .flatten()
        })
}

/// ffmpeg writes `purl` and `comment` into MP3 as `TXXX` frames, which lofty keeps out of
/// its generic `Tag`: read them from the ID3v2 tag itself, `purl` first.
fn id3_user_url(path: &Path) -> Option<String> {
    use lofty::file::AudioFile;
    use lofty::id3::v2::Frame;
    let mut file = std::fs::File::open(path).ok()?;
    let mpeg = lofty::mpeg::MpegFile::read_from(&mut file, parse_opts()).ok()?;
    let tag = mpeg.id3v2()?;
    ["purl", "comment"].into_iter().find_map(|key| {
        tag.into_iter().find_map(|f| match f {
            Frame::UserText(t) if t.description.eq_ignore_ascii_case(key) => is_url(&t.content),
            _ => None,
        })
    })
}

/// A video stream that is not a cover stored as MJPEG or a single frame.
fn is_real_video(t: &SymTrack) -> bool {
    matches!(&t.codec_params, Some(CodecParameters::Video(p)) if p.codec != CODEC_ID_MJPEG)
        && !t.num_frames.is_some_and(|n| n <= 1)
}

/// True when the file has a real video track. Covers (Ogg/FLAC pictures, MP4 `covr`,
/// Matroska attachments) are not tracks; a cover stored as an MJPEG or one-frame
/// video stream is ignored too. Blocking file I/O.
pub fn has_video(path: &Path) -> bool {
    open_format(path, path).is_some_and(|r| r.tracks().iter().any(is_real_video))
}

/// The container reader of `file`, hinted by the extension of `name`; `None` when it cannot be
/// opened or recognised.
pub(super) fn open_format(file: &Path, name: &Path) -> Option<Box<dyn FormatReader>> {
    let file = std::fs::File::open(file).ok()?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = name.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    symphonia::default::get_probe()
        .probe(
            &hint,
            mss,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .ok()
}

/// Length, sample rate, channel count, artist and album from the open reader of a Matroska file.
fn apply_matroska(t: &mut Track, reader: &mut dyn FormatReader) {
    t.duration_ms = matroska_ms(reader);
    // Of the track the decoder plays.
    let audio = reader
        .default_track(TrackType::Audio)
        .and_then(|track| track.codec_params.as_ref()?.audio());
    t.sample_rate = audio.and_then(|p| p.sample_rate).filter(|&r| r > 0);
    t.channels = audio
        .and_then(|p| u8::try_from(p.channels.as_ref()?.count()).ok())
        .filter(|&c| c > 0);

    let mut log = reader.metadata();
    let mut revisions: Vec<_> = std::iter::from_fn(|| log.pop()).collect();
    revisions.extend(log.current().cloned());
    let of_file = revisions.iter().flat_map(|r| &r.media.tags);
    // The reader names a track's tags by its UID, which it does not give for the tracks
    // themselves: all tracks count, in the order of the UIDs.
    let mut tracks: Vec<_> = revisions.iter().flat_map(|r| &r.per_track).collect();
    tracks.sort_by_key(|t| t.track_id);
    let of_tracks = tracks.iter().flat_map(|t| &t.metadata.tags);
    let tags = of_file
        .map(|tag| (false, tag))
        .chain(of_tracks.map(|tag| (true, tag)));
    // The raw tags: the reader gives no standard tag to `ALBUM@ALBUM`, ffmpeg's album.
    (t.artist, t.album) =
        matroska_names(tags.filter_map(|(from_track, tag)| match &tag.raw.value {
            RawValue::String(value) => Some((from_track, tag.raw.key.as_str(), value.as_str())),
            _ => None,
        }));
}

/// Artist and album among the tags of a Matroska file, each `(from_track, key, value)`. A key is
/// `LEVEL@NAME`, or `NAME` alone. A tag of the file wins over one of a track, then one of the
/// level of a track over any other, then the first.
fn matroska_names<'a>(
    tags: impl IntoIterator<Item = (bool, &'a str, &'a str)>,
) -> (Option<String>, Option<String>) {
    let (mut artist, mut album) = (None, None);
    for (from_track, key, value) in tags {
        let (level, name) = key.split_once('@').unwrap_or(("", key));
        let slot = if name.eq_ignore_ascii_case("ARTIST") {
            &mut artist
        } else if name.eq_ignore_ascii_case("ALBUM") {
            &mut album
        } else {
            continue;
        };
        let Some(value) = clean(Some(value.into()), false) else {
            continue;
        };
        let other_level =
            !(level.eq_ignore_ascii_case("TRACK") || level.eq_ignore_ascii_case("SONG"));
        let rank = (from_track, other_level);
        if slot.as_ref().is_none_or(|(best, _)| rank < *best) {
            *slot = Some((rank, value));
        }
    }
    (artist.map(|(_, v)| v), album.map(|(_, v)| v))
}

/// The length a Matroska container declares, in ms.
fn matroska_ms(reader: &dyn FormatReader) -> Option<u64> {
    let info = reader.media_info();
    let secs = info.time_base?.calc_duration(info.duration?)?.as_secs_f64();
    let dur = crate::audio::decoder::track_duration(Some(secs))?;
    u64::try_from(dur.as_millis()).ok()
}

#[cfg(test)]
mod tests {
    use super::{
        CODEC_ID_MJPEG, CodecParameters, SymTrack, apply_tag, decode_cp1251, fix_cp1251, is_audio,
        is_lost, is_real_video, parse_rg, pick_replay_gain, url_from_tag,
    };
    use super::{FileType, read, read_as};
    use crate::library::formats::FORMATS;
    use crate::library::{Meta, ReplayGain, Track};
    use lofty::prelude::*;
    use lofty::tag::{Tag, TagType};
    use std::path::Path;

    #[test]
    fn a_copy_under_another_name_reads_as_its_original() {
        let Some(original) = crate::audio::decoder::fixtures::ffmpeg_fixture(
            &[
                "-f",
                "lavfi",
                "-i",
                "sine=duration=0.3",
                "-metadata",
                "title=Name",
                "-c:a",
                "libvorbis",
            ],
            "read-as.ogg",
        ) else {
            return;
        };
        let copy = original.with_file_name("read-as.tmp");
        std::fs::copy(&original, &copy).unwrap();
        let mut want = read(&original);
        let mut got = read_as(&copy, &original);
        assert_eq!(want.title.as_deref(), Some("Name"));
        // The copy has a time of its own.
        (want.meta, got.meta) = (Meta::Missing, Meta::Missing);
        assert_eq!(got, want);
    }

    #[test]
    fn read_meta_missing_and_read() {
        let dir = crate::config::test_dir("tags-meta");
        let t = read(&dir.join("nope.mp3"));
        assert_eq!((t.meta, t.size), (Meta::Missing, 0));
        let f = dir.join("junk.mp3");
        std::fs::write(&f, b"not audio").unwrap();
        let t = read(&f);
        assert!(
            matches!(t.meta, Meta::Read { mtime } if mtime > 0),
            "{:?}",
            t.meta
        );
        assert_eq!(t.size, 9);
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn album_artist_of(raw: &str) -> Option<String> {
        let mut tag = Tag::new(TagType::Id3v2);
        tag.insert_text(ItemKey::AlbumArtist, raw.into());
        tag.set_title("Àðèÿ".into());
        let mut t = Track::default();
        apply_tag(&mut t, &tag);
        t.album_artist
    }

    #[test]
    fn parse_rg_handles_db_suffix_sign_comma_and_junk() {
        assert_eq!(parse_rg("-6.54 dB"), Some(-6.54));
        assert_eq!(parse_rg("+3.20 dB"), Some(3.2));
        assert_eq!(parse_rg(" 0.988553 "), Some(0.988553));
        assert_eq!(parse_rg("-6,54 dB"), Some(-6.54));
        assert_eq!(parse_rg("abc"), None);
        assert_eq!(parse_rg(""), None);
        assert_eq!(parse_rg("inf"), None);
    }

    #[test]
    fn replay_gain_keys_are_read() {
        for tt in [TagType::VorbisComments, TagType::Id3v2] {
            let mut tag = Tag::new(tt);
            tag.insert_text(ItemKey::ReplayGainTrackGain, "-6.54 dB".into());
            tag.insert_text(ItemKey::ReplayGainTrackPeak, "0.988553".into());
            tag.insert_text(ItemKey::ReplayGainAlbumGain, "-7.10 dB".into());
            tag.insert_text(ItemKey::ReplayGainAlbumPeak, "1.0".into());
            let mut t = Track::default();
            apply_tag(&mut t, &tag);
            assert_eq!(
                t.replay_gain,
                ReplayGain {
                    track_gain_db: Some(-6.54),
                    track_peak: Some(0.988553),
                    album_gain_db: Some(-7.10),
                    album_peak: Some(1.0),
                }
            );
        }
    }

    #[test]
    fn replay_gain_falls_back_to_secondary_tag_and_primary_wins() {
        let mut id3 = Tag::new(TagType::Id3v2);
        id3.set_title("t".into());
        let mut ape = Tag::new(TagType::Ape);
        ape.insert_text(ItemKey::ReplayGainTrackGain, "-5.00 dB".into());
        let tags = [id3.clone(), ape.clone()];
        let rg = pick_replay_gain(Some(&tags[0]), &tags);
        assert_eq!(rg.track_gain_db, Some(-5.0));

        id3.insert_text(ItemKey::ReplayGainTrackGain, "-9.00 dB".into());
        let tags = [ape, id3];
        let rg = pick_replay_gain(Some(&tags[1]), &tags);
        assert_eq!(rg.track_gain_db, Some(-9.0));

        assert_eq!(pick_replay_gain(None, &[]), ReplayGain::default());
    }

    #[test]
    fn bad_replay_gain_is_none() {
        let mut tag = Tag::new(TagType::VorbisComments);
        tag.insert_text(ItemKey::ReplayGainTrackGain, "loud".into());
        tag.insert_text(ItemKey::ReplayGainTrackPeak, "-0.5".into());
        let mut t = Track::default();
        apply_tag(&mut t, &tag);
        assert_eq!(t.replay_gain, ReplayGain::default());
        let mut t = Track::default();
        apply_tag(&mut t, &Tag::new(TagType::VorbisComments));
        assert_eq!(t.replay_gain, ReplayGain::default());
        let mut tag = Tag::new(TagType::VorbisComments);
        tag.insert_text(ItemKey::ReplayGainTrackGain, "+99 dB".into());
        tag.insert_text(ItemKey::ReplayGainAlbumGain, "-64 dB".into());
        let mut t = Track::default();
        apply_tag(&mut t, &tag);
        assert_eq!(t.replay_gain.track_gain_db, None);
        assert_eq!(t.replay_gain.album_gain_db, Some(-64.0));
    }

    #[test]
    fn album_artist_is_cleaned() {
        assert_eq!(album_artist_of("  Ïðèâåò  ").as_deref(), Some("Привет"));
        assert_eq!(album_artist_of("???????"), None);
        assert_eq!(album_artist_of("   "), None);
    }

    #[test]
    fn is_audio_matches_decodable_set() {
        // Containers and codecs covered by the enabled symphonia features.
        const DECODABLE: &[&str] = &[
            "mp3", "mp2", "mp1", "flac", "ogg", "oga", "m4a", "mp4", "aac", "wav", "aif", "aiff",
            "aifc", "opus", "webm", "mka",
        ];
        for ext in FORMATS.iter().filter(|f| f.scanned).map(|f| f.ext) {
            assert!(DECODABLE.contains(&ext), "{ext} listed but not decodable");
        }
        for ext in ["wv", "ape", "mpc", "txt"] {
            assert!(!is_audio(Path::new(&format!("a.{ext}"))), "{ext}");
        }
        assert!(is_audio(Path::new("a.AIFF")));
        assert!(is_audio(Path::new("a.OPUS")));
    }

    #[test]
    fn opus_tags_read_through_lofty() {
        use crate::audio::decoder::fixtures::ffmpeg_fixture;
        let common = [
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000:duration=1",
            "-ac",
            "2",
            "-c:a",
            "libopus",
            "-b:a",
            "96k",
        ];
        let mut args = common.to_vec();
        args.extend(["-metadata", "title=Khz", "-metadata", "artist=Opus"]);
        let Some(p) = ffmpeg_fixture(&args, "tags.opus") else {
            return;
        };
        let t = super::read(&p);
        let _ = std::fs::remove_file(&p);
        assert_eq!(t.title.as_deref(), Some("Khz"));
        assert_eq!(t.artist.as_deref(), Some("Opus"));
        let ms = t.duration_ms.unwrap();
        assert!((950..=1050).contains(&ms), "{ms}");

        let Some(w) = ffmpeg_fixture(&common, "tags.webm") else {
            return;
        };
        let t = super::read(&w);
        let _ = std::fs::remove_file(&w);
        assert_eq!(t.path, w);
    }

    #[test]
    fn matroska_length_and_title_are_read() {
        use crate::audio::decoder::fixtures::ffmpeg_fixture;
        let inputs = [
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=160x120:rate=25:duration=2",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000:duration=2",
        ];
        let mkv = ["-c:v", "mpeg4", "-c:a", "aac"];
        let titled = ["-metadata", "title=Привет"];
        for (name, codec) in [
            ("len.mkv", &mkv[..]),
            (
                "len-upper.MKV",
                &["-c:v", "mpeg4", "-c:a", "aac", "-f", "matroska"],
            ),
            ("len.webm", &["-vn", "-c:a", "libopus"]),
        ] {
            let mut args = inputs.to_vec();
            args.extend(codec);
            args.extend(titled);
            let Some(p) = ffmpeg_fixture(&args, name) else {
                return;
            };
            let t = super::read(&p);
            let _ = std::fs::remove_file(&p);
            let ms = t.duration_ms.unwrap_or_else(|| panic!("{name}: no length"));
            assert!((1900..=2150).contains(&ms), "{name}: {ms}");
            assert_eq!(t.title.as_deref(), Some("Привет"), "{name}");
        }

        // A live recording declares no length.
        let mut args = inputs.to_vec();
        args.extend(mkv);
        args.extend(["-live", "1"]);
        args.extend(titled);
        let Some(p) = ffmpeg_fixture(&args, "len-live.mkv") else {
            return;
        };
        let t = super::read(&p);
        let _ = std::fs::remove_file(&p);
        assert_eq!(t.duration_ms, None);
        assert_eq!(t.title.as_deref(), Some("Привет"));

        // No title, and one lost to a lossy codepage: the file name shows.
        for (name, title) in [("untitled.mkv", None), ("lost.mkv", Some("title=????"))] {
            let mut args = inputs.to_vec();
            args.extend(mkv);
            if let Some(title) = title {
                args.extend(["-metadata", title]);
            }
            let Some(p) = ffmpeg_fixture(&args, name) else {
                return;
            };
            let t = super::read(&p);
            let _ = std::fs::remove_file(&p);
            assert_eq!(t.title, None, "{name}");
            assert_eq!(t.display_title(), name.strip_suffix(".mkv").unwrap());
        }

        let dir = crate::config::test_dir("tags-matroska");
        let text = dir.join("x.mkv");
        std::fs::write(&text, b"not a video").unwrap();
        let t = super::read(&text);
        assert_eq!(t.duration_ms, None);
        assert_eq!(t.title, None);
        assert!(matches!(t.meta, Meta::Read { .. }), "{:?}", t.meta);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn matroska_names_are_chosen_by_level_and_place() {
        let pick = |tags: &[(bool, &str, &str)]| super::matroska_names(tags.iter().copied());
        let some = |s: &str| Some(s.to_string());
        // The keys of a file with sound only, and of one with video.
        assert_eq!(
            pick(&[(false, "ALBUM@ARTIST", "A"), (false, "ALBUM@ALBUM", "B")]),
            (some("A"), some("B"))
        );
        assert_eq!(
            pick(&[(false, "MOVIE@ARTIST", "A"), (false, "MOVIE@ALBUM", "B")]),
            (some("A"), some("B"))
        );
        assert_eq!(
            pick(&[(false, "album@artist", " A "), (false, "Album", "B")]),
            (some("A"), some("B"))
        );
        // The file wins over the track, in any order.
        let both = [
            (true, "ALBUM@ARTIST", "track"),
            (false, "ALBUM@ARTIST", "file"),
        ];
        assert_eq!(pick(&both).0, some("file"));
        assert_eq!(pick(&[both[1], both[0]]).0, some("file"));
        assert_eq!(pick(&both[..1]).0, some("track"));
        for level in ["TRACK", "SONG", "track"] {
            let key = format!("{level}@ARTIST");
            let two = [
                (false, "ALBUM@ARTIST", "album"),
                (false, key.as_str(), "own"),
            ];
            assert_eq!(pick(&two).0, some("own"), "{level}");
        }
        // Between equals the first wins; an empty or lost value takes no place.
        assert_eq!(
            pick(&[(false, "ARTIST", "one"), (false, "ARTIST", "two")]).0,
            some("one")
        );
        for empty in ["", "  ", "????"] {
            assert_eq!(pick(&[(false, "ALBUM@ARTIST", empty)]).0, None, "{empty:?}");
            let next = [
                (false, "ALBUM@ARTIST", empty),
                (true, "ALBUM@ARTIST", "next"),
            ];
            assert_eq!(pick(&next).0, some("next"), "{empty:?}");
        }
        // Other fields: the album title of mkvtoolnix, sub-tags, the muxer.
        assert_eq!(
            pick(&[
                (false, "ALBUM@TITLE", "t"),
                (false, "ALBUM@ALBUM_ARTIST", "x"),
                (false, "ALBUM@ORIGINAL/ARTIST", "x"),
                (false, "ALBUM@ARTIST/SORT_WITH", "x"),
                (false, "ENCODER", "Lavf"),
            ]),
            (None, None)
        );
    }

    #[test]
    fn matroska_artist_and_album_are_read() {
        use crate::audio::decoder::fixtures::ffmpeg_fixture;
        let inputs = [
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=160x120:rate=25:duration=1",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=48000:duration=1",
        ];
        let webm: &[&str] = &["-vn", "-c:a", "libopus"];
        let mkv: &[&str] = &["-c:v", "mpeg4", "-c:a", "aac"];
        let mka: &[&str] = &["-vn", "-c:a", "flac"];
        let file: &[&str] = &["-metadata", "artist=Кино", "-metadata", "album=Альбом"];
        let track: &[&str] = &[
            "-metadata:s:a",
            "artist=Track",
            "-metadata:s:a",
            "album=Single",
        ];
        let both = [file, track].concat();
        let lost: &[&str] = &["-metadata", "artist=????", "-metadata", "album="];
        // Name, ffmpeg arguments, artist and album.
        type Case<'a> = (&'a str, &'a [&'a str], Option<&'a str>, Option<&'a str>);
        let cases: [Case; 5] = [
            ("file", file, Some("Кино"), Some("Альбом")),
            ("track", track, Some("Track"), Some("Single")),
            ("both", &both, Some("Кино"), Some("Альбом")),
            ("lost", lost, None, None),
            ("none", &[], None, None),
        ];
        let read_one = |name: &str, codec: &[&str], more: &[&str]| {
            let mut args = inputs.to_vec();
            args.extend(codec);
            args.extend(more);
            let p = ffmpeg_fixture(&args, name)?;
            let t = super::read(&p);
            let _ = std::fs::remove_file(&p);
            Some(t)
        };
        for (ext, codec) in [("webm", webm), ("mkv", mkv), ("mka", mka)] {
            for (tags, more, artist, album) in &cases {
                let name = format!("names-{tags}.{ext}");
                let Some(t) = read_one(&name, codec, more) else {
                    return;
                };
                assert_eq!(
                    (t.artist.as_deref(), t.album.as_deref()),
                    (*artist, *album),
                    "{name}"
                );
            }
        }
        let live = [file, &["-live", "1"]].concat();
        let Some(t) = read_one("names-live.mkv", mkv, &live) else {
            return;
        };
        assert_eq!(t.artist.as_deref(), Some("Кино"));
        assert_eq!(t.album.as_deref(), Some("Альбом"));
    }

    #[test]
    fn matroska_rate_and_channels_are_the_sound_tracks() {
        use crate::audio::decoder::fixtures::ffmpeg_fixture;
        let video = [
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=160x120:rate=25:duration=1",
        ];
        let sound = |rate: &str| format!("sine=frequency=440:sample_rate={rate}:duration=1");
        let (high, low) = (sound("48000"), sound("44100"));
        let mut mkv = video.to_vec();
        mkv.extend([
            "-f", "lavfi", "-i", &high, "-ac", "2", "-c:v", "mpeg4", "-c:a", "aac",
        ]);
        mkv.extend(["-metadata", "title=Name"]);
        let webm = ["-f", "lavfi", "-i", &low, "-ac", "1", "-c:a", "libvorbis"];
        let mut silent = video.to_vec();
        silent.extend(["-c:v", "mpeg4"]);
        let (Some(mkv), Some(webm), Some(silent)) = (
            ffmpeg_fixture(&mkv, "rate.mkv"),
            ffmpeg_fixture(&webm, "rate.webm"),
            ffmpeg_fixture(&silent, "rate-silent.mkv"),
        ) else {
            return;
        };
        let values = |p: &Path| {
            let t = super::read(p);
            (t.sample_rate, t.channels)
        };
        assert_eq!(values(&mkv), (Some(48_000), Some(2)));
        assert_eq!(values(&webm), (Some(44_100), Some(1)));
        assert_eq!(values(&silent), (None, None));

        let dir = crate::config::test_dir("tags-matroska-rate");
        // Cut behind the title, ahead of the tracks.
        let whole = std::fs::read(&mkv).unwrap();
        let end = whole.windows(4).position(|w| w == b"Name").unwrap() + 4;
        let cut = dir.join("cut.mkv");
        std::fs::write(&cut, &whole[..end]).unwrap();
        assert_eq!(values(&cut), (None, None));
        assert_eq!(super::read(&cut).title.as_deref(), Some("Name"));
        let text = dir.join("text.mkv");
        std::fs::write(&text, b"not a video").unwrap();
        assert_eq!(values(&text), (None, None));
        for p in [mkv, webm, silent] {
            let _ = std::fs::remove_file(p);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn mp4_bitrate_is_the_decoders() {
        use crate::audio::decoder::Decoder;
        use crate::audio::decoder::fixtures::{ffmpeg_fixture, mp4_extra_tracks};
        let same = |p: &Path| {
            let kbps = Decoder::open(p).unwrap().info.kbps;
            assert!(kbps.is_some(), "{}", p.display());
            assert_eq!(read(p).bitrate, kbps, "{}", p.display());
            kbps
        };
        let sine = "sine=frequency=440:sample_rate=48000:duration=4";
        let two = [
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=320x240:rate=25:duration=4",
            "-f",
            "lavfi",
            "-i",
            "anoisesrc=sample_rate=48000:duration=4",
            "-f",
            "lavfi",
            "-i",
            "anoisesrc=sample_rate=48000:duration=4",
            "-map",
            "0:v",
            "-map",
            "1:a",
            "-map",
            "2:a",
            "-c:v",
            "mpeg4",
            "-c:a",
            "aac",
            "-b:a:0",
            "64k",
            "-b:a:1",
            "192k",
        ];
        let Some(video) = mp4_extra_tracks("row-kbps.mp4") else {
            return;
        };
        same(&video);
        let m4a = ["-f", "lavfi", "-i", sine, "-c:a", "aac"];
        let Some(audio) = ffmpeg_fixture(&m4a, "row-kbps.m4a") else {
            return;
        };
        same(&audio);
        let Some(tracks) = ffmpeg_fixture(&two, "row-kbps-two.mp4") else {
            return;
        };
        let first = same(&tracks);
        assert!(first.is_some_and(|k| k < 100), "{first:?}");

        let fragmented = [
            ("row-kbps-frag.mp4", "frag_keyframe+empty_moov"),
            // The first fragment stays in `moov`.
            ("row-kbps-keyframe.mp4", "frag_keyframe"),
            (
                "row-kbps-base-moof.mp4",
                "frag_keyframe+empty_moov+default_base_moof",
            ),
            ("row-kbps-cmaf.mp4", "cmaf+frag_keyframe"),
        ];
        for (name, movflags) in fragmented {
            let mut args = two.to_vec();
            args.extend(["-movflags", movflags]);
            let Some(p) = ffmpeg_fixture(&args, name) else {
                return;
            };
            // The first audio track, as in the plain file of the same streams.
            let kbps = same(&p);
            assert!(
                kbps.zip(first).is_some_and(|(k, f)| k.abs_diff(f) <= 2),
                "{movflags}: {kbps:?}, plain {first:?}"
            );
            assert!(kbps.is_some_and(|k| k < 100), "{movflags}: {kbps:?}");
            // The scan of the fragments leaves the duration alone.
            let source = Box::new(std::fs::File::open(&p).unwrap());
            let without = Decoder::open_source(&p, source).unwrap().info.duration;
            assert_eq!(Decoder::open(&p).unwrap().info.duration, without);
            let _ = std::fs::remove_file(p);
        }
        for p in [video, audio, tracks] {
            let _ = std::fs::remove_file(p);
        }
    }

    #[test]
    fn cut_mp4_still_makes_a_row() {
        use crate::audio::decoder::fixtures::mp4_extra_tracks;
        let Some(p) = mp4_extra_tracks("row-cut.mp4") else {
            return;
        };
        let data = std::fs::read(&p).unwrap();
        let _ = std::fs::remove_file(&p);
        let moov = data.windows(4).position(|w| w == b"moov").unwrap() - 4;
        let size = u32::from_be_bytes(data[moov..moov + 4].try_into().unwrap()) as usize;
        let dir = crate::config::test_dir("tags-cut-mp4");
        let cut = dir.join("cut.mp4");
        std::fs::write(&cut, &data[..moov + size / 2]).unwrap();
        let t = read(&cut);
        assert_eq!(t.path, cut);
        assert!(matches!(t.meta, Meta::Read { .. }), "{:?}", t.meta);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn chained_ogg_duration_ms_is_the_sum() {
        use crate::audio::decoder::fixtures::chained_fixture;
        let links = [("libvorbis", 44100, "20"), ("libvorbis", 32000, "20")];
        let Some(p) = chained_fixture(&links, "tags-chain.ogg") else {
            return;
        };
        let t = super::read(&p);
        let _ = std::fs::remove_file(&p);
        let ms = t.duration_ms.unwrap();
        assert!((39999..=40001).contains(&ms), "{ms}");
    }

    #[test]
    fn ogg_offset_duration_ms_is_the_decoded_length() {
        use crate::audio::decoder::fixtures::ffmpeg_fixture;
        let Some(p) = ffmpeg_fixture(
            &[
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=44100:duration=6",
                "-c:a",
                "libvorbis",
                "-output_ts_offset",
                "100",
            ],
            "tags-offset.ogg",
        ) else {
            return;
        };
        let t = read(&p);
        let _ = std::fs::remove_file(&p);
        let ms = t.duration_ms.expect("duration");
        assert!(ms.abs_diff(6000) <= 1, "{ms}");
    }

    fn tag_with(ty: TagType, items: &[(ItemKey, &str)]) -> Tag {
        let mut tag = Tag::new(ty);
        for (k, v) in items {
            tag.insert_text(*k, (*v).into());
        }
        tag
    }

    #[test]
    fn url_from_tag_prefers_purl_and_skips_non_urls() {
        let both = tag_with(
            TagType::Mp4Ilst,
            &[
                (ItemKey::PodcastUrl, "https://a/1"),
                (ItemKey::Comment, "https://b/2"),
            ],
        );
        assert_eq!(url_from_tag(&both).as_deref(), Some("https://a/1"));
        let comment =
            |v: &str| url_from_tag(&tag_with(TagType::VorbisComments, &[(ItemKey::Comment, v)]));
        assert_eq!(comment("hello"), None);
        assert_eq!(comment("  HTTPS://x/y  ").as_deref(), Some("HTTPS://x/y"));
        assert_eq!(comment("ftp://x"), None);
        assert_eq!(comment("-https://x"), None);
        assert_eq!(comment("https://x\nhttps://y"), None);
        assert_eq!(comment(""), None);
    }

    #[test]
    fn is_real_video_rules() {
        use symphonia::core::codecs::audio::AudioCodecParameters;
        use symphonia::core::codecs::video::VideoCodecParameters;
        use symphonia::core::codecs::video::well_known::CODEC_ID_H264;
        let video = |codec| {
            let mut t = SymTrack::new(0);
            t.with_codec_params(CodecParameters::Video(VideoCodecParameters {
                codec,
                ..Default::default()
            }));
            t
        };
        assert!(is_real_video(&video(CODEC_ID_H264)));
        assert!(!is_real_video(&video(CODEC_ID_MJPEG)));
        let mut one = video(CODEC_ID_H264);
        one.with_num_frames(1);
        assert!(!is_real_video(&one));
        let mut audio = SymTrack::new(1);
        audio.with_codec_params(CodecParameters::Audio(AudioCodecParameters::default()));
        assert!(!is_real_video(&audio));
        assert!(!is_real_video(&SymTrack::new(2)));
    }

    const SINE: [&str; 4] = [
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:sample_rate=48000:duration=1",
    ];
    const TESTSRC: [&str; 4] = [
        "-f",
        "lavfi",
        "-i",
        "testsrc=size=160x120:rate=25:duration=1",
    ];

    fn timed(name: &str, p: &Path) -> bool {
        let t0 = std::time::Instant::now();
        let v = super::has_video(p);
        eprintln!("has_video {name}: {:?} -> {v}", t0.elapsed());
        v
    }

    #[test]
    fn has_video_ignores_covers() {
        use crate::audio::decoder::fixtures::ffmpeg_fixture;
        let Some(jpg) = ffmpeg_fixture(
            &[
                "-f",
                "lavfi",
                "-i",
                "color=c=red:size=64x64",
                "-frames:v",
                "1",
            ],
            "s5-cover.jpg",
        ) else {
            return;
        };
        let mut mp4 = TESTSRC.to_vec();
        mp4.extend([
            "-f",
            "lavfi",
            "-i",
            SINE[3],
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-shortest",
        ]);
        let Some(video_mp4) = ffmpeg_fixture(&mp4, "s5-video.mp4") else {
            return;
        };
        let mut webm = TESTSRC.to_vec();
        webm.extend([
            "-f",
            "lavfi",
            "-i",
            SINE[3],
            "-c:v",
            "libvpx-vp9",
            "-deadline",
            "realtime",
            "-cpu-used",
            "8",
            "-c:a",
            "libopus",
            "-shortest",
        ]);
        let Some(video_webm) = ffmpeg_fixture(&webm, "s5-video.webm") else {
            return;
        };
        let jpg_s = jpg.to_str().unwrap();
        let mut cover = SINE.to_vec();
        cover.extend([
            "-i",
            jpg_s,
            "-map",
            "0:a",
            "-map",
            "1:v",
            "-c:a",
            "aac",
            "-c:v",
            "copy",
            "-disposition:v:0",
            "attached_pic",
        ]);
        let Some(cover_mp4) = ffmpeg_fixture(&cover, "s5-cover.mp4") else {
            return;
        };
        let mut opus = SINE.to_vec();
        opus.extend(["-ac", "2", "-c:a", "libopus", "-b:a", "96k"]);
        let Some(opus_p) = ffmpeg_fixture(&opus, "s5-cover.opus") else {
            return;
        };

        let plain = timed("opus without picture", &opus_p);
        let mut file = lofty::read_from_path(&opus_p).unwrap();
        let bytes = std::fs::read(&jpg).unwrap();
        let pic = lofty::picture::Picture::from_reader(&mut &bytes[..]).unwrap();
        let tag = file.primary_tag_mut().expect("opus has a primary tag");
        tag.push_picture(pic);
        file.save_to_path(&opus_p, lofty::config::WriteOptions::default())
            .unwrap();
        let reread = lofty::read_from_path(&opus_p).unwrap();
        assert_eq!(reread.primary_tag().unwrap().picture_count(), 1);

        let r = (
            plain,
            timed("opus with picture", &opus_p),
            timed("mp4 with attached_pic", &cover_mp4),
            timed("mp4 h264", &video_mp4),
            timed("webm vp9", &video_webm),
            timed("missing", Path::new("/nonexistent/khz.mp4")),
        );
        for f in [&jpg, &video_mp4, &video_webm, &cover_mp4, &opus_p] {
            let _ = std::fs::remove_file(f);
        }
        assert_eq!(r, (false, false, false, true, true, false));
    }

    #[test]
    fn source_url_reads_ytdlp_fields() {
        use crate::audio::decoder::fixtures::ffmpeg_fixture;
        const URL: &str = "https://example.com/watch?v=khz";
        let meta = |extra: &str| -> Vec<String> {
            let mut a: Vec<String> = SINE.iter().map(|s| s.to_string()).collect();
            a.extend(extra.split(' ').map(String::from));
            a.extend([
                "-metadata".into(),
                format!("purl={URL}"),
                "-metadata".into(),
                format!("comment={URL}"),
            ]);
            a
        };
        for (name, codec) in [
            ("s5-url.opus", "-c:a libopus"),
            ("s5-url.m4a", "-c:a aac"),
            ("s5-url.mp3", "-c:a libmp3lame"),
        ] {
            let args = meta(codec);
            let refs: Vec<&str> = args.iter().map(String::as_str).collect();
            let Some(p) = ffmpeg_fixture(&refs, name) else {
                return;
            };
            let got = super::source_url(&p);
            let _ = std::fs::remove_file(&p);
            assert_eq!(got.as_deref(), Some(URL), "{name}");
        }
        let mut a = SINE.to_vec();
        a.extend(["-c:a", "aac", "-metadata", "comment=hello"]);
        let Some(p) = ffmpeg_fixture(&a, "s5-nourl.m4a") else {
            return;
        };
        let got = super::source_url(&p);
        let _ = std::fs::remove_file(&p);
        assert_eq!(got, None);
        assert_eq!(super::source_url(Path::new("/nonexistent/x.mp3")), None);
    }

    /// `sine` of one second under `name`, with `more` arguments of ffmpeg.
    fn ogg(name: &str, more: &[&str]) -> Option<std::path::PathBuf> {
        let mut args = vec!["-f", "lavfi", "-i", "sine=duration=1"];
        args.extend(more);
        crate::audio::decoder::fixtures::ffmpeg_fixture(&args, name)
    }

    #[test]
    fn vorbis_and_opus_in_oga_and_opus_named_ogg_are_read() {
        for (name, codec) in [
            ("read-vorbis.oga", "libvorbis"),
            ("read-opus.oga", "libopus"),
            ("read-opus.ogg", "libopus"),
        ] {
            let tagged = ["-metadata", "title=Khz", "-metadata", "artist=Oga"];
            let Some(p) = ogg(name, &[&["-c:a", codec][..], &tagged].concat()) else {
                return;
            };
            let t = read(&p);
            assert_eq!(t.title.as_deref(), Some("Khz"), "{name}");
            assert_eq!(t.artist.as_deref(), Some("Oga"), "{name}");
            let ms = t.duration_ms.unwrap_or_else(|| panic!("{name}: no length"));
            assert!((950..=1050).contains(&ms), "{name}: {ms}");
            // A copy under a name without a type: the name given decides that content is asked.
            let copy = p.with_extension("tmp");
            std::fs::copy(&p, &copy).unwrap();
            let got = read_as(&copy, &p);
            assert_eq!(got.title.as_deref(), Some("Khz"), "{name} copy");
            assert_eq!(got.duration_ms, t.duration_ms, "{name} copy");
        }
    }

    #[test]
    fn source_url_of_an_oga() {
        const URL: &str = "https://example.com/watch?v=oga";
        let comment = format!("comment={URL}");
        for (name, codec) in [("url-vorbis.oga", "libvorbis"), ("url-opus.oga", "libopus")] {
            let Some(p) = ogg(name, &["-c:a", codec, "-metadata", &comment]) else {
                return;
            };
            assert_eq!(super::source_url(&p).as_deref(), Some(URL), "{name}");
        }
    }

    /// lofty reads no FLAC in Ogg: the granules give the length.
    #[test]
    fn flac_in_oga_has_a_length() {
        let more = ["-c:a", "flac", "-metadata", "title=Not read"];
        for name in ["len-flac.oga", "len-flac.ogg"] {
            let Some(p) = ogg(name, &[&more[..], &["-f", "ogg"]].concat()) else {
                return;
            };
            let t = read(&p);
            let ms = t.duration_ms.unwrap_or_else(|| panic!("{name}: no length"));
            assert!((950..=1050).contains(&ms), "{name}: {ms}");
            assert_eq!(t.title, None, "{name}");
            assert_eq!((t.sample_rate, t.channels), (None, None), "{name}");
            let kind = super::probe_as(&p, &p, super::parse_opts())
                .unwrap()
                .file_type();
            assert!(
                !matches!(kind, Some(FileType::Aac | FileType::Mpeg)),
                "{name} is taken for {kind:?}"
            );
        }
    }

    #[test]
    fn aiff_opens_in_decoder() {
        let dir = crate::config::test_dir("aiff-decoder");
        let path = dir.join("a.aiff");
        crate::library::scanner::tests::write_aiff(&path, 8000);
        let mut d = crate::audio::decoder::Decoder::open(&path).unwrap();
        assert_eq!(d.info.sample_rate, Some(8000));
        assert_eq!(d.info.channels, Some(1));
        let mut out = Vec::new();
        assert!(d.next_frames(&mut out).unwrap());
        assert!(!out.is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn cp1251_mojibake_is_repaired() {
        assert_eq!(fix_cp1251("Ïðèâåò"), "Привет");
        assert_eq!(fix_cp1251("Àðèÿ - Îáìàí"), "Ария - Обман");
        assert_eq!(fix_cp1251("¨æèê"), "Ёжик");
        assert_eq!(fix_cp1251("×åðíûé ïëàù"), "Черный плащ");
    }

    #[test]
    fn question_mark_tags_are_lost() {
        assert!(is_lost("???????"));
        assert!(is_lost("??,???"));
        assert!(!is_lost("Am I Evil?"));
        assert!(!is_lost("!!!"));
        assert!(!is_lost("?"));
    }

    #[test]
    fn real_latin1_and_unicode_untouched() {
        assert_eq!(fix_cp1251("Beyoncé"), "Beyoncé");
        assert_eq!(
            fix_cp1251("Sigur Rós - Hoppípolla"),
            "Sigur Rós - Hoppípolla"
        );
        assert_eq!(fix_cp1251("Ария"), "Ария");
        assert_eq!(fix_cp1251("Plain ASCII"), "Plain ASCII");
    }

    #[test]
    fn short_latin1_is_not_repaired() {
        assert_eq!(fix_cp1251("Éé"), "Éé");
        assert_eq!(fix_cp1251("Ça"), "Ça");
        assert_eq!(fix_cp1251("Café"), "Café");
        assert_eq!(fix_cp1251("Ça été"), "Ça été");
        assert_eq!(fix_cp1251("Où été"), "Où été");
    }

    #[test]
    fn decodes_cp1251_bytes() {
        assert_eq!(
            decode_cp1251(b"\xcf\xf0\xe8\xe2\xe5\xf2 1.mp3"),
            "Привет 1.mp3"
        );
        assert_eq!(decode_cp1251(b"\xb3\xbf\xba\x92"), "іїє’");
        assert_eq!(decode_cp1251(b"\xa5\xb4\x85\x99"), "Ґґ…™");
    }

    #[test]
    fn only_id3_tags_are_repaired() {
        for (ty, want) in [
            (TagType::VorbisComments, "Ïðèâåò"),
            (TagType::Id3v2, "Привет"),
        ] {
            let mut tag = Tag::new(ty);
            tag.set_title("Ïðèâåò".into());
            let mut t = Track::default();
            apply_tag(&mut t, &tag);
            assert_eq!(t.title.as_deref(), Some(want));
        }
    }
}
