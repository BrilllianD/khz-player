//! Hides the non-audio tracks of an mp4 from Symphonia. Its mp4 reader seeks every track on
//! each seek and fails the whole seek when a shorter track (chapters, video) has no sample at
//! the target, so the `trak` boxes of such tracks are served as `free` boxes, which it skips.
//! Also reads the audio traks' edit lists, which Symphonia parses but does not apply, and the
//! total size and length of their samples.

use std::io::{Read, Seek, SeekFrom};
use std::time::Duration;

use symphonia::core::io::MediaSource;

const FREE: &[u8; 4] = b"free";
/// Largest read of a sample or edit table, whatever size the file claims for it.
const BLOCK: usize = 64 * 1024;
/// Most that one `audio_traks` scan reads, as `Budget` counts it.
const SCAN_BUDGET: u64 = 64 * 1024 * 1024;
/// The least a read costs: a box walk pays for the number of its reads, not for their bytes,
/// so a file of tiny boxes must run out of budget as fast as one of large tables.
const MIN_CHARGE: u64 = 4096;

/// `inner`, whose reads fail once they have cost more than `left`.
struct Budget<R> {
    inner: R,
    left: u64,
}

impl<R: Read> Read for Budget<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let cost = (buf.len() as u64).max(MIN_CHARGE);
        self.left = self
            .left
            .checked_sub(cost)
            .ok_or_else(|| std::io::Error::other("mp4 scan budget spent"))?;
        self.inner.read(buf)
    }
}

impl<R: Seek> Seek for Budget<R> {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.inner.seek(pos)
    }
}

struct BoxHead {
    kind: [u8; 4],
    start: u64,
    header: u64,
    end: u64,
}

/// Header of the box at `pos` inside a parent ending at `parent_end`; `None` when invalid.
fn head<R: Read + Seek>(r: &mut R, pos: u64, parent_end: u64) -> Option<BoxHead> {
    if parent_end.checked_sub(pos)? < 8 {
        return None;
    }
    r.seek(SeekFrom::Start(pos)).ok()?;
    let mut h = [0u8; 8];
    r.read_exact(&mut h).ok()?;
    let size = u64::from(u32::from_be_bytes([h[0], h[1], h[2], h[3]]));
    let kind = [h[4], h[5], h[6], h[7]];
    let (header, size) = match size {
        1 => {
            let mut big = [0u8; 8];
            r.read_exact(&mut big).ok()?;
            (16, u64::from_be_bytes(big))
        }
        0 => (8, parent_end - pos),
        n => (8, n),
    };
    let end = pos.checked_add(size)?;
    if size < header || end > parent_end {
        return None;
    }
    Some(BoxHead {
        kind,
        start: pos,
        header,
        end,
    })
}

/// First child of kind `kind` in `start..end`. `Err` on an invalid box, `Ok(None)` when absent.
fn find<R: Read + Seek>(
    r: &mut R,
    start: u64,
    end: u64,
    kind: &[u8; 4],
) -> Result<Option<BoxHead>, ()> {
    let mut pos = start;
    while end - pos >= 8 {
        let b = head(r, pos, end).ok_or(())?;
        if &b.kind == kind {
            return Ok(Some(b));
        }
        pos = b.end;
    }
    Ok(None)
}

/// Handler type of a `trak`; `None` when the box tree is invalid or has no `hdlr`.
fn handler<R: Read + Seek>(r: &mut R, trak: &BoxHead) -> Option<[u8; 4]> {
    let mdia = find(r, trak.start + trak.header, trak.end, b"mdia").ok()??;
    let hdlr = find(r, mdia.start + mdia.header, mdia.end, b"hdlr").ok()??;
    let payload = hdlr.start + hdlr.header;
    if hdlr.end - payload < 12 {
        return None;
    }
    r.seek(SeekFrom::Start(payload + 8)).ok()?;
    let mut t = [0u8; 4];
    r.read_exact(&mut t).ok()?;
    Some(t)
}

/// Absolute offsets of the 4-byte type field of every `moov/trak` whose handler is not `soun`,
/// in file order. `None` when the file is not a plain mp4 with audio and something to hide.
pub(crate) fn traks_to_hide<R: Read + Seek>(r: &mut R, len: u64) -> Option<Vec<u64>> {
    if head(r, 0, len)?.kind != *b"ftyp" {
        return None;
    }
    let moov = find(r, 0, len, b"moov").ok()??;
    let (start, end) = (moov.start + moov.header, moov.end);
    if find(r, start, end, b"mvex").ok()?.is_some() {
        return None;
    }
    let (mut hide, mut audio) = (Vec::new(), false);
    let mut pos = start;
    while end - pos >= 8 {
        let b = head(r, pos, end)?;
        pos = b.end;
        if b.kind != *b"trak" {
            continue;
        }
        if &handler(r, &b)? == b"soun" {
            audio = true;
        } else {
            hide.push(b.start + 4);
        }
    }
    (audio && !hide.is_empty()).then_some(hide)
}

