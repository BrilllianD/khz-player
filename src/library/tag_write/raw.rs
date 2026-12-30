//! Lists the tag items of a file and the byte ranges outside its tag, without lofty: what lofty
//! skips, merges or drops must still be seen by the check.
//!
//! An item is in a canonical form, in which only these differences are lost: text encoding, byte
//! order mark and closing NUL; 2.2 frame ids as 2.3 ids; `TYER`+`TDAT`+`TIME` and `TDRC` as one
//! date, `TORY` as `TDOR`, `IPLS` as `TIPL`; `image/jpg` as `image/jpeg`; the case of Vorbis
//! keys; the width of an MP4 integer; what follows the numbers of `trkn` and `disk`.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::ops::Range;

use lofty::file::FileType;

/// One frame, comment or atom.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::library) struct Item {
    /// A frame id, an upper case comment key or an atom name.
    pub key: String,
    pub value: Vec<u8>,
    /// The status flags of an ID3v2 frame.
    pub status: u64,
}

#[derive(Debug, Default)]
pub(in crate::library) struct Listing {
    pub items: Vec<Item>,
    /// Every byte range outside the tag, in the order of the file.
    pub rest: Vec<Range<u64>>,
    /// MP4: the chunk offsets, counted from the first `mdat`. FLAC: the types of the blocks in
    /// `rest`, whose headers are not in it as they say which block is the last one.
    pub offsets: Vec<u64>,
    /// The version of the ID3v2 tag that is edited.
    pub id3_version: Option<u8>,
    /// The ID3v2 tag holds a frame that only version 2.4 has.
    pub v24_only: bool,
    /// The file has the tag that is edited.
    pub tagged: bool,
}

type Result<T> = std::result::Result<T, String>;

/// A file and its length, against which every size is held before anything is allocated.
struct Source<'a> {
    file: &'a mut File,
    len: u64,
}

impl Source<'_> {
    fn read(&mut self, pos: u64, n: u64) -> Result<Vec<u8>> {
        if pos.checked_add(n).is_none_or(|end| end > self.len) {
            return Err("a length goes past the end of the file".into());
        }
        let mut buf = vec![0; usize::try_from(n).map_err(|e| e.to_string())?];
        self.file
            .seek(SeekFrom::Start(pos))
            .and_then(|_| self.file.read_exact(&mut buf))
            .map_err(|e| e.to_string())?;
        Ok(buf)
    }
}

pub(in crate::library) fn list(file: &mut File, kind: FileType) -> Result<Listing> {
    let len = file.metadata().map_err(|e| e.to_string())?.len();
    let mut src = Source { file, len };
    let mut out = Listing::default();
    match kind {
        FileType::Mpeg | FileType::Aac => {
            let end = id3_in_front(&mut src, &mut out)?;
            out.tagged = end > 0;
            out.rest.push(end..len);
        }
        FileType::Wav => chunks(&mut src, &mut out, b"RIFF", &[b"WAVE"])?,
        FileType::Aiff => chunks(&mut src, &mut out, b"FORM", &[b"AIFF", b"AIFC"])?,
        FileType::Flac => flac(&mut src, &mut out)?,
        FileType::Vorbis | FileType::Opus => ogg(&mut src, &mut out)?,
        FileType::Mp4 => mp4(&mut src, &mut out)?,
        _ => return Err("this format has no reader".into()),
    }
    Ok(out)
}

/// The big-endian number in `bytes`.
fn be(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0, |a, &b| a << 8 | u64::from(b))
}

fn le32(bytes: &[u8]) -> u64 {
    be(&bytes.iter().rev().copied().collect::<Vec<_>>())
}

fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| char::from(b)).collect()
}

fn item(key: impl Into<String>, value: impl Into<Vec<u8>>) -> Item {
    Item {
        key: key.into(),
        value: value.into(),
        status: 0,
    }
}

fn mime(mime: &[u8]) -> &[u8] {
    if mime.eq_ignore_ascii_case(b"image/jpg") {
        b"image/jpeg"
    } else {
        mime
    }
}

// ID3v2

fn syncsafe(bytes: &[u8]) -> Result<u64> {
    if bytes.iter().any(|&b| b & 0x80 != 0) {
        return Err("an ID3v2 size is not syncsafe".into());
    }
    Ok(bytes.iter().fold(0, |a, &b| a << 7 | u64::from(b)))
}

fn without_unsync(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut after_ff = false;
    for &b in bytes {
        if !(after_ff && b == 0) {
            out.push(b);
        }
        after_ff = b == 0xff;
    }
    out
}

/// The tag at the start of the file, if there is one; returns where it ends.
fn id3_in_front(src: &mut Source, out: &mut Listing) -> Result<u64> {
    if src.len < 10 || src.read(0, 3)? != b"ID3" {
        return Ok(0);
    }
    let size = id3_size(src, 0)?;
    let tag = src.read(0, size)?;
    id3(&tag, out)?;
    Ok(size)
}

/// The size of the whole tag whose header is at `pos`.
fn id3_size(src: &mut Source, pos: u64) -> Result<u64> {
    let h = src.read(pos, 10)?;
    let footer = if h[3] == 4 && h[5] & 0x10 != 0 { 10 } else { 0 };
    Ok(10 + syncsafe(&h[6..10])? + footer)
}

