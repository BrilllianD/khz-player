//! The segment title of a Matroska file. symphonia parses `Segment/Info/Title` but keeps it
//! private, and lofty does not read Matroska, so this walks the few EBML elements that lead to it.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

const EBML: u32 = 0x1A45_DFA3;
const SEGMENT: u32 = 0x1853_8067;
const SEEK_HEAD: u32 = 0x114D_9B74;
const SEEK: u32 = 0x4DBB;
const SEEK_ID: u32 = 0x53AB;
const SEEK_POSITION: u32 = 0x53AC;
const INFO: u32 = 0x1549_A966;
const TITLE: u32 = 0x7BA9;
const CLUSTER: u32 = 0x1F43_B675;

/// Element headers read from one file, at most.
const MAX_ELEMENTS: usize = 512;
/// Longest title that is read, in bytes.
const MAX_TITLE: u64 = 4096;

/// Segment title of the Matroska file at `path`, NUL padding removed. Blocking file I/O.
pub(super) fn title(path: &Path) -> Option<String> {
    // Checked before the open, which would wait for a writer on a FIFO.
    if !std::fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let mut file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    segment_title(&mut file, len)
}

fn segment_title<R: Read + Seek>(r: &mut R, len: u64) -> Option<String> {
    let mut walk = Walk {
        r,
        left: MAX_ELEMENTS,
    };
    let mut pos = 0;
    if walk.child(&mut pos, len)?.id != EBML {
        return None;
    }
    let segment = walk.header(pos, len)?;
    if segment.id != SEGMENT {
        return None;
    }
    let start = segment.data;
    let end = segment
        .size
        .map_or(len, |size| start.saturating_add(size).min(len));
    let mut seek_head_seen = false;
    let mut info_at = None;
    let mut pos = start;
    while let Some(e) = walk.child(&mut pos, end) {
        match e.id {
            INFO => return walk.title_in(&e, end),
            SEEK_HEAD if !seek_head_seen => {
                seek_head_seen = true;
                info_at = walk.info_position(&e, end);
            }
            CLUSTER => break,
            _ => {}
        }
    }
    // `Info` behind the clusters: one jump to where the `SeekHead` says it is.
    let at = start.checked_add(info_at?)?;
    let info = walk.child(&mut { at }, end)?;
    if info.id != INFO {
        return None;
    }
    walk.title_in(&info, end)
}

/// An element header. `size` is `None` for the "unknown" size.
struct Header {
    id: u32,
    data: u64,
    size: Option<u64>,
}

/// An element of known size.
struct Element {
    id: u32,
    data: u64,
    size: u64,
}

struct Walk<'a, R> {
    r: &'a mut R,
    /// Element headers that may still be read.
    left: usize,
}