/// elst content window of a trak, in media (mdhd) timescale ticks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Edit {
    pub start: u64,
    /// `None`: to the end of the media.
    pub len: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AudioTrak {
    /// `tkhd` track_ID.
    pub id: u32,
    pub edit: Option<Edit>,
    /// Sum of the `stsz` sample sizes; `None` without a readable non-empty `stsz`.
    pub sample_bytes: Option<u64>,
    /// Length of all samples: the `stts` sum over the `mdhd` timescale; `None` when unreadable
    /// or zero.
    pub media: Option<Duration>,
}

/// Every `soun` trak of a non-fragmented mp4, in file order. Empty when the file is not one or
/// its box tree is invalid. Stops reading at `SCAN_BUDGET`.
pub(crate) fn audio_traks<R: Read + Seek>(r: &mut R, len: u64) -> Vec<AudioTrak> {
    let mut r = Budget {
        inner: r,
        left: SCAN_BUDGET,
    };
    scan_audio_traks(&mut r, len).unwrap_or_default()
}

fn scan_audio_traks<R: Read + Seek>(r: &mut R, len: u64) -> Option<Vec<AudioTrak>> {
    if head(r, 0, len)?.kind != *b"ftyp" {
        return None;
    }
    let moov = find(r, 0, len, b"moov").ok()??;
    let (start, end) = (moov.start + moov.header, moov.end);
    if find(r, start, end, b"mvex").ok()?.is_some() {
        return None;
    }
    let movie_scale = descend(r, &moov, &[b"mvhd"]).and_then(|b| timescale(r, &b));
    let mut traks = Vec::new();
    let mut pos = start;
    while end - pos >= 8 {
        let b = head(r, pos, end)?;
        pos = b.end;
        if b.kind != *b"trak" || &handler(r, &b)? != b"soun" {
            continue;
        }
        let Some(id) = track_id(r, &b) else {
            continue;
        };
        let edit = movie_scale.and_then(|movie| edit(r, &b, movie));
        let sample_bytes = sample_bytes(r, &b);
        let media = media_length(r, &b);
        traks.push(AudioTrak {
            id,
            edit,
            sample_bytes,
            media,
        });
    }
    Some(traks)
}

/// The box at `path` below `parent`.
fn descend<R: Read + Seek>(r: &mut R, parent: &BoxHead, path: &[&[u8; 4]]) -> Option<BoxHead> {
    let (first, rest) = path.split_first()?;
    let mut b = find(r, parent.start + parent.header, parent.end, first).ok()??;
    for kind in rest {
        b = find(r, b.start + b.header, b.end, kind).ok()??;
    }
    Some(b)
}

/// `N` bytes at payload offset `at` of `b`; `None` when they do not fit in the box.
fn field<const N: usize, R: Read + Seek>(r: &mut R, b: &BoxHead, at: u64) -> Option<[u8; N]> {
    let pos = b.start + b.header;
    if at.checked_add(N as u64)? > b.end - pos {
        return None;
    }
    r.seek(SeekFrom::Start(pos + at)).ok()?;
    let mut v = [0u8; N];
    r.read_exact(&mut v).ok()?;
    Some(v)
}

/// The u32 that follows the creation and modification times of `mvhd`, `mdhd` and `tkhd`.
fn after_times<R: Read + Seek>(r: &mut R, b: &BoxHead) -> Option<u32> {
    let at = match field::<1, _>(r, b, 0)? {
        [0] => 12,
        [1] => 20,
        _ => return None,
    };
    field(r, b, at).map(u32::from_be_bytes)
}

/// Non-zero timescale of an `mvhd` or `mdhd`.
fn timescale<R: Read + Seek>(r: &mut R, b: &BoxHead) -> Option<u32> {
    after_times(r, b).filter(|&t| t != 0)
}

fn track_id<R: Read + Seek>(r: &mut R, trak: &BoxHead) -> Option<u32> {
    let tkhd = descend(r, trak, &[b"tkhd"])?;
    after_times(r, &tkhd)
}

/// Total size of the trak's samples from `stsz`: one common size or a table of them.
fn sample_bytes<R: Read + Seek>(r: &mut R, trak: &BoxHead) -> Option<u64> {
    let stsz = descend(r, trak, &[b"mdia", b"minf", b"stbl", b"stsz"])?;
    if field::<1, _>(r, &stsz, 0)? != [0] {
        return None;
    }
    let size = u32::from_be_bytes(field(r, &stsz, 4)?);
    let count = u32::from_be_bytes(field(r, &stsz, 8)?);
    if count == 0 {
        return None;
    }
    if size != 0 {
        return Some(u64::from(size) * u64::from(count));
    }
    table_sum(r, &stsz, 12, count, |e: [u8; 4]| {
        Some(u64::from(u32::from_be_bytes(e)))
    })
}