/// The ids of version 2.2 and what they are in version 2.3.
const V22: &[(&str, &str)] = &[
    ("BUF", "RBUF"),
    ("CNT", "PCNT"),
    ("COM", "COMM"),
    ("CRA", "AENC"),
    ("ETC", "ETCO"),
    ("GEO", "GEOB"),
    ("IPL", "IPLS"),
    ("MCI", "MCDI"),
    ("MLL", "MLLT"),
    ("PIC", "APIC"),
    ("POP", "POPM"),
    ("REV", "RVRB"),
    ("SLT", "SYLT"),
    ("STC", "SYTC"),
    ("TAL", "TALB"),
    ("TBP", "TBPM"),
    ("TCM", "TCOM"),
    ("TCO", "TCON"),
    ("TCP", "TCMP"),
    ("TCR", "TCOP"),
    ("TDA", "TDAT"),
    ("TDY", "TDLY"),
    ("TEN", "TENC"),
    ("TFT", "TFLT"),
    ("TIM", "TIME"),
    ("TKE", "TKEY"),
    ("TLA", "TLAN"),
    ("TLE", "TLEN"),
    ("TMT", "TMED"),
    ("TOA", "TOPE"),
    ("TOF", "TOFN"),
    ("TOL", "TOLY"),
    ("TOR", "TORY"),
    ("TOT", "TOAL"),
    ("TP1", "TPE1"),
    ("TP2", "TPE2"),
    ("TP3", "TPE3"),
    ("TP4", "TPE4"),
    ("TPA", "TPOS"),
    ("TPB", "TPUB"),
    ("TRC", "TSRC"),
    ("TRK", "TRCK"),
    ("TS2", "TSO2"),
    ("TSA", "TSOA"),
    ("TSC", "TSOC"),
    ("TSP", "TSOP"),
    ("TSS", "TSSE"),
    ("TST", "TSOT"),
    ("TT1", "TIT1"),
    ("TT2", "TIT2"),
    ("TT3", "TIT3"),
    ("TXT", "TEXT"),
    ("TXX", "TXXX"),
    ("TYE", "TYER"),
    ("UFI", "UFID"),
    ("ULT", "USLT"),
    ("WAF", "WOAF"),
    ("WAR", "WOAR"),
    ("WAS", "WOAS"),
    ("WCM", "WCOM"),
    ("WCP", "WCOP"),
    ("WPB", "WPUB"),
    ("WXX", "WXXX"),
];

/// Frames that make a tag of an older version be written as 2.4.
const V24: &[&str] = &[
    "ASPI", "EQU2", "RVA2", "SEEK", "SIGN", "TDEN", "TDRL", "TDTG", "TMOO", "TPRO", "TSOA", "TSOP",
    "TSOT", "TSST", "TDRC", "TDOR", "TIPL", "TMCL",
];

