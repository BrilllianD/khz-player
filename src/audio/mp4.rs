//! Hides the non-audio tracks of an mp4 from Symphonia. Its mp4 reader seeks every track on
//! each seek and fails the whole seek when a shorter track (chapters, video) has no sample at
//! the target, so the `trak` boxes of such tracks are served as `free` boxes, which it skips.

use std::io::{Read, Seek, SeekFrom};

use symphonia::core::io::MediaSource;

const FREE: &[u8; 4] = b"free";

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