/// Length of the trak's samples from `stts`: entries of a sample count and the duration of each
/// of those, in `mdhd` ticks.
fn media_length<R: Read + Seek>(r: &mut R, trak: &BoxHead) -> Option<Duration> {
    let mdhd = descend(r, trak, &[b"mdia", b"mdhd"])?;
    let scale = u64::from(timescale(r, &mdhd)?);
    let stts = descend(r, trak, &[b"mdia", b"minf", b"stbl", b"stts"])?;
    if field::<1, _>(r, &stts, 0)? != [0] {
        return None;
    }
    let count = u32::from_be_bytes(field(r, &stts, 4)?);
    let ticks = table_sum(r, &stts, 8, count, |e: [u8; 8]| {
        let [a, b, c, d, e, f, g, h] = e;
        let count = u64::from(u32::from_be_bytes([a, b, c, d]));
        count.checked_mul(u64::from(u32::from_be_bytes([e, f, g, h])))
    })?;
    if ticks == 0 {
        return None;
    }
    // Truncates as Symphonia does.
    let nanos = (ticks % scale) * 1_000_000_000 / scale;
    Some(Duration::new(ticks / scale, nanos as u32))
}

/// Sum of `value` over the `count` entries of `N` bytes at payload offset `at` of `b`; `None`
/// when they do not fit in the box or the sum overflows. `N` must divide `BLOCK`.
fn table_sum<const N: usize, R: Read + Seek>(
    r: &mut R,
    b: &BoxHead,
    at: u64,
    count: u32,
    value: impl Fn([u8; N]) -> Option<u64>,
) -> Option<u64> {
    let table = u64::from(count) * N as u64;
    if table > (b.end - b.start - b.header).checked_sub(at)? {
        return None;
    }
    r.seek(SeekFrom::Start(b.start + b.header + at)).ok()?;
    let mut block = vec![0u8; BLOCK];
    let (mut left, mut sum) = (table, 0u64);
    while left > 0 {
        let n = left.min(BLOCK as u64);
        let bytes = &mut block[..n as usize];
        r.read_exact(bytes).ok()?;
        let (entries, _) = bytes.as_chunks::<N>();
        sum = entries
            .iter()
            .try_fold(sum, |sum, &e| sum.checked_add(value(e)?))?;
        left -= n;
    }
    Some(sum)
}

/// The trak's edit list when it is one segment of the media at rate 1, after any empty edits.
fn edit<R: Read + Seek>(r: &mut R, trak: &BoxHead, movie_scale: u32) -> Option<Edit> {
    let mdhd = descend(r, trak, &[b"mdia", b"mdhd"])?;
    let media_scale = timescale(r, &mdhd)?;
    let elst = descend(r, trak, &[b"edts", b"elst"])?;
    let v1 = match field::<1, _>(r, &elst, 0)? {
        [0] => false,
        [1] => true,
        _ => return None,
    };
    let entry = if v1 { 20 } else { 12 };
    let count = u64::from(u32::from_be_bytes(field(r, &elst, 4)?));
    let table = count.checked_mul(entry)?;
    if table > (elst.end - elst.start - elst.header).checked_sub(8)? {
        return None;
    }
    r.seek(SeekFrom::Start(elst.start + elst.header + 8)).ok()?;
    let mut block = vec![0u8; BLOCK];
    let per_block = BLOCK as u64 / entry;
    let mut left = count;
    let mut found = None;
    while left > 0 {
        let n = left.min(per_block);
        let bytes = &mut block[..(n * entry) as usize];
        r.read_exact(bytes).ok()?;
        for e in bytes.chunks_exact(entry as usize) {
            let (duration, media_time, rate) = if v1 {
                (
                    u64::from_be_bytes(e[0..8].try_into().ok()?),
                    i64::from_be_bytes(e[8..16].try_into().ok()?),
                    i16::from_be_bytes(e[16..18].try_into().ok()?),
                )
            } else {
                (
                    u64::from(u32::from_be_bytes(e[0..4].try_into().ok()?)),
                    i64::from(i32::from_be_bytes(e[4..8].try_into().ok()?)),
                    i16::from_be_bytes(e[8..10].try_into().ok()?),
                )
            };
            if media_time == -1 {
                continue;
            }
            if found.replace((duration, media_time, rate)).is_some() {
                return None;
            }
        }
        left -= n;
    }
    let (duration, media_time, 1) = found? else {
        return None;
    };
    let start = u64::try_from(media_time).ok()?;
    let len = if duration == 0 {
        None
    } else {
        let movie = u128::from(movie_scale);
        let ticks = (u128::from(duration) * u128::from(media_scale) + movie / 2) / movie;
        Some(u64::try_from(ticks).ok()?)
    };
    Some(Edit { start, len })
}