/// A whole tag, header included.
fn id3(tag: &[u8], out: &mut Listing) -> Result<()> {
    if tag.len() < 10 || &tag[..3] != b"ID3" {
        return Err("an ID3v2 tag has no header".into());
    }
    let (version, flags) = (tag[3], tag[5]);
    let known = match version {
        2 => 0x80,
        3 => 0xe0,
        4 => 0xf0,
        _ => return Err(format!("ID3v2.{version} is unknown")),
    };
    if flags & !known != 0 {
        return Err("unknown or compressed ID3v2 tag".into());
    }
    let size = usize::try_from(syncsafe(&tag[6..10])?).map_err(|e| e.to_string())?;
    let body = tag.get(10..10 + size).ok_or("an ID3v2 tag is cut off")?;
    let body = if version < 4 && flags & 0x80 != 0 {
        without_unsync(body)
    } else {
        body.to_vec()
    };
    let mut p = 0;
    if version > 2 && flags & 0x40 != 0 {
        let size = body.get(..4).ok_or("an extended header is cut off")?;
        let size = if version == 3 {
            be(size) + 4
        } else {
            syncsafe(size)?
        };
        p = usize::try_from(size).map_err(|e| e.to_string())?;
        if p > body.len() {
            return Err("an extended header is cut off".into());
        }
    }
    out.id3_version = Some(version);
    let header = if version == 2 { 6 } else { 10 };
    let mut dates: Vec<(&'static str, String)> = Vec::new();
    while p + header <= body.len() && body[p] != 0 {
        let h = &body[p..p + header];
        let id_len = if version == 2 { 3 } else { 4 };
        if !h[..id_len]
            .iter()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        {
            return Err("a frame id is not valid".into());
        }
        let id = latin1(&h[..id_len]);
        let (n, frame_flags) = match version {
            2 => (be(&h[3..6]), 0),
            3 => (be(&h[4..8]), be(&h[8..10])),
            _ => (syncsafe(&h[4..8])?, be(&h[8..10])),
        };
        // Compression, encryption, grouping and a data length change what the content means.
        let (form, status) = match version {
            3 => (frame_flags & 0x00ff, (frame_flags >> 8 & 0xe0) >> 1),
            4 => (frame_flags & 0x00fd, frame_flags >> 8 & 0x70),
            _ => (0, 0),
        };
        if form != 0 {
            return Err(format!("frame {id} has flags that are not supported"));
        }
        let n = usize::try_from(n).map_err(|e| e.to_string())?;
        if n == 0 {
            return Err(format!("frame {id} is empty"));
        }
        let content = body
            .get(p + header..)
            .and_then(|b| b.get(..n))
            .ok_or_else(|| format!("frame {id} is cut off"))?;
        p += header + n;
        let content = if version == 4 && (flags & 0x80 != 0 || frame_flags & 2 != 0) {
            without_unsync(content)
        } else {
            content.to_vec()
        };
        let id = match version {
            2 => V22
                .iter()
                .find(|(old, _)| *old == id)
                .map_or(id.as_str(), |(_, new)| new)
                .to_string(),
            _ => id,
        };
        out.v24_only |= version < 4 && V24.contains(&id.as_str());
        let (key, value) = frame(&id, version, &content)?;
        if status == 0
            && let Some(part) = ["TYER", "TDAT", "TIME", "TDRC"]
                .into_iter()
                .find(|d| *d == key)
        {
            dates.push((part, latin1(&value)));
            continue;
        }
        out.items.push(Item { key, value, status });
    }
    if body[p..].iter().any(|&b| b != 0) {
        return Err("an ID3v2 tag has bytes that are no frame".into());
    }
    date(dates, out);
    Ok(())
}

/// One item `date` from the frames of a date, as far as they are well formed.
fn date(mut dates: Vec<(&'static str, String)>, out: &mut Listing) {
    // The two numbers of `TDAT` (day, month) or `TIME` (hour, minute).
    let pair = |s: &str, first: u32, second: u32| {
        let digits = s.len() == 4 && s.bytes().all(|b| b.is_ascii_digit());
        let (a, b) = (s.get(..2)?.parse().ok()?, s.get(2..)?.parse().ok()?);
        (digits && (first..=31).contains(&a) && (second..=59).contains(&b)).then_some((a, b))
    };
    let count = |part| dates.iter().filter(|(p, _)| *p == part).count();
    let year = |s: &str| s.len() == 4 && s.bytes().all(|b| b.is_ascii_digit());
    if count("TDRC") == 1 && dates.len() == 1 {
        let (_, value) = dates.remove(0);
        out.items.push(item("date", value));
        return;
    }
    if count("TDRC") == 0
        && count("TYER") == 1
        && count("TDAT") <= 1
        && count("TIME") <= 1
        && let Some(i) = dates.iter().position(|(p, v)| *p == "TYER" && year(v))
    {
        let mut full = dates.remove(i).1;
        let day = dates.iter().position(|(p, v)| {
            *p == "TDAT" && pair(v, 1, 1).is_some_and(|(_, month): (u32, u32)| month <= 12)
        });
        if let Some(i) = day {
            let (d, m): (u32, u32) = pair(&dates.remove(i).1, 1, 1).unwrap_or_default();
            full = format!("{full}-{m:02}-{d:02}");
            let time = dates.iter().position(|(p, v)| {
                *p == "TIME" && pair(v, 0, 0).is_some_and(|(hour, _): (u32, u32)| hour < 24)
            });
            if let Some(i) = time {
                let (h, m): (u32, u32) = pair(&dates.remove(i).1, 0, 0).unwrap_or_default();
                full = format!("{full}T{h:02}:{m:02}");
            }
        }
        out.items.push(item("date", full));
    }
    out.items
        .extend(dates.into_iter().map(|(part, value)| item(part, value)));
}

/// The first string of `bytes` in `encoding` and what follows its terminator, if it has one.
fn terminated(encoding: u8, bytes: &[u8]) -> (&[u8], Option<&[u8]>) {
    let end = if matches!(encoding, 1 | 2) {
        bytes
            .as_chunks::<2>()
            .0
            .iter()
            .position(|&c| c == [0, 0])
            .map(|i| (i * 2, i * 2 + 2))
    } else {
        bytes.iter().position(|&b| b == 0).map(|i| (i, i + 1))
    };
    match end {
        Some((end, next)) => (&bytes[..end], Some(&bytes[next..])),
        None => (bytes, None),
    }
}

/// The strings of `bytes` in UTF-8, joined with NUL, without closing NULs.
fn text(encoding: u8, mut bytes: &[u8]) -> Result<Vec<u8>> {
    let bad = || "a text is not valid in its encoding".to_string();
    let mut strings = Vec::new();
    let mut little = None;
    loop {
        let (mut one, after) = terminated(encoding, bytes);
        strings.push(match encoding {
            0 => latin1(one),
            1 | 2 => {
                if encoding == 1 {
                    match one {
                        [0xff, 0xfe, tail @ ..] => (little, one) = (Some(true), tail),
                        [0xfe, 0xff, tail @ ..] => (little, one) = (Some(false), tail),
                        _ => {}
                    }
                } else {
                    little = Some(false);
                }
                if one.len() % 2 != 0 || (!one.is_empty() && little.is_none()) {
                    return Err(bad());
                }
                let units = one.as_chunks::<2>().0.iter().map(|&c| match little {
                    Some(true) => u16::from_le_bytes(c),
                    _ => u16::from_be_bytes(c),
                });
                char::decode_utf16(units)
                    .collect::<std::result::Result<_, _>>()
                    .map_err(|_| bad())?
            }
            3 => std::str::from_utf8(one).map_err(|_| bad())?.to_string(),
            _ => return Err(bad()),
        });
        match after {
            Some(after) if !after.is_empty() => bytes = after,
            _ => break,
        }
    }
    while strings.last().is_some_and(String::is_empty) {
        strings.pop();
    }
    Ok(strings.join("\0").into_bytes())
}

/// Key and canonical value of one frame.
fn frame(id: &str, version: u8, c: &[u8]) -> Result<(String, Vec<u8>)> {
    let cut = || format!("frame {id} is cut off");
    let key = match id {
        "TORY" => "TDOR",
        "IPLS" => "TIPL",
        _ => id,
    };
    let (&encoding, after) = c.split_first().ok_or_else(cut)?;
    let value = match id {
        "TXXX" => {
            let value = text(encoding, after)?;
            let description = value.split(|&b| b == 0).next().unwrap_or_default();
            let description = String::from_utf8_lossy(description).to_ascii_uppercase();
            return Ok((format!("TXXX:{description}"), value));
        }
        "WXXX" => {
            let (description, url) = terminated(encoding, after);
            let mut value = text(encoding, description)?;
            value.push(0);
            value.extend(text(0, url.ok_or_else(cut)?)?);
            value
        }
        "COMM" | "USLT" => {
            let (language, rest) = after.split_at_checked(3).ok_or_else(cut)?;
            let mut value = language.to_vec();
            value.extend(text(encoding, rest)?);
            value
        }
        "APIC" => {
            let (kind, after) = if version == 2 {
                let (format, after) = after.split_at_checked(3).ok_or_else(cut)?;
                let kind: &[u8] = match format {
                    b"PNG" => b"image/png",
                    b"JPG" => b"image/jpeg",
                    _ => format,
                };
                (kind, after)
            } else {
                let (kind, after) = terminated(0, after);
                (mime(kind), after.ok_or_else(cut)?)
            };
            let (&picture_type, after) = after.split_first().ok_or_else(cut)?;
            let (description, data) = terminated(encoding, after);
            let mut value = kind.to_vec();
            value.extend([0, picture_type]);
            value.extend(text(encoding, description)?);
            value.push(0);
            value.extend(data.ok_or_else(cut)?);
            value
        }
        _ if id.starts_with('T') || id == "IPLS" => text(encoding, after)?,
        _ => c.to_vec(),
    };
    Ok((key.to_string(), value))
}

// RIFF and AIFF

fn chunks(src: &mut Source, out: &mut Listing, magic: &[u8], forms: &[&[u8]]) -> Result<()> {
    let head = src.read(0, 12)?;
    if &head[..4] != magic || !forms.iter().any(|f| *f == &head[8..]) {
        return Err("this is not the container of the extension".into());
    }
    let little = magic == b"RIFF";
    let number = |b: &[u8]| if little { le32(b) } else { be(b) };
    if number(&head[4..8]) + 8 != src.len {
        return Err("the size of the container is not that of the file".into());
    }
    // The size changes with the tag.
    out.rest.extend([0..4, 8..12]);
    let mut p = 12;
    while p + 8 <= src.len {
        let h = src.read(p, 8)?;
        let n = number(&h[4..]);
        if n > src.len - p - 8 {
            return Err("a chunk goes past the end of the file".into());
        }
        let end = (p + 8 + n + (n & 1)).min(src.len);
        if h[..4].eq_ignore_ascii_case(b"ID3 ") {
            let tag = src.read(p + 8, n)?;
            id3(&tag, out)?;
            // The whole chunk is replaced, and only the tag at its start is listed.
            let footer = if tag[3] == 4 && tag[5] & 0x10 != 0 {
                10
            } else {
                0
            };
            let used = 10 + syncsafe(&tag[6..10])? + footer;
            if tag.iter().skip(used as usize).any(|&b| b != 0) {
                return Err("an ID3v2 chunk has bytes behind its tag".into());
            }
            out.tagged = true;
        } else {
            out.rest.push(p..end);
        }
        p = end;
    }
    if p < src.len {
        out.rest.push(p..src.len);
    }
    Ok(())
}

// Vorbis comments, FLAC and Ogg

/// The vendor and the comments at the start of `b`; returns how many bytes they take.
fn comments(b: &[u8], out: &mut Listing) -> Result<usize> {
    let mut p = 0;
    let mut take = |n: u64| {
        let n = usize::try_from(n).ok();
        let part = n.and_then(|n| b.get(p..)?.get(..n));
        p += part.map_or(0, <[u8]>::len);
        part.ok_or("the comments are cut off")
    };
    let n = le32(take(4)?);
    out.items.push(item("vendor", take(n)?));
    for _ in 0..le32(take(4)?) {
        let n = le32(take(4)?);
        let comment = take(n)?;
        out.items
            .push(match comment.iter().position(|&c| c == b'=') {
                Some(i) => item(
                    String::from_utf8_lossy(&comment[..i]).to_ascii_uppercase(),
                    &comment[i + 1..],
                ),
                None => item("(no =)", comment),
            });
    }
    Ok(p)
}

/// A FLAC picture block, its MIME type made canonical.
fn picture(b: &[u8]) -> Vec<u8> {
    let parts = || {
        let kind = b.get(..4)?;
        let n = usize::try_from(be(b.get(4..8)?)).ok()?;
        let name = b.get(8..)?.get(..n)?;
        Some((kind, name, &b[8 + n..]))
    };
    match parts() {
        Some((kind, name, rest)) if mime(name) != name => {
            let name = mime(name);
            [kind, &(name.len() as u32).to_be_bytes(), name, rest].concat()
        }
        _ => b.to_vec(),
    }
}

fn flac(src: &mut Source, out: &mut Listing) -> Result<()> {
    let mut p = 0;
    if src.len >= 10 && src.read(0, 3)? == b"ID3" {
        p = id3_size(src, 0)?;
        if p > src.len {
            return Err("an ID3v2 tag is cut off".into());
        }
        out.rest.push(0..p);
    }
    if src.read(p, 4)? != b"fLaC" {
        return Err("this is not a FLAC stream".into());
    }
    out.rest.push(p..p + 4);
    p += 4;
    loop {
        let h = src.read(p, 4)?;
        let (kind, n) = (h[0] & 0x7f, be(&h[1..]));
        match kind {
            4 => {
                let block = src.read(p + 4, n)?;
                let used = comments(&block, out)?;
                if block[used..].iter().any(|&b| b != 0) {
                    return Err("a FLAC comment block has bytes behind its comments".into());
                }
                out.tagged = true;
            }
            6 => {
                let block = src.read(p + 4, n)?;
                out.items.push(item("PICTURE", picture(&block)));
            }
            1 => {}
            127 => return Err("a FLAC block is not valid".into()),
            _ => {
                if n > src.len - p - 4 {
                    return Err("a FLAC block is cut off".into());
                }
                out.offsets.push(u64::from(kind));
                out.rest.push(p + 1..p + 4 + n);
            }
        }
        p += 4 + n;
        if p > src.len {
            return Err("a FLAC block is cut off".into());
        }
        if h[0] & 0x80 != 0 {
            break;
        }
    }
    out.rest.push(p..src.len);
    Ok(())
}

/// Vorbis and Opus: one stream, its pages unbroken from the first byte to the last.
fn ogg(src: &mut Source, out: &mut Listing) -> Result<()> {
    let mut p = 0;
    let mut serial = None;
    let mut number: Option<u32> = None;
    let mut packets: Vec<Vec<u8>> = Vec::new();
    let mut packet = Vec::new();
    // Known once the first packet is complete.
    let mut headers = usize::MAX;
    while p < src.len {
        let h = src.read(p, 27)?;
        if &h[..4] != b"OggS" || h[4] != 0 {
            return Err("the chain of Ogg pages is broken".into());
        }
        let segments = src.read(p + 27, u64::from(h[26]))?;
        let body = p + 27 + segments.len() as u64;
        let size: u64 = segments.iter().map(|&s| u64::from(s)).sum();
        if body + size > src.len {
            return Err("an Ogg page is cut off".into());
        }
        if *serial.get_or_insert_with(|| h[14..18].to_vec()) != h[14..18] {
            return Err("the file has more than one Ogg stream".into());
        }
        // lofty numbers the pages anew, which would hide that one was lost.
        let this = le32(&h[18..22]) as u32;
        if number.is_some_and(|n| n.wrapping_add(1) != this) {
            return Err("an Ogg page number is missing or repeated".into());
        }
        number = Some(this);
        if packets.len() < headers {
            let data = src.read(body, size)?;
            let mut q = 0;
            for &s in &segments {
                if packets.len() >= headers {
                    return Err("sound shares a page with the Ogg headers".into());
                }
                packet.extend_from_slice(&data[q..q + usize::from(s)]);
                q += usize::from(s);
                if s < 255 {
                    packets.push(std::mem::take(&mut packet));
                    if packets.len() == 1 {
                        headers = if packets[0].starts_with(b"\x01vorbis") {
                            3
                        } else if packets[0].starts_with(b"OpusHead") {
                            2
                        } else {
                            return Err("this is neither Vorbis nor Opus".into());
                        };
                    }
                }
            }
        } else {
            // Not the page number and the checksum: the number of header pages may change.
            out.rest.push(p + 4..p + 18);
            out.rest.push(p + 26..body + size);
        }
        p = body + size;
    }
    if packets.len() < headers {
        return Err("the Ogg headers are cut off".into());
    }
    let comment = &packets[1];
    out.tagged = true;
    out.items.push(item("ogg:id", packets[0].as_slice()));
    if headers == 3 {
        let body = comment
            .strip_prefix(b"\x03vorbis")
            .ok_or("there are no Vorbis comments")?;
        let used = comments(body, out)?;
        // The framing bit, then nothing but zeros.
        let mut tail = body[used..].iter();
        if tail.next().is_some_and(|&b| b & !1 != 0) || tail.any(|&b| b != 0) {
            return Err("the Vorbis comment packet has bytes behind its comments".into());
        }
        out.items.push(item("ogg:setup", packets[2].as_slice()));
    } else {
        let body = comment
            .strip_prefix(b"OpusTags")
            .ok_or("there are no Opus comments")?;
        let used = comments(body, out)?;
        // Data after the comments is to be kept when its first bit is set; else it is padding.
        if body.get(used).is_some_and(|b| b & 1 != 0) {
            out.items.push(item("opus:tail", &body[used..]));
        }
    }
    Ok(())
}

// MP4

/// The name, the start of the content and the end of the box at `p`, within `end`.
fn box_at(src: &mut Source, p: u64, end: u64) -> Result<([u8; 4], u64, u64)> {
    let h = src.read(p, 8)?;
    let name = [h[4], h[5], h[6], h[7]];
    let (size, header) = match be(&h[..4]) {
        0 => (end - p, 8),
        1 => (be(&src.read(p + 8, 8)?), 16),
        n => (n, 8),
    };
    if size < header || size > end - p {
        return Err("a box has a wrong size".into());
    }
    Ok((name, p + header, p + size))
}

fn mp4(src: &mut Source, out: &mut Listing) -> Result<()> {
    let len = src.len;
    let mut p = 0;
    let (mut mdat, mut moov) = (None, false);
    while p + 8 <= len {
        let (name, body, end) = box_at(src, p, len)?;
        match &name {
            b"moov" if moov => return Err("the file has two moov boxes".into()),
            b"moov" => {
                moov = true;
                boxes(src, body, end, b"moov", 0, out)?;
            }
            b"free" | b"skip" => {}
            // Its offsets, and those of the index behind it, are not all moved by the write.
            b"moof" | b"mfra" => return Err("the file is fragmented".into()),
            _ => {
                if &name == b"mdat" {
                    mdat.get_or_insert(p);
                }
                out.rest.push(p..end);
            }
        }
        p = end;
    }
    if p < len {
        out.rest.push(p..len);
    }
    let base = mdat.ok_or("the file has no mdat box")?;
    if !moov {
        return Err("the file has no moov box".into());
    }
    for offset in &mut out.offsets {
        *offset = offset.wrapping_sub(base);
    }
    Ok(())
}

/// The children of a container inside `moov`.
fn boxes(
    src: &mut Source,
    mut p: u64,
    end: u64,
    parent: &[u8],
    depth: u8,
    out: &mut Listing,
) -> Result<()> {
    if depth > 16 {
        return Err("the boxes are nested too deep".into());
    }
    while p + 8 <= end {
        let (name, mut body, next) = box_at(src, p, end)?;
        match &name {
            b"trak" | b"mdia" | b"minf" | b"stbl" | b"udta" | b"dinf" | b"edts" | b"meta" => {
                // A meta box has four bytes of version and flags before its children, except
                // in the QuickTime form.
                if &name == b"meta" && !(next - body >= 8 && src.read(body + 4, 4)? == b"hdlr") {
                    body = (body + 4).min(next);
                }
                // The tag may be the first to need udta and meta.
                if !matches!(&name, b"udta" | b"meta") {
                    out.rest.push(p + 4..p + 8);
                }
                boxes(src, body, next, &name, depth + 1, out)?;
            }
            b"ilst" => {
                out.tagged = true;
                ilst(&src.read(body, next - body)?, out)?;
            }
            b"free" | b"skip" => {}
            // They hold places in the file, which the write does not move.
            b"saio" | b"iloc" => return Err("a box holds file offsets that are not moved".into()),
            b"stco" | b"co64" => {
                let table = src.read(body, next - body)?;
                let width = if &name == b"stco" { 4 } else { 8 };
                let count = table.get(4..8).map(be).ok_or("a chunk table is cut off")?;
                if table.len() as u64 != 8 + count * width as u64 {
                    return Err("a chunk table has a wrong size".into());
                }
                // Name, version, flags and the count.
                out.rest.extend([p + 4..p + 8, body..body + 8]);
                out.offsets.extend(table[8..].chunks_exact(width).map(be));
            }
            b"hdlr" if parent == b"meta" => {
                let content = src.read(body, next - body)?;
                out.items.push(item("meta:hdlr", content));
            }
            _ => out.rest.push(p..next),
        }
        p = next;
    }
    if p < end {
        out.rest.push(p..end);
    }
    Ok(())
}

/// Boxes that are already in memory, as `(name, content)`.
fn children(mut b: &[u8]) -> Result<Vec<([u8; 4], &[u8])>> {
    let mut out = Vec::new();
    while !b.is_empty() {
        let h = b.get(..8).ok_or("an item of the list is cut off")?;
        let n = usize::try_from(be(&h[..4])).map_err(|e| e.to_string())?;
        let content = b.get(8..n).ok_or("an item of the list has a wrong size")?;
        out.push(([h[4], h[5], h[6], h[7]], content));
        b = &b[n..];
    }
    Ok(out)
}

fn ilst(list: &[u8], out: &mut Listing) -> Result<()> {
    for (atom, content) in children(list)? {
        let mut key = latin1(&atom);
        let mut values = 0;
        for (kind, data) in children(content)? {
            match &kind {
                b"mean" | b"name" => {
                    key.push(':');
                    key.push_str(&String::from_utf8_lossy(data.get(4..).unwrap_or_default()));
                }
                b"data" => {
                    let (head, payload) = data.split_at_checked(8).ok_or("a value is cut off")?;
                    let mut value = head.to_vec();
                    value.extend(canonical_value(&atom, be(&head[..4]), payload));
                    out.items.push(item(key.as_str(), value));
                    values += 1;
                }
                _ => out
                    .items
                    .push(item(format!("{key}/{}", latin1(&kind)), data)),
            }
        }
        if values == 0 {
            out.items.push(item(format!("{key}/no value"), content));
        }
    }
    Ok(())
}

/// The payload of a value of type `kind`: an integer in as few bytes as hold it.
fn canonical_value<'a>(atom: &[u8; 4], kind: u64, mut payload: &'a [u8]) -> &'a [u8] {
    if matches!(atom, b"trkn" | b"disk") {
        return &payload[..payload.len().min(6)];
    }
    if matches!(kind, 21 | 22) {
        while let [first, second, ..] = payload {
            let sign = kind == 21 && *first == 0xff && second & 0x80 != 0;
            let zero = *first == 0 && (kind == 22 || second & 0x80 == 0);
            if !(sign || zero) {
                break;
            }
            payload = &payload[1..];
        }
    }
    payload
}

