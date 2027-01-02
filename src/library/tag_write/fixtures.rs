//! Media for the tests of the writer: sound from ffmpeg, tags as bytes built here.

use std::path::Path;

use crate::audio::decoder::fixtures::ffmpeg_fixture;

/// Seven bits of each byte: the sizes of ID3v2.
pub fn syncsafe(n: usize) -> [u8; 4] {
    [21, 14, 7, 0].map(|shift| (n >> shift & 127) as u8)
}

/// One frame of an ID3v2 tag of version `v`.
pub fn frame_flagged(v: u8, id: &str, content: &[u8], flags: u16) -> Vec<u8> {
    let n = content.len();
    let mut out = id.as_bytes().to_vec();
    if v == 2 {
        out.extend(&(n as u32).to_be_bytes()[1..]);
    } else {
        out.extend(if v == 4 {
            syncsafe(n)
        } else {
            (n as u32).to_be_bytes()
        });
        out.extend(flags.to_be_bytes());
    }
    out.extend(content);
    out
}

pub fn frame(v: u8, id: &str, content: &[u8]) -> Vec<u8> {
    frame_flagged(v, id, content, 0)
}

pub fn id3_flagged(v: u8, flags: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![b'I', b'D', b'3', v, 0, flags];
    out.extend(syncsafe(body.len()));
    out.extend(body);
    out
}

pub fn id3(v: u8, frames: &[Vec<u8>]) -> Vec<u8> {
    id3_flagged(v, 0, &frames.concat())
}

pub fn latin(s: &str) -> Vec<u8> {
    let mut out = vec![0];
    out.extend(s.chars().map(|c| c as u8));
    out
}

pub fn utf16(s: &str) -> Vec<u8> {
    let mut out = vec![1, 0xff, 0xfe];
    out.extend(s.encode_utf16().flat_map(u16::to_le_bytes));
    out
}

pub fn utf8(s: &str) -> Vec<u8> {
    [&[3], s.as_bytes()].concat()
}

/// The content of an `APIC` frame.
pub fn apic(kind: u8, description: &str, mime: &str, data: &[u8]) -> Vec<u8> {
    [
        &[0],
        mime.as_bytes(),
        &[0, kind],
        description.as_bytes(),
        &[0],
        data,
    ]
    .concat()
}

/// A PNG of one pixel.
pub const PNG: &[u8] =
    b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\0\x01\0\0\0\x01\x08\x02\0\0\0\x90wS\xde\