/// `inner` with the 4 bytes at each of `offsets` replaced by `free`.
pub(crate) struct HideTraks<R> {
    inner: R,
    len: u64,
    offsets: Vec<u64>,
    pos: u64,
}

impl<R: Seek> HideTraks<R> {
    /// The patch follows the reader's own position, so `inner` need not be at offset 0.
    pub(crate) fn new(mut inner: R, len: u64, offsets: Vec<u64>) -> Self {
        let pos = inner.stream_position().unwrap_or(0);
        HideTraks {
            inner,
            len,
            offsets,
            pos,
        }
    }
}

impl<R: Read> Read for HideTraks<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        let (lo, hi) = (self.pos, self.pos + n as u64);
        for &off in &self.offsets {
            for k in 0..4u64 {
                let at = off + k;
                if (lo..hi).contains(&at) {
                    buf[(at - lo) as usize] = FREE[k as usize];
                }
            }
        }
        self.pos = hi;
        Ok(n)
    }
}

impl<R: Seek> Seek for HideTraks<R> {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.pos = self.inner.seek(pos)?;
        Ok(self.pos)
    }
}

impl<R: Read + Seek + Send + Sync> MediaSource for HideTraks<R> {
    fn is_seekable(&self) -> bool {
        true
    }
    fn byte_len(&self) -> Option<u64> {
        Some(self.len)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    fn bx(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut v = ((body.len() + 8) as u32).to_be_bytes().to_vec();
        v.extend_from_slice(kind);
        v.extend_from_slice(body);
        v
    }

    fn trak(handler: &[u8; 4]) -> Vec<u8> {
        let mut h = vec![0u8; 8];
        h.extend_from_slice(handler);
        h.extend_from_slice(&[0u8; 12]);
        bx(b"trak", &bx(b"mdia", &bx(b"hdlr", &h)))
    }

    fn file(traks: &[&[u8; 4]], extra_moov: &[u8]) -> Vec<u8> {
        let mut body: Vec<u8> = traks.iter().flat_map(|t| trak(t)).collect();
        body.extend_from_slice(extra_moov);
        let mut f = bx(b"ftyp", b"isom0000");
        f.extend(bx(b"moov", &body));
        f
    }

    fn scan(f: &[u8]) -> Option<Vec<u64>> {
        traks_to_hide(&mut Cursor::new(f.to_vec()), f.len() as u64)
    }

    /// `mvhd`, `mdhd` or `tkhd` carrying `value` after the two times.
    fn timed(kind: &[u8; 4], version: u8, value: u32) -> Vec<u8> {
        let mut b = vec![version, 0, 0, 0];
        b.resize(if version == 0 { 12 } else { 20 }, 0);
        b.extend_from_slice(&value.to_be_bytes());
        b.extend_from_slice(&[0u8; 8]);
        bx(kind, &b)
    }

    /// `elst` of `(segment_duration, media_time, rate_integer)` entries.
    fn elst(version: u8, entries: &[(u32, i32, i16)]) -> Vec<u8> {
        let mut b = vec![version, 0, 0, 0];
        b.extend_from_slice(&(entries.len() as u32).to_be_bytes());
        for &(duration, media_time, rate) in entries {
            if version == 0 {
                b.extend_from_slice(&duration.to_be_bytes());
                b.extend_from_slice(&media_time.to_be_bytes());
            } else {
                b.extend_from_slice(&u64::from(duration).to_be_bytes());
                b.extend_from_slice(&i64::from(media_time).to_be_bytes());
            }
            b.extend_from_slice(&rate.to_be_bytes());
            b.extend_from_slice(&[0, 0]);
        }
        bx(b"elst", &b)
    }

    /// `stsz` with a common `size`, or with `table` when `size` is 0.
    fn stsz(size: u32, count: u32, table: &[u32]) -> Vec<u8> {
        let mut b = vec![0u8; 4];
        b.extend_from_slice(&size.to_be_bytes());
        b.extend_from_slice(&count.to_be_bytes());
        for e in table {
            b.extend_from_slice(&e.to_be_bytes());
        }
        bx(b"stsz", &b)
    }

    /// Trak id 2 with media timescale 48000 and the given handler and `elst` box.
    fn edited_trak(handler: &[u8; 4], version: u8, elst: &[u8]) -> Vec<u8> {
        sampled_trak(handler, version, elst, &[])
    }

    /// `edited_trak` with `stbl` as the content of its sample table.
    fn sampled_trak(handler: &[u8; 4], version: u8, elst: &[u8], stbl: &[u8]) -> Vec<u8> {
        let mut h = vec![0u8; 8];
        h.extend_from_slice(handler);
        h.extend_from_slice(&[0u8; 12]);
        let mut mdia = timed(b"mdhd", version, 48000);
        mdia.extend(bx(b"hdlr", &h));
        mdia.extend(bx(b"minf", &bx(b"stbl", stbl)));
        let mut body = timed(b"tkhd", version, 2);
        body.extend(bx(b"edts", elst));
        body.extend(bx(b"mdia", &mdia));
        bx(b"trak", &body)
    }

    /// mp4 with movie timescale 1000.
    fn movie(version: u8, rest: &[u8]) -> Vec<u8> {
        let mut body = timed(b"mvhd", version, 1000);
        body.extend_from_slice(rest);
        let mut f = bx(b"ftyp", b"isom0000");
        f.extend(bx(b"moov", &body));
        f
    }

    fn audio(f: &[u8]) -> Vec<AudioTrak> {
        audio_traks(&mut Cursor::new(f.to_vec()), f.len() as u64)
    }

    fn edit_of(version: u8, entries: &[(u32, i32, i16)]) -> Option<Edit> {
        let f = movie(
            version,
            &edited_trak(b"soun", version, &elst(version, entries)),
        );
        let traks = audio(&f);
        assert_eq!(traks.len(), 1);
        assert_eq!(traks[0].id, 2);
        traks[0].edit
    }

    /// What `edited_trak` scans to when its edit is not honoured.
    fn no_edit() -> AudioTrak {
        AudioTrak {
            id: 2,
            edit: None,
            sample_bytes: None,
            media: None,
        }
    }

    fn bytes_of(stbl: &[u8]) -> Option<u64> {
        let list = elst(0, &[(1000, 1024, 1)]);
        let traks = audio(&movie(0, &sampled_trak(b"soun", 0, &list, stbl)));
        assert_eq!(traks.len(), 1);
        traks[0].sample_bytes
    }

    #[test]
    fn sample_bytes_sums_the_size_table() {
        assert_eq!(bytes_of(&stsz(0, 3, &[100, 200, 300])), Some(600));
    }

    #[test]
    fn sample_bytes_multiplies_a_uniform_size() {
        assert_eq!(bytes_of(&stsz(50, 4, &[])), Some(200));
    }

    #[test]
    fn unusable_stsz_gives_no_sample_bytes() {
        assert_eq!(bytes_of(&stsz(0, 0, &[])), None);
        assert_eq!(bytes_of(&stsz(50, 0, &[])), None);
        assert_eq!(bytes_of(&[]), None);
        assert_eq!(bytes_of(&bx(b"stz2", &[0u8; 16])), None);
        assert_eq!(bytes_of(&bx(b"stsz", &[0u8; 8])), None);
        assert_eq!(bytes_of(&stsz(0, 4, &[100, 200, 300])), None);
        assert_eq!(bytes_of(&stsz(0, u32::MAX, &[100])), None);
    }

    /// `data` followed by zeros up to `len`, noting the largest read asked of it.
    struct Sparse {
        data: Vec<u8>,
        len: u64,
        pos: u64,
        largest: usize,
        reads: usize,
    }

    impl Read for Sparse {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.largest = self.largest.max(buf.len());
            self.reads += 1;
            let n = (buf.len() as u64).min(self.len.saturating_sub(self.pos)) as usize;
            for (i, b) in buf[..n].iter_mut().enumerate() {
                *b = self.data.get(self.pos as usize + i).copied().unwrap_or(0);
            }
            self.pos += n as u64;
            Ok(n)
        }
    }