#[cfg(test)]
mod tests {
    use super::super::fixtures::{
        apic, atom, flac, flac_picture, frame, frame_flagged, id3, id3_flagged, ilst_item, latin,
        sound_tagged, utf16, with_chunk,
    };
    use super::*;
    use std::path::Path;

    fn listed(dir: &Path, name: &str, bytes: &[u8]) -> Result<Listing> {
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        let kind = FileType::from_path(&path).unwrap();
        list(&mut File::open(&path).unwrap(), kind)
    }

    fn pairs(listing: &Listing) -> Vec<(&str, &[u8])> {
        listing
            .items
            .iter()
            .map(|i| (i.key.as_str(), i.value.as_slice()))
            .collect()
    }

    /// No cut of `bytes` within its first `tag` bytes or its last `tag` bytes panics.
    fn cut_everywhere(dir: &Path, name: &str, bytes: &[u8]) {
        for n in 0..bytes.len() {
            let _ = listed(dir, name, &bytes[..n]);
        }
    }

    #[test]
    fn id3_frames_are_listed_in_one_form() {
        let dir = crate::config::test_dir("tag-raw-id3");
        let frames = [
            frame(3, "TIT2", &utf16("Name")),
            frame(3, "TYER", &latin("2003")),
            frame(3, "TDAT", &latin("0605")),
            frame(3, "TIME", &latin("1230")),
            frame(3, "TORY", &latin("1990\0")),
            frame(3, "TXXX", b"\0Key\0v\0"),
            frame(3, "COMM", b"\0eng\0hi"),
            frame(3, "APIC", &apic(3, "d", "image/jpg", b"data")),
            frame_flagged(3, "PRIV", b"o\0x", 0x4000),
        ];
        let listing = listed(
            &dir,
            "a.mp3",
            &[id3(3, &frames), b"sound".to_vec()].concat(),
        )
        .unwrap();
        assert_eq!(
            pairs(&listing),
            [
                ("TIT2", &b"Name"[..]),
                ("TDOR", b"1990"),
                ("TXXX:KEY", b"Key\0v"),
                ("COMM", b"eng\0hi"),
                ("APIC", b"image/jpeg\0\x03d\0data"),
                ("PRIV", b"o\0x"),
                ("date", b"2003-05-06T12:30"),
            ]
        );
        assert_eq!(listing.id3_version, Some(3));
        let flags: Vec<u64> = listing.items.iter().map(|i| i.status).collect();
        assert_eq!(flags, [0, 0, 0, 0, 0, 32, 0]);
        assert!(listing.tagged && !listing.v24_only);
        assert_eq!(listing.rest.len(), 1);
        assert_eq!(listing.rest[0].end - listing.rest[0].start, 5);

        let old = id3(
            2,
            &[
                frame(2, "TT2", &latin("Name")),
                frame(2, "PIC", b"\0JPG\x03d\0data"),
                frame(2, "TSP", &latin("Sort")),
            ],
        );
        let listing = listed(&dir, "b.mp3", &old).unwrap();
        assert_eq!(
            pairs(&listing),
            [
                ("TIT2", &b"Name"[..]),
                ("APIC", b"image/jpeg\0\x03d\0data"),
                ("TSOP", b"Sort"),
            ]
        );
        assert!(listing.v24_only);
    }