impl<R: Read + Seek> Walk<'_, R> {
    fn header(&mut self, pos: u64, end: u64) -> Option<Header> {
        self.left = self.left.checked_sub(1)?;
        let mut buf = [0; 12];
        let n = end.checked_sub(pos)?.min(12) as usize;
        self.r.seek(SeekFrom::Start(pos)).ok()?;
        self.r.read_exact(&mut buf[..n]).ok()?;
        let (id, id_len) = vint(&buf[..n], 4)?;
        let (size, size_len) = vint(&buf[id_len..n], 8)?;
        // The marker bit is part of an ID, but not of a size.
        let value_bits = (1u64 << (7 * size_len)) - 1;
        let size = size & value_bits;
        Some(Header {
            id: u32::try_from(id).ok()?,
            data: pos.checked_add((id_len + size_len) as u64)?,
            size: (size != value_bits).then_some(size),
        })
    }

    /// The element at `pos`, which moves past it. `None` at `end`, at an invalid header and at
    /// an element of unknown size.
    fn child(&mut self, pos: &mut u64, end: u64) -> Option<Element> {
        let h = self.header(*pos, end)?;
        let size = h.size?;
        *pos = h.data.checked_add(size)?;
        Some(Element {
            id: h.id,
            data: h.data,
            size,
        })
    }

    /// The payload of `e`, when it lies before `end` and has at most `max` bytes.
    fn payload(&mut self, e: &Element, end: u64, max: u64) -> Option<Vec<u8>> {
        if e.size > max || e.data.checked_add(e.size)? > end {
            return None;
        }
        let mut buf = vec![0; e.size as usize];
        self.r.seek(SeekFrom::Start(e.data)).ok()?;
        self.r.read_exact(&mut buf).ok()?;
        Some(buf)
    }

    /// Where `seek_head` says `Info` starts, counted from the Segment data.
    fn info_position(&mut self, seek_head: &Element, end: u64) -> Option<u64> {
        let end = seek_head.data.saturating_add(seek_head.size).min(end);
        let mut pos = seek_head.data;
        while let Some(seek) = self.child(&mut pos, end) {
            if seek.id != SEEK {
                continue;
            }
            let seek_end = seek.data.saturating_add(seek.size).min(end);
            let mut pos = seek.data;
            let (mut is_info, mut position) = (false, None);
            while let Some(e) = self.child(&mut pos, seek_end) {
                match e.id {
                    SEEK_ID => {
                        is_info = self
                            .payload(&e, seek_end, 8)
                            .is_some_and(|id| id == INFO.to_be_bytes());
                    }
                    SEEK_POSITION => {
                        position = self
                            .payload(&e, seek_end, 8)
                            .filter(|p| !p.is_empty())
                            .map(|p| p.iter().fold(0, |n, &b| n << 8 | u64::from(b)));
                    }
                    _ => {}
                }
            }
            if is_info && position.is_some() {
                return position;
            }
        }
        None
    }

    fn title_in(&mut self, info: &Element, end: u64) -> Option<String> {
        let end = info.data.saturating_add(info.size).min(end);
        let mut pos = info.data;
        while let Some(e) = self.child(&mut pos, end) {
            if e.id != TITLE {
                continue;
            }
            let mut bytes = self.payload(&e, end, MAX_TITLE)?;
            if let Some(nul) = bytes.iter().position(|&b| b == 0) {
                bytes.truncate(nul);
            }
            return String::from_utf8(bytes)
                .ok()
                .filter(|t| !t.trim().is_empty());
        }
        None
    }
}