    impl Seek for Sparse {
        fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
            let SeekFrom::Start(n) = pos else {
                return Err(std::io::ErrorKind::Unsupported.into());
            };
            self.pos = n;
            Ok(n)
        }
    }

    /// `file` whose boxes of `kinds` claim `tail` more bytes than it holds; they read as zeros.
    fn sparse(mut file: Vec<u8>, kinds: &[&[u8; 4]], tail: u32) -> Sparse {
        for kind in kinds {
            let at = file.windows(4).position(|w| w == *kind).unwrap() - 4;
            let size = u32::from_be_bytes(file[at..at + 4].try_into().unwrap()) + tail;
            file[at..at + 4].copy_from_slice(&size.to_be_bytes());
        }
        Sparse {
            len: file.len() as u64 + u64::from(tail),
            data: file,
            pos: 0,
            largest: 0,
            reads: 0,
        }
    }

    /// `stts` of `(sample_count, sample_delta)` entries.
    fn stts(entries: &[(u32, u32)]) -> Vec<u8> {
        let mut b = vec![0u8; 4];
        b.extend_from_slice(&(entries.len() as u32).to_be_bytes());
        for &(count, delta) in entries {
            b.extend_from_slice(&count.to_be_bytes());
            b.extend_from_slice(&delta.to_be_bytes());
        }
        bx(b"stts", &b)
    }

    fn media_of(stbl: &[u8]) -> Option<Duration> {
        let list = elst(0, &[(1000, 1024, 1)]);
        let traks = audio(&movie(0, &sampled_trak(b"soun", 0, &list, stbl)));
        assert_eq!(traks.len(), 1);
        traks[0].media
    }

    #[test]
    fn media_length_is_the_stts_sum() {
        let ticks = |n: u64| Some(Duration::from_nanos(n * 1_000_000_000 / 48000));
        assert_eq!(media_of(&stts(&[(3, 1024), (1, 512)])), ticks(3584));
        assert_eq!(media_of(&[]), None);
        assert_eq!(media_of(&stts(&[])), None);
        assert_eq!(media_of(&stts(&[(0, 1024), (5, 0)])), None);
        let mut versioned = stts(&[(3, 1024)]);
        versioned[8] = 1;
        assert_eq!(media_of(&versioned), None);
        // Two entries claimed, one held: the second would be read from the next box.
        let mut past = stts(&[(3, 1024)]);
        past[12..16].copy_from_slice(&2u32.to_be_bytes());
        past.extend(bx(b"free", &[1u8; 16]));
        assert_eq!(media_of(&past), None);

        let list = elst(0, &[(1000, 1024, 1)]);
        let entries: Vec<(u32, u32)> = (0..50_000).map(|i| (1, i % 1000 + 1)).collect();
        let f = movie(0, &sampled_trak(b"soun", 0, &list, &stts(&entries)));
        let mut f = sparse(f, &[], 0);
        let len = f.len;
        let sum = entries.iter().map(|&(_, d)| u64::from(d)).sum();
        assert_eq!(audio_traks(&mut f, len)[0].media, ticks(sum));
        assert!(f.largest <= 64 * 1024, "read of {} bytes", f.largest);
    }

    #[test]
    fn scan_of_endless_boxes_stops_at_the_budget() {
        let empty = bx(b"free", &[]);
        let mut f = bx(b"ftyp", b"isom0000");
        f.extend(bx(b"moov", &empty.repeat(1_000_000)));
        let mut f = sparse(f, &[], 0);
        let len = f.len;
        assert_eq!(audio_traks(&mut f, len), []);
        assert!(f.reads <= 16_384, "{} reads", f.reads);
    }

    #[test]
    fn damaged_mp4_never_panics() {
        let mut stbl = stsz(0, 3, &[100, 200, 300]);
        stbl.extend(stts(&[(3, 1024), (1, 512)]));
        let list = elst(0, &[(1000, 1024, 1)]);
        let whole = movie(0, &sampled_trak(b"soun", 0, &list, &stbl));
        let scan = |data: Vec<u8>, what: &str| {
            let mut f = sparse(data, &[], 0);
            let len = f.len;
            audio_traks(&mut f, len);
            assert!(f.reads <= 16_384, "{what}: {} reads", f.reads);
            assert!(f.largest <= 64 * 1024, "{what}: read of {}", f.largest);
        };
        for cut in 0..=whole.len() {
            scan(whole[..cut].to_vec(), &format!("cut at {cut}"));
        }
        for at in 0..whole.len() {
            for value in [0x00, 0x7f, 0xff] {
                let mut f = whole.clone();
                f[at] = value;
                scan(f, &format!("byte {at} set to {value:#x}"));
            }
        }
    }

    #[test]
    fn huge_edit_list_is_read_in_small_blocks() {
        let count = 4_000_000u32;
        let mut list = elst(0, &[(1000, 1024, 1)]);
        list[12..16].copy_from_slice(&count.to_be_bytes());
        // `edts` goes last, so that the sparse tail of the file belongs to the list.
        let mut h = vec![0u8; 8];
        h.extend_from_slice(b"soun");
        h.extend_from_slice(&[0u8; 12]);
        let mut mdia = timed(b"mdhd", 0, 48000);
        mdia.extend(bx(b"hdlr", &h));
        let mut body = timed(b"tkhd", 0, 2);
        body.extend(bx(b"mdia", &mdia));
        body.extend(bx(b"edts", &list));
        let f = movie(0, &bx(b"trak", &body));
        let kinds: &[&[u8; 4]] = &[b"moov", b"trak", b"edts", b"elst"];
        let mut f = sparse(f, kinds, (count - 1) * 12);
        let len = f.len;
        assert_eq!(audio_traks(&mut f, len), [no_edit()]);
        assert!(f.largest <= 64 * 1024, "read of {} bytes", f.largest);
    }

    #[test]
    fn edit_after_many_empty_edits_is_found() {
        let mut entries = vec![(1, -1, 1); 1000];
        entries.push((1000, 1024, 1));
        for version in [0, 1] {
            assert_eq!(edit_of(version, &entries), ONE_SECOND);
        }
    }

    #[test]
    fn edit_in_a_later_block_is_found() {
        // More than one read block of either version: 5461 v0 entries, 3276 v1.
        let mut entries = vec![(1, -1, 1); 6000];
        entries.push((1000, 1024, 1));
        for version in [0, 1] {
            assert_eq!(edit_of(version, &entries), ONE_SECOND);
        }
    }

    #[test]
    fn large_size_table_is_summed_in_bounded_blocks() {
        let sizes: Vec<u32> = (0..50_000).map(|i| i % 1000 + 1).collect();
        let list = elst(0, &[(1000, 1024, 1)]);
        let table = stsz(0, sizes.len() as u32, &sizes);
        let f = movie(0, &sampled_trak(b"soun", 0, &list, &table));
        let mut f = sparse(f, &[], 0);
        let len = f.len;
        let want = sizes.iter().map(|&s| u64::from(s)).sum();
        assert_eq!(audio_traks(&mut f, len)[0].sample_bytes, Some(want));
        assert!(f.largest <= 64 * 1024, "read of {} bytes", f.largest);
    }

    #[test]
    fn unknown_stsz_version_gives_no_sample_bytes() {
        let mut table = stsz(50, 4, &[]);
        table[8] = 1;
        assert_eq!(bytes_of(&table), None);
    }

    const ONE_SECOND: Option<Edit> = Some(Edit {
        start: 1024,
        len: Some(48000),
    });

    #[test]
    fn edit_is_scaled_to_media_ticks() {
        for version in [0, 1] {
            assert_eq!(edit_of(version, &[(1000, 1024, 1)]), ONE_SECOND);
        }
    }

    #[test]
    fn empty_edits_are_ignored() {
        for version in [0, 1] {
            assert_eq!(
                edit_of(version, &[(500, -1, 1), (1000, 1024, 1)]),
                ONE_SECOND
            );
        }
    }

    #[test]
    fn zero_segment_duration_runs_to_the_end_of_the_media() {
        let want = Some(Edit {
            start: 1024,
            len: None,
        });
        assert_eq!(edit_of(0, &[(0, 1024, 1)]), want);
    }

    #[test]
    fn unsupported_edit_shapes_give_no_edit() {
        assert_eq!(edit_of(0, &[(1000, 1024, 1), (1000, 0, 1)]), None);
        assert_eq!(edit_of(0, &[(1000, 1024, 2)]), None);
        assert_eq!(edit_of(0, &[(1000, -2, 1)]), None);
        assert_eq!(edit_of(0, &[(500, -1, 1)]), None);
        assert_eq!(edit_of(0, &[]), None);
    }

    #[test]
    fn entry_count_past_the_box_gives_no_edit() {
        let mut list = elst(0, &[(1000, 1024, 1)]);
        list[12..16].copy_from_slice(&u32::MAX.to_be_bytes());
        let traks = audio(&movie(0, &edited_trak(b"soun", 0, &list)));
        assert_eq!(traks, [no_edit()]);
    }

    #[test]
    fn missing_mvhd_gives_no_edit() {
        let list = elst(0, &[(1000, 1024, 1)]);
        let mut f = bx(b"ftyp", b"isom0000");
        f.extend(bx(b"moov", &edited_trak(b"soun", 0, &list)));
        assert_eq!(audio(&f), [no_edit()]);
    }

    #[test]
    fn audio_traks_lists_only_sound_of_plain_mp4() {
        let list = elst(0, &[(1000, 1024, 1)]);
        assert_eq!(audio(&movie(0, &edited_trak(b"vide", 0, &list))), []);
        let soun = edited_trak(b"soun", 0, &list);
        let mut fragmented = soun.clone();
        fragmented.extend(bx(b"mvex", &[]));
        assert_eq!(audio(&movie(0, &fragmented)), []);
        let mut f = movie(0, &soun);
        f[4..8].copy_from_slice(b"free");
        assert_eq!(audio(&f), []);
    }

    #[test]
    fn hides_non_audio_traks_at_type_field() {
        let f = file(&[b"vide", b"soun", b"text"], &[]);
        let offs = scan(&f).unwrap();
        assert_eq!(offs.len(), 2);
        for o in &offs {
            assert_eq!(&f[*o as usize..*o as usize + 4], b"trak");
        }
        let vide = f.windows(4).position(|w| w == b"vide").unwrap() as u64;
        let text = f.windows(4).position(|w| w == b"text").unwrap() as u64;
        assert!(offs[0] < vide && vide < offs[1] && offs[1] < text);
    }

    #[test]
    fn moov_after_large_mdat_with_64_bit_size() {
        let mut f = bx(b"ftyp", b"isom0000");
        let mut mdat = 1u32.to_be_bytes().to_vec();
        mdat.extend_from_slice(b"mdat");
        mdat.extend_from_slice(&(16u64 + 1000).to_be_bytes());
        mdat.extend(vec![7u8; 1000]);
        f.extend(mdat);
        let moov_at = f.len();
        let mut body = trak(b"soun");
        body.extend(trak(b"vide"));
        f.extend(bx(b"moov", &body));
        let offs = scan(&f).unwrap();
        assert_eq!(offs.len(), 1);
        assert!(offs[0] as usize > moov_at);
        assert_eq!(&f[offs[0] as usize..offs[0] as usize + 4], b"trak");
    }

    #[test]
    fn audio_only_is_none() {
        assert_eq!(scan(&file(&[b"soun"], &[])), None);
        assert_eq!(scan(&file(&[b"soun", b"soun"], &[])), None);
    }

    #[test]
    fn fragmented_is_none() {
        assert_eq!(scan(&file(&[b"soun", b"vide"], &bx(b"mvex", &[]))), None);
    }

    #[test]
    fn no_audio_trak_is_none() {
        assert_eq!(scan(&file(&[b"vide", b"text"], &[])), None);
    }

    #[test]
    fn first_box_not_ftyp_is_none() {
        let mut f = file(&[b"soun", b"vide"], &[]);
        f[4..8].copy_from_slice(b"free");
        assert_eq!(scan(&f), None);
    }

    #[test]
    fn child_past_parent_is_none() {
        let mut f = file(&[b"soun", b"vide"], &[]);
        // Grow the first trak past the end of moov.
        let first = f.windows(4).position(|w| w == b"trak").unwrap() - 4;
        f[first..first + 4].copy_from_slice(&0x00ff_ffffu32.to_be_bytes());
        assert_eq!(scan(&f), None);
    }

    #[test]
    fn size_smaller_than_header_is_none() {
        let mut f = file(&[b"soun", b"vide"], &[]);
        let first = f.windows(4).position(|w| w == b"trak").unwrap() - 4;
        f[first..first + 4].copy_from_slice(&4u32.to_be_bytes());
        assert_eq!(scan(&f), None);
    }

    #[test]
    fn hide_traks_starting_mid_file_patches_right_offsets() {
        let data: Vec<u8> = (0..40u8).collect();
        let mut want = data.clone();
        want[20..24].copy_from_slice(b"free");
        let mut c = Cursor::new(data);
        c.set_position(18);
        let mut h = HideTraks::new(c, 40, vec![20]);
        let mut got = vec![0u8; 8];
        h.read_exact(&mut got).unwrap();
        assert_eq!(got, want[18..26]);
    }

    #[test]
    fn hide_traks_reads_free_over_any_chunking_and_seeks() {
        let data: Vec<u8> = (0..40u8).collect();
        let offsets = vec![5u64, 20];
        let mut want = data.clone();
        for o in &offsets {
            want[*o as usize..*o as usize + 4].copy_from_slice(b"free");
        }
        let mk = || {
            HideTraks::new(
                Cursor::new(data.clone()),
                data.len() as u64,
                offsets.clone(),
            )
        };
        for chunk in [1usize, 3, 7, 64] {
            let mut h = mk();
            let mut got = Vec::new();
            let mut buf = vec![0u8; chunk];
            loop {
                let n = h.read(&mut buf).unwrap();
                if n == 0 {
                    break;
                }
                got.extend_from_slice(&buf[..n]);
            }
            assert_eq!(got, want, "chunk {chunk}");
        }
        let mut h = mk();
        let mut b = [0u8; 3];
        h.seek(SeekFrom::Start(6)).unwrap();
        h.read_exact(&mut b).unwrap();
        assert_eq!(&b, &want[6..9]);
        h.seek(SeekFrom::Current(-2)).unwrap();
        h.read_exact(&mut b).unwrap();
        assert_eq!(&b, &want[7..10]);
        h.seek(SeekFrom::End(-18)).unwrap();
        h.read_exact(&mut b).unwrap();
        assert_eq!(&b, &want[22..25]);
        h.seek(SeekFrom::Start(0)).unwrap();
        let mut all = vec![0u8; 40];
        h.read_exact(&mut all).unwrap();
        assert_eq!(all, want);
    }
}