    #[test]
    fn a_frame_that_is_not_understood_is_an_error() {
        let dir = crate::config::test_dir("tag-raw-flags");
        // Compression, encryption, grouping in 2.3; also unsynchronisation and data length in 2.4.
        for (v, flags) in [
            (3, 0x80),
            (3, 0x40),
            (3, 0x20),
            (4, 0x40),
            (4, 0x08),
            (4, 0x04),
            (4, 0x01),
        ] {
            let tag = id3(v, &[frame_flagged(v, "TIT2", &latin("x"), flags)]);
            assert!(listed(&dir, "a.mp3", &tag).is_err(), "2.{v} {flags:#x}");
        }
        for frames in [
            frame(3, "TIT2", b""),
            frame(3, "ti t", b"\0x"),
            frame(3, "TIT2", b"\x09x"),
            frame(3, "TIT2", b"\x03\xff"),
        ] {
            assert!(listed(&dir, "a.mp3", &id3(3, &[frames])).is_err());
        }
        let mut junk = frame(3, "TIT2", &latin("x"));
        junk.extend(b"\0\0junk");
        assert!(listed(&dir, "a.mp3", &id3(3, &[junk])).is_err());
    }

    #[test]
    fn chunks_are_listed_and_the_rest_is_located() {
        let dir = crate::config::test_dir("tag-raw-chunks");
        for (name, magic, form, id) in [
            ("a.wav", &b"RIFF"[..], &b"WAVE"[..], b"id3 "),
            ("a.aiff", b"FORM", b"AIFF", b"ID3 "),
        ] {
            let empty = [magic, &[0; 4], form].concat();
            let tag = id3(3, &[frame(3, "TIT2", &latin("Name"))]);
            let file = with_chunk(&with_chunk(&empty, b"data", b"abc"), id, &tag);
            let listing = listed(&dir, name, &file).unwrap();
            assert_eq!(pairs(&listing), [("TIT2", &b"Name"[..])]);
            assert_eq!(listing.rest, [0..4, 8..12, 12..24]);
            cut_everywhere(&dir, name, &file);
        }
    }