\0\0\0\x0cIDAT\x08\xd7c\xf8\xcf\xc0\0\0\x03\x01\x01\0\x18\xdd\x8d\xb0\0\0\0\0IEND\xaeB`\x82";

/// Half a second of sound for a file of the extension `ext`, without a tag where the format
/// allows none. `None` when ffmpeg is missing.
pub fn sound(test: &str, ext: &str) -> Option<Vec<u8>> {
    if ext == "mp1" {
        // Layer I, 48 kHz, 384 kbit/s: silent frames of 384 bytes.
        let mut one = vec![0xff, 0xff, 0xc4, 0];
        one.resize(384, 0);
        return Some(one.repeat(60));
    }
    let more: &[&str] = match ext {
        "mp3" | "mp2" => &["-id3v2_version", "0", "-write_id3v1", "0"],
        "aif" | "aiff" => &["-f", "aiff"],
        "aifc" => &["-c:a", "pcm_s16le", "-f", "aiff"],
        "opus" => &["-c:a", "libopus", "-ar", "48000"],
        "m4a" | "mp4" => &["-c:a", "aac"],
        "alac.m4a" => &["-c:a", "alac"],
        "front.m4a" => &["-c:a", "aac", "-movflags", "+faststart"],
        "frag.mp4" => &[
            "-c:a",
            "aac",
            "-movflags",
            "+frag_keyframe+empty_moov",
            "-frag_duration",
            "100000",
        ],
        "dbm.mp4" => &[
            "-c:a",
            "aac",
            "-movflags",
            "+frag_keyframe+empty_moov+default_base_moof",
            "-frag_duration",
            "100000",
        ],
        _ => &[],
    };
    let mut args = vec![
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:duration=0.5",
        "-ar",
        "44100",
        "-ac",
        "2",
        "-map_metadata",
        "-1",
        "-fflags",
        "+bitexact",
        "-flags:a",
        "+bitexact",
    ];
    args.extend(more);
    read(ffmpeg_fixture(&args, &format!("{test}.{ext}"))?.as_path())
}

/// Sound with the tags ffmpeg writes for `metadata`.
pub fn sound_tagged(test: &str, ext: &str, metadata: &[(&str, &str)]) -> Option<Vec<u8>> {
    let pairs: Vec<String> = metadata.iter().map(|(k, v)| format!("{k}={v}")).collect();
    let mut args = vec!["-f", "lavfi", "-i", "sine=frequency=440:duration=0.5"];
    for pair in &pairs {
        args.extend(["-metadata", pair]);
    }
    if ext == "opus" {
        args.extend(["-c:a", "libopus"]);
    }
    if matches!(ext, "m4a" | "mp4") {
        args.extend(["-c:a", "aac"]);
    }
    read(ffmpeg_fixture(&args, &format!("{test}-tagged.{ext}"))?.as_path())
}

fn read(path: &Path) -> Option<Vec<u8>> {
    Some(std::fs::read(path).expect("fixture"))
}

/// `file` (RIFF or AIFF) with one more chunk at its end.
pub fn with_chunk(file: &[u8], id: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let number = |n: usize| {
        if file.starts_with(b"RIFF") {
            (n as u32).to_le_bytes()
        } else {
            (n as u32).to_be_bytes()
        }
    };
    let mut out = file.to_vec();
    out.extend(id);
    out.extend(number(data.len()));
    out.extend(data);
    if data.len() % 2 == 1 {
        out.push(0);
    }
    let size = number(out.len() - 8);
    out[4..8].copy_from_slice(&size);
    out
}

/// Writes the checksum of the Ogg page of `length` bytes at `at` anew.
pub fn ogg_checksum(file: &mut [u8], at: usize, length: usize) {
    let page = &mut file[at..at + length];
    page[22..26].fill(0);
    let mut crc = 0_u32;
    for &b in page.iter() {
        crc ^= u32::from(b) << 24;
        for _ in 0..8 {
            crc = (crc << 1) ^ if crc >> 31 == 1 { 0x04c1_1db7 } else { 0 };
        }
    }
    page[22..26].copy_from_slice(&crc.to_le_bytes());
}

/// Where the pages of an Ogg file start and how long they are.
pub fn ogg_pages(bytes: &[u8]) -> Vec<(usize, usize)> {
    let mut pages = Vec::new();
    let mut p = 0;
    while p < bytes.len() {
        let segments = usize::from(bytes[p + 26]);
        let body: usize = bytes[p + 27..p + 27 + segments]
            .iter()
            .map(|&s| usize::from(s))
            .sum();
        pages.push((p, 27 + segments + body));
        p += 27 + segments + body;
    }
    pages
}

pub fn base64(data: &[u8]) -> String {
    const ABC: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for part in data.chunks(3) {
        let mut three = [0; 3];
        three[..part.len()].copy_from_slice(part);
        let n = u32::from_be_bytes([0, three[0], three[1], three[2]]);
        for i in 0..4 {
            out.push(if i <= part.len() {
                char::from(ABC[(n >> (18 - 6 * i)) as usize & 63])
            } else {
                '='
            });
        }
    }
    out
}

/// A FLAC picture block.
pub fn flac_picture(kind: u32, mime: &str, description: &str, side: u32, data: &[u8]) -> Vec<u8> {
    let mut out = kind.to_be_bytes().to_vec();
    for text in [mime, description] {
        out.extend((text.len() as u32).to_be_bytes());
        out.extend(text.as_bytes());
    }
    for n in [side, side, side.min(24), 0, data.len() as u32] {
        out.extend(n.to_be_bytes());
    }
    out.extend(data);
    out
}

fn comment_block(vendor: &[u8], comments: &[&[u8]]) -> Vec<u8> {
    let mut out = (vendor.len() as u32).to_le_bytes().to_vec();
    out.extend(vendor);
    out.extend((comments.len() as u32).to_le_bytes());
    for c in comments {
        out.extend((c.len() as u32).to_le_bytes());
        out.extend(*c);
    }
    out
}

/// `bare` with its comment, picture and padding blocks replaced by `comments` (no block when
/// `None`) and `more`.
pub fn flac(
    bare: &[u8],
    vendor: &[u8],
    comments: Option<&[&[u8]]>,
    more: &[(u8, Vec<u8>)],
) -> Vec<u8> {
    let mut p = 4;
    let mut blocks = Vec::new();
    loop {
        let kind = bare[p] & 0x7f;
        let n = u32::from_be_bytes([0, bare[p + 1], bare[p + 2], bare[p + 3]]) as usize;
        let last = bare[p] & 0x80 != 0;
        if !matches!(kind, 1 | 4 | 6) {
            blocks.push((kind, bare[p + 4..p + 4 + n].to_vec()));
        }
        p += 4 + n;
        if last {
            break;
        }
    }
    if let Some(comments) = comments {
        blocks.push((4, comment_block(vendor, comments)));
    }
    blocks.extend(more.iter().cloned());
    let mut out = b"fLaC".to_vec();
    for (i, (kind, content)) in blocks.iter().enumerate() {
        out.push(kind | if i + 1 == blocks.len() { 0x80 } else { 0 });
        out.extend(&(content.len() as u32).to_be_bytes()[1..]);
        out.extend(content);
    }
    out.extend(&bare[p..]);
    out
}

pub fn atom(name: &[u8], content: &[u8]) -> Vec<u8> {
    let mut out = (content.len() as u32 + 8).to_be_bytes().to_vec();
    out.extend(name);
    out.extend(content);
    out
}

/// One item of an `ilst` with a `data` box for each `(type, locale, payload)`.
pub fn ilst_item(name: &[u8], data: &[(u32, u32, &[u8])]) -> Vec<u8> {
    let values: Vec<u8> = data
        .iter()
        .flat_map(|(kind, locale, payload)| {
            let head = [kind.to_be_bytes(), locale.to_be_bytes()].concat();
            atom(b"data", &[&head, *payload].concat())
        })
        .collect();
    atom(name, &values)
}

/// `file`, whose `moov` is at its end, with `items` at the start of its `ilst`.
pub fn with_items(file: &[u8], items: &[u8]) -> Vec<u8> {
    let find = |name: &[u8]| {
        file.windows(4)
            .rposition(|w| w == name)
            .expect("a box of the fixture")
            - 4
    };
    let mut out = file.to_vec();
    let at = find(b"ilst");
    for start in [find(b"moov"), find(b"udta"), find(b"meta"), at] {
        let size = u32::from_be_bytes(out[start..start + 4].try_into().expect("four bytes"));
        out[start..start + 4].copy_from_slice(&(size + items.len() as u32).to_be_bytes());
    }
    out.splice(at + 8..at + 8, items.iter().copied());
    out
}

/// An ID3v1.1 tag.
pub fn id3v1() -> Vec<u8> {
    let field = |s: &str, n: usize| {
        let mut out = s.as_bytes().to_vec();
        out.resize(n, 0);
        out
    };
    [
        b"TAG".to_vec(),
        field("Old v1", 30),
        field("One", 30),
        field("Alb", 30),
        b"2003".to_vec(),
        field("cmt", 28),
        vec![0, 3, 17],
    ]
    .concat()
}

/// An APEv2 tag of text items, header and footer.
pub fn ape(items: &[(&str, &str)]) -> Vec<u8> {
    let body: Vec<u8> = items
        .iter()
        .flat_map(|(k, v)| {
            [
                &(v.len() as u32).to_le_bytes()[..],
                &[0; 4],
                k.as_bytes(),
                &[0],
                v.as_bytes(),
            ]
            .concat()
        })
        .collect();
    let end = |flags: u32| {
        let mut out = b"APETAGEX".to_vec();
        for n in [2000, body.len() as u32 + 32, items.len() as u32, flags] {
            out.extend(n.to_le_bytes());
        }
        out.extend([0; 8]);
        out
    };
    [end(0xa000_0000), body.clone(), end(0x8000_0000)].concat()
}