/// A variable-length number of at most `max` bytes, marker bit kept, and its length.
fn vint(buf: &[u8], max: usize) -> Option<(u64, usize)> {
    let len = buf.first()?.leading_zeros() as usize + 1;
    // A first byte of 0 gives 9.
    if len > max {
        return None;
    }
    let bytes = buf.get(..len)?;
    Some((bytes.iter().fold(0, |n, &b| n << 8 | u64::from(b)), len))
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    const VOID: [u8; 2] = [0xEC, 0x80];

    struct Counted {
        inner: Cursor<Vec<u8>>,
        read: usize,
    }

    impl Read for Counted {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = self.inner.read(buf)?;
            self.read += n;
            Ok(n)
        }
    }

    impl Seek for Counted {
        fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
            self.inner.seek(pos)
        }
    }

    /// `segment_title` of `bytes`, which may read 16 KiB of them at most.
    fn read(bytes: &[u8]) -> Option<String> {
        let mut r = Counted {
            inner: Cursor::new(bytes.to_vec()),
            read: 0,
        };
        let title = segment_title(&mut r, bytes.len() as u64);
        assert!(r.read <= 16 * 1024, "read {} bytes", r.read);
        title
    }

    fn id_bytes(id: u32) -> Vec<u8> {
        id.to_be_bytes()[id.leading_zeros() as usize / 8..].to_vec()
    }

    /// An element with an 8-byte size.
    fn el(id: u32, body: &[u8]) -> Vec<u8> {
        let mut out = id_bytes(id);
        out.extend((body.len() as u64 | 1 << 56).to_be_bytes());
        out.extend(body);
        out
    }

    fn header() -> Vec<u8> {
        el(EBML, &[])
    }

    fn file(children: &[Vec<u8>]) -> Vec<u8> {
        [header(), el(SEGMENT, &children.concat())].concat()
    }

    fn info(title: &[u8]) -> Vec<u8> {
        el(INFO, &el(TITLE, title))
    }

    fn seek_head(position: u64) -> Vec<u8> {
        let other = [el(SEEK_ID, &CLUSTER.to_be_bytes()), el(SEEK_POSITION, &[0])].concat();
        let info = [
            el(SEEK_ID, &INFO.to_be_bytes()),
            el(SEEK_POSITION, &position.to_be_bytes()),
        ]
        .concat();
        el(SEEK_HEAD, &[el(SEEK, &other), el(SEEK, &info)].concat())
    }

    /// `SeekHead`, `Cluster`, then `Info`, which only the `SeekHead` leads to.
    fn info_last(title: &[u8]) -> Vec<u8> {
        let cluster = el(CLUSTER, &[0; 64]);
        let at = seek_head(0).len() + cluster.len();
        file(&[seek_head(at as u64), cluster, info(title)])
    }

    #[test]
    fn title_of_the_info_element() {
        assert_eq!(read(&file(&[info(b"Clip")])).as_deref(), Some("Clip"));
        let other = el(INFO, &[el(0x4D80, b"muxer"), el(TITLE, b"Clip")].concat());
        let file = file(&[VOID.to_vec(), other]);
        assert_eq!(read(&file).as_deref(), Some("Clip"));
    }

    #[test]
    fn unusable_titles_give_none() {
        assert_eq!(read(&file(&[el(INFO, &el(0x4D80, b"muxer"))])), None);
        for title in [&b""[..], b"   ", b"\0\0\0", b"ab\xff"] {
            assert_eq!(read(&file(&[info(title)])), None, "{title:?}");
        }
        assert_eq!(read(&file(&[info(&[b'a'; 4097])])), None);
        assert!(read(&file(&[info(&[b'a'; 4096])])).is_some());
        let padded = file(&[info(b"Clip\0\0junk")]);
        assert_eq!(read(&padded).as_deref(), Some("Clip"));
    }

    #[test]
    fn unknown_sizes() {
        for size in [
            &[0xFF][..],
            &[0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF],
        ] {
            // `Info` lies beyond what either form would give if it were read as a number.
            let padding = el(0xEC, &[0; 200]);
            let head = [header(), id_bytes(SEGMENT), size.to_vec()].concat();
            let file = [head, padding, info(b"Clip")].concat();
            assert_eq!(read(&file).as_deref(), Some("Clip"), "{size:x?}");
        }
        // Where an unknown element ends is not known, so nothing behind it is read.
        let unknown = [&id_bytes(CLUSTER)[..], &[0xFF]].concat();
        assert_eq!(read(&file(&[unknown, info(b"Clip")])), None);
    }

    #[test]
    fn info_behind_the_clusters_is_found_through_the_seek_head() {
        assert_eq!(read(&info_last(b"Clip")).as_deref(), Some("Clip"));
        let cluster = el(CLUSTER, &[]);
        // Past the end, at another element, and overflowing.
        for position in [10_000, seek_head(0).len() as u64, u64::MAX] {
            let file = file(&[seek_head(position), cluster.clone(), info(b"Clip")]);
            assert_eq!(read(&file), None, "{position}");
        }
    }

    #[test]
    fn cut_file_gives_a_whole_title_only() {
        let whole = file(&[info(b"Clip"), el(CLUSTER, &[0; 64])]);
        let title_end = whole.windows(4).position(|w| w == b"Clip").unwrap() + 4;
        assert_eq!(read(&whole[..title_end]).as_deref(), Some("Clip"));
        assert_eq!(read(&whole[..title_end - 1]), None);
    }

    #[test]
    fn garbage_gives_none() {
        for bytes in [&b""[..], b"not a video", &[0; 4096], &[0xFF; 4096]] {
            assert_eq!(read(bytes), None);
        }
    }

    #[test]
    fn walk_stops_after_too_many_elements() {
        let file = file(&[VOID.repeat(100_000), info(b"Clip")]);
        assert_eq!(read(&file), None);
    }

    #[test]
    fn damaged_matroska_never_panics() {
        let whole = info_last(b"Clip");
        for cut in 0..=whole.len() {
            read(&whole[..cut]);
        }
        for i in 0..whole.len() {
            for byte in [0x00, 0x7F, 0xFF] {
                let mut damaged = whole.clone();
                damaged[i] = byte;
                read(&damaged);
            }
        }
    }

    #[test]
    fn fifo_is_not_opened() {
        let dir = crate::config::test_dir("matroska-fifo");
        let fifo = dir.join("pipe.mkv");
        let made = std::process::Command::new("mkfifo").arg(&fifo).status();
        assert!(made.is_ok_and(|s| s.success()));
        assert_eq!(title(&fifo), None);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