    #[test]
    fn flac_comments_and_pictures_are_listed() {
        let dir = crate::config::test_dir("tag-raw-flac");
        let mut bare = b"fLaC\x80\0\0\x04info".to_vec();
        bare.extend(b"frames");
        let file = flac(
            &bare,
            b"v",
            Some(&[b"Title=Old", b"noequals"]),
            &[(6, flac_picture(3, "image/jpg", "d", 1, b"x"))],
        );
        let listing = listed(&dir, "a.flac", &file).unwrap();
        assert_eq!(
            pairs(&listing)[..3],
            [
                ("vendor", &b"v"[..]),
                ("TITLE", b"Old"),
                ("(no =)", b"noequals"),
            ]
        );
        assert_eq!(
            listing.items[3].value,
            flac_picture(3, "image/jpeg", "d", 1, b"x")
        );
        assert_eq!(listing.offsets, [0]);
        let end = file.len() as u64;
        assert_eq!(listing.rest, [0..4, 5..12, end - 6..end]);
        cut_everywhere(&dir, "a.flac", &file);
    }

    #[test]
    fn ogg_headers_are_listed_and_damage_is_an_error() {
        let dir = crate::config::test_dir("tag-raw-ogg");
        for ext in ["ogg", "opus"] {
            let Some(file) = sound_tagged("raw", ext, &[("title", "Old")]) else {
                return;
            };
            let listing = listed(&dir, &format!("a.{ext}"), &file).unwrap();
            let keys: Vec<&str> = listing.items.iter().map(|i| i.key.as_str()).collect();
            assert!(
                keys.contains(&"TITLE") && keys.contains(&"ogg:id"),
                "{keys:?}"
            );
            assert_eq!(keys.contains(&"ogg:setup"), ext == "ogg");
            for n in (0..file.len()).step_by(7) {
                let _ = listed(&dir, &format!("a.{ext}"), &file[..n]);
            }
            let mut damaged = file.clone();
            damaged.push(0);
            assert!(listed(&dir, &format!("a.{ext}"), &damaged).is_err());
        }
    }

    #[test]
    fn mp4_atoms_and_offsets_are_listed() {
        let dir = crate::config::test_dir("tag-raw-mp4");
        let list_box = atom(
            b"ilst",
            &[
                ilst_item(b"\xa9nam", &[(1, 0, b"Old")]),
                ilst_item(b"trkn", &[(0, 0, b"\0\0\0\x03\0\x0c\0\0")]),
                ilst_item(b"tmpo", &[(21, 0, b"\0\x78")]),
            ]
            .concat(),
        );
        let meta = atom(
            b"meta",
            &[&[0; 4][..], &atom(b"hdlr", b"mdir"), &list_box].concat(),
        );
        let stco = atom(b"stco", &[0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 60]);
        let moov = atom(
            b"moov",
            &[atom(b"trak", &stco), atom(b"udta", &meta)].concat(),
        );
        let file = [atom(b"ftyp", b"M4A "), atom(b"mdat", b"sound"), moov].concat();
        let listing = listed(&dir, "a.m4a", &file).unwrap();
        assert_eq!(
            pairs(&listing),
            [
                ("meta:hdlr", &b"mdir"[..]),
                ("\u{a9}nam", b"\0\0\0\x01\0\0\0\0Old"),
                ("trkn", b"\0\0\0\0\0\0\0\0\0\0\0\x03\0\x0c"),
                ("tmpo", b"\0\0\0\x15\0\0\0\0\x78"),
            ]
        );
        assert_eq!(listing.offsets, [60 - 12]);
        cut_everywhere(&dir, "a.m4a", &file);
    }

    #[test]
    fn a_cut_id3_tag_does_not_panic() {
        let dir = crate::config::test_dir("tag-raw-cut");
        for v in [2, 3, 4] {
            let id = |four: &'static str, three: &'static str| if v == 2 { three } else { four };
            let tag = id3(
                v,
                &[
                    frame(v, id("TIT2", "TT2"), &utf16("Name")),
                    frame(v, id("COMM", "COM"), b"\0eng\0hi"),
                    frame(v, id("APIC", "PIC"), b"\0PNG\0\x03d\0data"),
                    frame(v, id("WXXX", "WXX"), b"\x01\xff\xfed\0\0\0url"),
                ],
            );
            cut_everywhere(&dir, "a.mp3", &tag);
            // The same with the header's size made to agree with the cut.
            for n in 10..tag.len() {
                let _ = listed(&dir, "a.mp3", &id3_flagged(v, 0, &tag[10..n]));
                let _ = listed(&dir, "a.mp3", &id3_flagged(v, 0x80, &tag[10..n]));
                if v > 2 {
                    let _ = listed(&dir, "a.mp3", &id3_flagged(v, 0x40, &tag[10..n]));
                }
            }
        }
    }

    #[test]
    fn boxes_with_offsets_that_are_not_moved_are_refused() {
        let dir = crate::config::test_dir("tag-raw-offsets");
        let mdat = atom(b"mdat", b"sound");
        let plain = [atom(b"moov", b""), mdat.clone()].concat();
        listed(&dir, "plain.m4a", &plain).unwrap();
        let stbl = |inner: Vec<u8>| {
            let trak = atom(b"mdia", &atom(b"minf", &atom(b"stbl", &inner)));
            atom(b"moov", &atom(b"trak", &trak))
        };
        let hdlr = atom(b"hdlr", &[0; 25]);
        let meta = [&[0; 4][..], &hdlr, &atom(b"iloc", &[0; 8])].concat();
        for (name, more) in [
            ("moof", atom(b"moof", b"")),
            ("mfra", atom(b"mfra", b"")),
            ("saio", stbl(atom(b"saio", &[0; 12]))),
            ("iloc", atom(b"moov", &atom(b"meta", &meta))),
        ] {
            let bytes = match name {
                "moof" | "mfra" => [plain.clone(), more].concat(),
                _ => [more, mdat.clone()].concat(),
            };
            let error = listed(&dir, &format!("{name}.m4a"), &bytes).expect_err(name);
            assert!(
                error.contains("fragmented") || error.contains("offsets"),
                "{name}: {error}"
            );
        }
    }
}
