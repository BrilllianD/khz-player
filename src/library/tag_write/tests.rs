//! No way to lose a file: an error, a full disk, a kill or damaged input leaves the file byte
//! for byte as it was, or whole with the same sound and the edit.

use std::fs;
use std::io::Write as _;
use std::ops::Range;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use lofty::prelude::ItemKey;
use symphonia::core::formats::FormatOptions;
use symphonia::core::formats::probe::Hint;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

use super::fixtures::*;
use super::*;
use crate::audio::decoder::Decoder;
use crate::audio::decoder::fixtures::ffmpeg_fixture;
use crate::config::test_dir;
use crate::library::scanner::tests::write_wav;

const STEPS: [Step; 9] = [
    Step::Open,
    Step::Copy,
    Step::Edit,
    Step::Attributes,
    Step::Check,
    Step::SyncCopy,
    Step::Compare,
    Step::Rename,
    Step::SyncFolder,
];

/// What the loops over the written formats go through: pairs of content and extension. Each
/// written extension holds its own content, `oga` holds Vorbis or Opus.
pub(super) fn written() -> Vec<(&'static str, &'static str)> {
    let own = [
        "mp3", "mp2", "mp1", "aac", "wav", "aif", "aiff", "aifc", "flac", "ogg", "opus", "m4a",
        "mp4",
    ];
    let oga = [("ogg", "oga"), ("opus", "oga")];
    own.into_iter().map(|ext| (ext, ext)).chain(oga).collect()
}

/// What the file holds: the type of its name, else Opus or Vorbis by the start of the first page.
pub(super) fn kind_of(path: &Path) -> FileType {
    FileType::from_path(path).unwrap_or_else(|| {
        let bytes = fs::read(path).unwrap();
        if bytes.get(28..36) == Some(b"OpusHead") {
            FileType::Opus
        } else {
            FileType::Vorbis
        }
    })
}

fn title(value: &str) -> TagEdit {
    TagEdit {
        title: Change::Set(value.into()),
        ..Default::default()
    }
}

/// A second artist and an item of its own for an Ogg file, which ffmpeg cannot write.
fn pushed(test: &str, ext: &str, bytes: &[u8]) -> Vec<u8> {
    use lofty::config::{ParseOptions, WriteOptions};
    use lofty::file::AudioFile;
    use lofty::ogg::{OpusFile, VorbisFile};

    let path = test_dir(&format!("tag-rich-{test}-{ext}")).join(format!("a.{ext}"));
    fs::write(&path, bytes).unwrap();
    let mut reader = fs::File::open(&path).unwrap();
    macro_rules! push {
        ($kind:ty) => {{
            let mut file = <$kind>::read_from(&mut reader, ParseOptions::default()).unwrap();
            let comments = file.vorbis_comments_mut();
            // One artist before the title, the other behind it.
            let items: Vec<(String, String)> = comments.take_items().collect();
            let (first, rest): (Vec<_>, Vec<_>) = items
                .into_iter()
                .partition(|(k, _)| k.eq_ignore_ascii_case("ARTIST"));
            for (key, value) in first.into_iter().chain(rest) {
                comments.push(key, value);
            }
            comments.push("ARTIST".to_string(), "Two".to_string());
            comments.push("MY KEY".to_string(), "x".to_string());
            file.save_to_path(&path, WriteOptions::default()).unwrap();
        }};
    }
    match ext {
        "opus" => push!(OpusFile),
        _ => push!(VorbisFile),
    }
    fs::read(path).unwrap()
}

/// A file of the extension `ext` with all seven fields, a picture and items of its own.
fn rich(test: &str, ext: &str) -> Option<Vec<u8>> {
    fixture(test, ext, false)
}

/// `rich` with values that the fields of the dialog do not show whole: two artists and a full
/// date.
pub(crate) fn rich_full(test: &str, ext: &str) -> Option<Vec<u8>> {
    fixture(test, ext, true)
}

fn fixture(test: &str, ext: &str, full: bool) -> Option<Vec<u8>> {
    let date = if full { "2003-05-06" } else { "2003" };
    let named = [
        ("title", "Old"),
        ("artist", "One"),
        ("album", "Alb"),
        ("album_artist", "Band"),
        ("genre", "Rock"),
        ("date", date),
        ("track", "3/12"),
        ("comment", "hello"),
    ];
    let picture = flac_picture(3, "image/png", "front", 1, PNG);
    Some(match ext {
        "ogg" | "opus" => {
            let picture = base64(&picture);
            let mut all = named.to_vec();
            all.push(("METADATA_BLOCK_PICTURE", &picture));
            let tagged = sound_tagged(test, ext, &all)?;
            if full {
                pushed(test, ext, &tagged)
            } else {
                tagged
            }
        }
        "m4a" | "mp4" => {
            let mut all = named.to_vec();
            let mut items = ilst_item(b"covr", &[(14, 0, PNG)]);
            if full {
                all.retain(|(key, _)| *key != "artist");
                let two: [(u32, u32, &[u8]); 2] = [(1, 0, b"One"), (1, 0, b"Two")];
                items.extend(ilst_item(b"\xa9ART", &two));
            }
            with_items(&sound_tagged(test, ext, &all)?, &items)
        }
        "flac" => {
            let date = format!("DATE={date}");
            let mut comments: Vec<&[u8]> = vec![
                b"TITLE=Old",
                b"ARTIST=One",
                b"ALBUM=Alb",
                b"ALBUMARTIST=Band",
                b"GENRE=Rock",
                date.as_bytes(),
                b"TRACKNUMBER=3/12",
                b"MY KEY=x",
            ];
            if full {
                // One artist before the title, the other behind it.
                comments.swap(0, 1);
                comments.insert(2, b"ARTIST=Two");
            }
            flac(&sound(test, ext)?, b"v", Some(&comments), &[(6, picture)])
        }
        _ => {
            let artists = if full { "One\0Two" } else { "One" };
            let mut text = vec![
                ("TIT2", "Old"),
                ("TPE1", artists),
                ("TALB", "Alb"),
                ("TPE2", "Band"),
                ("TCON", "Rock"),
                ("TYER", "2003"),
                ("TRCK", "3/12"),
            ];
            if full {
                text.push(("TDAT", "0605"));
            }
            let mut frames: Vec<Vec<u8>> = text
                .iter()
                .map(|(id, value)| frame(3, id, &latin(value)))
                .collect();
            frames.extend([
                frame(3, "COMM", b"\0eng\0hello"),
                frame(3, "TXXX", b"\0MY KEY\0x"),
                frame(3, "PRIV", b"owner\0\x01\x02\xff\x00\x03"),
                frame(3, "APIC", &apic(3, "front", "image/png", PNG)),
            ]);
            let tag = id3(3, &frames);
            let bare = sound(test, ext)?;
            match ext {
                "wav" => with_chunk(&bare, b"id3 ", &tag),
                "aif" | "aiff" | "aifc" => with_chunk(&bare, b"ID3 ", &tag),
                _ => [tag, bare].concat(),
            }
        }
    })
}

/// The packets of a file, read here and not by the code under test.
fn packets(path: &Path) -> Vec<(u32, String, Vec<u8>)> {
    let file = fs::File::open(path).unwrap();
    let mut hint = Hint::new();
    hint.with_extension(path.extension().unwrap().to_str().unwrap());
    let mut reader = symphonia::default::get_probe()
        .probe(
            &hint,
            MediaSourceStream::new(Box::new(file), Default::default()),
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .unwrap_or_else(|e| panic!("{path:?}: {e}"));
    let mut out = Vec::new();
    while let Some(p) = reader
        .next_packet()
        .unwrap_or_else(|e| panic!("{path:?}: {e}"))
    {
        let at = format!("{:?}", (p.pts, p.dur, p.trim_start, p.trim_end));
        out.push((p.track_id, at, p.data.to_vec()));
    }
    assert!(!out.is_empty(), "{path:?}: no sound");
    out
}

/// The pictures of all tags, and the fields of all tags but those `edit` changes.
fn pictures_and_fields(path: &Path, edit: &TagEdit) -> (Vec<Vec<u8>>, Vec<String>) {
    let file = lofty::probe::Probe::open(path)
        .and_then(|p| p.guess_file_type()?.read())
        .unwrap_or_else(|e| panic!("{path:?}: {e}"));
    let edited: Vec<ItemKey> = Field::ALL
        .into_iter()
        .filter(|&f| edit.changes(f))
        .flat_map(|f| f.item_keys().iter().copied())
        .collect();
    let mut pictures = Vec::new();
    let mut fields = Vec::new();
    for tag in file.tags() {
        pictures.extend(tag.pictures().iter().map(|p| p.data().to_vec()));
        for item in tag.items().filter(|i| !edited.contains(&i.key())) {
            fields.push(format!(
                "{:?} {:?} {:?}",
                tag.tag_type(),
                item.key(),
                item.value()
            ));
        }
    }
    pictures.sort();
    fields.sort();
    (pictures, fields)
}

/// The items of the tag that is edited, as the raw list shows them: each starts with its key and
/// a space. They are sorted by key and status; entries that share both stay as the file has them.
pub(crate) fn raw_items(path: &Path) -> Vec<String> {
    let kind = kind_of(path);
    let mut file = fs::File::open(path).unwrap();
    let listing = raw::list(&mut file, kind).unwrap_or_else(|e| panic!("{path:?}: {e}"));
    let mut items = listing.items;
    assert!(!items.is_empty(), "{path:?}: no items");
    items.sort_by(|a, b| (&a.key, a.status).cmp(&(&b.key, b.status)));
    items
        .iter()
        .map(|i| format!("{} {} {}", i.key, i.status, i.value.escape_ascii()))
        .collect()
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Now {
    Original,
    Edited,
}

/// The file at `path` is `before` byte for byte, or holds the same sound, pictures and fields
/// with `edit` applied.
#[track_caller]
pub(crate) fn assert_whole(before: &[u8], path: &Path, edit: &TagEdit) -> Now {
    let now = fs::read(path).unwrap();
    if now == before {
        return Now::Original;
    }
    // The original under the same extension, in a folder of its own.
    let aside = path.parent().unwrap().with_extension("before");
    fs::create_dir_all(&aside).unwrap();
    let original = aside.join(path.file_name().unwrap());
    fs::write(&original, before).unwrap();

    assert!(packets(path) == packets(&original), "{path:?}: the sound");
    let was = pictures_and_fields(&original, edit);
    assert!(!was.0.is_empty(), "{path:?}: the fixture has no picture");
    assert_eq!(pictures_and_fields(path, edit), was, "{path:?}");

    let mut want = tags::read(&original);
    let got = tags::read(path);
    want.title = edit.title.applied(want.title.take());
    want.artist = edit.artist.applied(want.artist.take());
    want.album = edit.album.applied(want.album.take());
    want.album_artist = edit.album_artist.applied(want.album_artist.take());
    want.genre = edit.genre.applied(want.genre.take());
    want.year = edit.year.applied(want.year);
    want.track_no = edit.track_no.applied(want.track_no);
    (want.path, want.meta, want.size, want.bitrate) =
        (got.path.clone(), got.meta, got.size, got.bitrate);
    assert_eq!(got, want, "{path:?}");
    fs::remove_dir_all(aside).unwrap();
    Now::Edited
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// `bytes` as `a.<ext>`, alone in a new folder `case` of `dir`.
pub(crate) fn alone(dir: &Path, case: &str, ext: &str, bytes: &[u8]) -> PathBuf {
    let folder = dir.join(case);
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join(format!("a.{ext}"));
    fs::write(&path, bytes).unwrap();
    path
}

#[test]
fn an_error_at_any_step_keeps_every_format_whole() {
    let dir = test_dir("tag-lose-error");
    let edit = title("New");
    for (content, ext) in written() {
        let Some(before) = rich("lose-error", content) else {
            return;
        };
        for step in STEPS {
            let path = alone(&dir, &format!("{content}-{ext}-{step:?}"), ext, &before);
            FAIL_AT.set(Some(step));
            let result = write(&path, &edit);
            FAIL_AT.set(None);
            let now = assert_whole(&before, &path, &edit);
            match result {
                // The file is replaced before the folder is synced.
                Ok(_) => assert_eq!((step, now), (Step::SyncFolder, Now::Edited), "{ext}"),
                Err(TagWriteError::Io { step: at, .. }) => {
                    assert_eq!((at, now), (step, Now::Original), "{ext}");
                }
                Err(e) => panic!("{ext} {step:?}: {e}"),
            }
            assert_eq!(names(path.parent().unwrap()), [format!("a.{ext}")]);
        }
    }
}

/// The folder a child of the full disk test mounts its file system on.
const FULL_DISK: &str = "KHZ_TAG_FULL_DISK";
/// The file a child of the kill test writes.
const KILL_FILE: &str = "KHZ_TAG_KILL_FILE";

/// This test binary, to run one test of this module.
fn this_test(name: &str) -> [String; 4] {
    [
        format!("library::tag_write::tests::{name}"),
        "--exact".into(),
        "--nocapture".into(),
        "--test-threads=1".into(),
    ]
}

/// Runs only inside its own mount namespace, so nothing is mounted anywhere else.
fn mount_tmpfs(on: &Path) -> bool {
    Command::new("unshare")
        .args(["-rm", "mount", "-t", "tmpfs", "-o", "size=4m", "tmpfs"])
        .arg(on)
        .status()
        .is_ok_and(|s| s.success())
}

#[test]
fn a_full_disk_leaves_the_file_as_it_was() {
    if let Some(mount) = std::env::var_os(FULL_DISK) {
        return on_a_full_disk(Path::new(&mount));
    }
    let dir = test_dir("tag-lose-full");
    let mount = dir.join("mnt");
    fs::create_dir(&mount).unwrap();
    // The mount of this probe goes away with its namespace.
    if !mount_tmpfs(&mount) {
        eprintln!("skip: no tmpfs inside `unshare -rm`");
        return;
    }
    let out = Command::new("unshare")
        .arg("-rm")
        .arg(std::env::current_exe().unwrap())
        .args(this_test("a_full_disk_leaves_the_file_as_it_was"))
        .env(FULL_DISK, &mount)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    let errors = String::from_utf8_lossy(&out.stderr);
    println!("{text}{errors}");
    assert!(out.status.success(), "the child failed");
    assert!(text.contains("full disk: ran"), "the child ran nothing");
}

/// Bytes free on the file system of `path`.
fn free(path: &Path) -> u64 {
    let path = CString::new(path.as_os_str().as_bytes()).unwrap();
    // SAFETY: an all-zero `statvfs` is valid; `path` and `out` outlive the call.
    let out = unsafe {
        let mut out: libc::statvfs = std::mem::zeroed();
        assert_eq!(libc::statvfs(path.as_ptr(), &mut out), 0);
        out
    };
    out.f_bavail * out.f_frsize
}

fn on_a_full_disk(mount: &Path) {
    let status = Command::new("mount")
        .args(["-t", "tmpfs", "-o", "size=4m", "tmpfs"])
        .arg(mount)
        .status()
        .unwrap();
    assert!(status.success());
    let parent = fs::metadata(mount.parent().unwrap()).unwrap().dev();
    assert_ne!(fs::metadata(mount).unwrap().dev(), parent, "not mounted");

    let long = title(&"long ".repeat(20_000));
    for (content, ext) in written() {
        let Some(before) = rich("lose-full", content) else {
            return;
        };
        for growth in [false, true] {
            let folder = if growth { "growth" } else { "copy" };
            let path = alone(mount, folder, ext, &before);
            let dir = path.parent().unwrap();
            // Room for nothing, or for the pages of the copy and not one more.
            let room = if growth {
                (before.len() as u64).next_multiple_of(4096)
            } else {
                0
            };
            let filler = dir.join("filler");
            let fill = free(mount) - room;
            fs::File::create(&filler)
                .unwrap()
                .write_all(&vec![0; usize::try_from(fill).unwrap()])
                .unwrap();
            assert_eq!(free(mount), room);

            let error = write(&path, &long).expect_err("written to a full disk");
            println!("full disk {ext} {folder}: {error}");
            match (&error, growth) {
                (TagWriteError::Io { step, .. }, false) => assert_eq!(*step, Step::Copy),
                (TagWriteError::Io { error: cause, .. }, true) => {
                    assert_eq!(cause.kind(), io::ErrorKind::StorageFull, "{ext}: {error}");
                }
                _ => panic!("{ext} {folder}: {error:?}"),
            }
            assert!(fs::read(&path).unwrap() == before, "{ext} {folder}");
            assert_eq!(names(dir), [format!("a.{ext}"), "filler".into()]);
            // With room, the same write succeeds.
            fs::remove_file(&filler).unwrap();
            write(&path, &long).unwrap_or_else(|e| panic!("{ext} {folder}: {e}"));
            fs::remove_dir_all(dir).unwrap();
        }
    }
    println!("full disk: ran");
}

#[test]
fn a_kill_at_any_step_leaves_a_whole_file() {
    let edit = title("New");
    if let Some(file) = std::env::var_os(KILL_FILE) {
        let result = write(Path::new(&file), &edit);
        panic!("not killed: {:?}", result.map(|w| w.track.title));
    }
    let dir = test_dir("tag-lose-kill");
    for (content, ext) in written() {
        let Some(before) = rich("lose-kill", content) else {
            return;
        };
        for step in STEPS {
            let what = format!("{content} {ext} {step:?}");
            let path = alone(&dir, &format!("{content}-{ext}-{step:?}"), ext, &before);
            let folder = path.parent().unwrap();
            let child = Command::new(std::env::current_exe().unwrap())
                .args(this_test("a_kill_at_any_step_leaves_a_whole_file"))
                .env(KILL_FILE, &path)
                .env("KHZ_TAG_KILL_AT", format!("{step:?}"))
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            let pid = child.id();
            let out = child.wait_with_output().unwrap();
            assert_eq!(
                out.status.signal(),
                Some(libc::SIGKILL),
                "{what}: {}",
                String::from_utf8_lossy(&out.stderr)
            );

            let now = assert_whole(&before, &path, &edit);
            let renamed = step == Step::SyncFolder;
            assert_eq!(now == Now::Edited, renamed, "{what}");
            let file = format!("a.{ext}");
            let copy = format!(".khz-tag-{pid}-0.tmp");
            let left = if matches!(step, Step::Open | Step::Copy | Step::SyncFolder) {
                vec![file.clone()]
            } else {
                vec![copy.clone(), file.clone()]
            };
            assert_eq!(names(folder), left, "{what}");
            assert!(!tags::is_audio(&folder.join(&copy)), "{what}");

            let stays = fs::read(folder.join(&copy)).ok();
            let second = fs::read(&path).unwrap();
            let again = title("Again");
            write(&path, &again).unwrap_or_else(|e| panic!("{what}: {e}"));
            assert_eq!(assert_whole(&second, &path, &again), Now::Edited);
            assert_eq!(names(folder), left, "{what}");
            assert!(fs::read(folder.join(&copy)).ok() == stays, "{what}");
        }
    }
}

/// Five seconds of sound, so that an Ogg file has pages in the middle.
fn long_sound(test: &str, ext: &str, more: &[&str]) -> Option<Vec<u8>> {
    let mut args = vec!["-f", "lavfi", "-i", "sine=frequency=440:duration=5"];
    args.extend(["-metadata", "title=Old"]);
    args.extend(more);
    let path = ffmpeg_fixture(&args, &format!("{test}.{ext}"))?;
    Some(fs::read(path).unwrap())
}

/// The Ogg cases of the damaged pages: pairs of content and extension.
const OGG: [(&str, &str); 4] = [
    ("ogg", "ogg"),
    ("opus", "opus"),
    ("ogg", "oga"),
    ("opus", "oga"),
];

/// Where the pages of an Ogg file start.
fn pages(bytes: &[u8]) -> Vec<usize> {
    let mut pages = Vec::new();
    let mut p = 0;
    while p < bytes.len() {
        pages.push(p);
        let segments = usize::from(bytes[p + 26]);
        let body: usize = bytes[p + 27..p + 27 + segments]
            .iter()
            .map(|&s| usize::from(s))
            .sum();
        p += 27 + segments + body;
    }
    pages
}

#[test]
fn a_damaged_file_is_refused() {
    let dir = test_dir("tag-lose-damage");
    // No padding holds it, so the whole file is written anew.
    let edit = title(&"x".repeat(4096));
    let mut cases: Vec<(String, &str, Vec<u8>, Vec<u8>)> = Vec::new();
    for (content, ext) in OGG {
        let more: &[&str] = match content {
            "opus" => &["-c:a", "libopus"],
            _ => &[],
        };
        let Some(whole) = long_sound("lose-damage", content, more) else {
            return;
        };
        let at = pages(&whole);
        assert!(at.len() > 4, "{ext}: {} pages", at.len());
        for (name, page) in [("middle", at[at.len() / 2]), ("last", at[at.len() - 1])] {
            let mut damaged = whole.clone();
            damaged[page..page + 4].copy_from_slice(b"XXXX");
            let case = format!("{content} {ext} {name} page");
            cases.push((case, ext, whole.clone(), damaged));
        }
        // A damaged page after the one that ends the stream: the sound reads to its end without
        // it, so only the bytes and the chain of pages show that a rewrite would drop it.
        let mut after = whole[at[at.len() - 1]..].to_vec();
        after[..4].copy_from_slice(b"XXXX");
        let damaged = [&whole[..], &after].concat();
        cases.push((
            format!("{content} {ext} page after the end"),
            ext,
            whole.clone(),
            damaged,
        ));
    }
    let Some(whole) = long_sound("lose-damage", "flac", &[]) else {
        return;
    };
    let cut = whole[..whole.len() * 3 / 4].to_vec();
    cases.push(("cut flac".into(), "flac", whole, cut));
    let (Some(whole), Some(fragmented)) = (
        sound("lose-damage", "m4a"),
        sound("lose-damage", "frag.mp4"),
    ) else {
        return;
    };
    cases.push(("fragmented mp4".into(), "mp4", whole, fragmented));

    let mut failures = Vec::new();
    for (name, ext, whole, damaged) in cases {
        // The same edit of the undamaged file is written.
        let path = alone(&dir, &format!("{name} whole"), ext, &whole);
        write(&path, &edit).unwrap_or_else(|e| panic!("{name}, undamaged: {e}"));

        let path = alone(&dir, &name, ext, &damaged);
        let result = write(&path, &edit);
        let now = fs::read(&path).unwrap();
        match result {
            Ok(_) => failures.push(format!(
                "{name}: written, {} bytes to {}",
                damaged.len(),
                now.len()
            )),
            Err(e) => {
                println!("{name}: {e}");
                assert!(now == damaged, "{name}");
            }
        }
        assert_eq!(names(path.parent().unwrap()), [format!("a.{ext}")]);
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// The page that was `from_end` pages before the end of `before` is in `after` as it was, its
/// header included; only the bytes in `but` may differ.
#[track_caller]
fn assert_same_page(before: &[u8], after: &[u8], from_end: usize, but: Range<usize>, what: &str) {
    let page = |file: &[u8]| {
        let pages = ogg_pages(file);
        let (at, length) = pages[pages.len() - 1 - from_end];
        let mut page = file[at..at + length].to_vec();
        page[but.clone()].fill(0);
        page
    };
    assert!(page(after) == page(before), "{what}: the page changed");
}

/// lofty drops no page and gives each a checksum of what it holds, so a damaged page must not
/// come out of a write looking sound.
#[test]
fn a_page_with_a_wrong_checksum_does_not_become_sound() {
    let dir = test_dir("tag-lose-checksum");
    let edit = title(&"x".repeat(4096));
    for (content, ext) in OGG {
        let more: &[&str] = match content {
            "opus" => &["-c:a", "libopus"],
            _ => &[],
        };
        let Some(whole) = long_sound("lose-checksum", content, more) else {
            return;
        };
        let all = ogg_pages(&whole);
        assert!(all.len() > 4, "{ext}: {} pages", all.len());
        for (name, index) in [("middle", all.len() / 2), ("last", all.len() - 1)] {
            let what = format!("{content} {ext} {name}");
            let from_end = all.len() - 1 - index;
            // The sound page comes through a write whole. A new number (bytes 18 to 21)
            // rightly gives it a new checksum (22 to 25).
            let path = alone(&dir, &format!("{content}-{ext}-{name}-sound"), ext, &whole);
            write(&path, &edit).unwrap_or_else(|e| panic!("{what}: {e}"));
            assert_same_page(&whole, &fs::read(&path).unwrap(), from_end, 18..26, &what);

            let (at, length) = all[index];
            let mut damaged = whole.clone();
            damaged[at + length - 1] ^= 0x01;
            let path = alone(&dir, &format!("{content}-{ext}-{name}"), ext, &damaged);
            let result = write(&path, &edit);
            let now = fs::read(&path).unwrap();
            match result {
                // Refused today. A write that is accepted must not have mended the page, so
                // its wrong checksum is compared too.
                Ok(_) => {
                    assert_same_page(&damaged, &now, from_end, 18..22, &what);
                    panic!("{what}: written");
                }
                Err(e) => {
                    println!("{what}: {e}");
                    assert!(now == damaged, "{what}");
                }
            }
        }
    }
}

#[test]
fn a_copy_that_was_swapped_does_not_take_the_place_of_the_file() {
    let dir = test_dir("tag-lose-swap");
    let Some(before) = rich("lose-swap", "mp3") else {
        return;
    };
    let path = alone(&dir, "swap", "mp3", &before);
    let folder = path.parent().unwrap().to_path_buf();
    let foreign = folder.join("foreign");
    fs::write(&foreign, b"not the copy").unwrap();
    let copy = folder.join(format!(".khz-tag-{}-0.tmp", std::process::id()));
    let (from, to) = (foreign, copy.clone());
    pause_at(Step::Rename, move || fs::rename(from, to).unwrap());
    let result = write(&path, &title("New"));
    assert!(
        matches!(result, Err(TagWriteError::ChangedMeanwhile)),
        "{:?}",
        result.map(|w| w.track.title)
    );
    assert!(fs::read(&path).unwrap() == before);
    assert_eq!(fs::read(&copy).unwrap(), b"not the copy");
}

/// The output of a tool, or `None` when it is not installed.
fn tool(name: &str, args: &[&str], file: &Path) -> Option<String> {
    let out = match Command::new(name).args(args).arg(file).output() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            eprintln!("skip: {name} not found");
            return None;
        }
        out => out.unwrap(),
    };
    assert!(out.status.success(), "{name} {file:?}");
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The hash `ffmpeg` gives the audio packets of `file`.
fn ffmpeg_hash(file: &Path) -> Option<String> {
    let out = Command::new("ffmpeg")
        .args(["-nostdin", "-v", "error", "-i"])
        .arg(file)
        .args(["-map", "0:a", "-c", "copy", "-f", "hash", "-"])
        .output();
    let out = match out {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return None,
        out => out.unwrap(),
    };
    assert!(out.status.success(), "ffmpeg {file:?}");
    Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

#[test]
fn other_tools_agree() {
    let dir = test_dir("tag-lose-tools");
    let new = "A title for other tools";
    for (content, ext) in written() {
        let Some(before) = rich("lose-tools", content) else {
            return;
        };
        let original = alone(&dir, &format!("{content}-{ext}-original"), ext, &before);
        let path = alone(&dir, &format!("{content}-{ext}"), ext, &before);
        write(&path, &title(new)).unwrap_or_else(|e| panic!("{ext}: {e}"));
        let (Some(was), Some(is)) = (ffmpeg_hash(&original), ffmpeg_hash(&path)) else {
            return;
        };
        println!("{ext}: ffmpeg {was} before, {is} after");
        assert_eq!(was, is, "{ext}");

        let (name, args, marks): (&str, &[&str], &[&str]) = match ext {
            "flac" => ("metaflac", &["--list"], &["(PICTURE)"]),
            // mutagen-inspect shows no tags of a raw AAC stream; mid3v2 reads its ID3v2 tag.
            "aac" => ("mid3v2", &["-l"], &["APIC="]),
            _ => (
                "mutagen-inspect",
                &[],
                &["APIC=", "METADATA_BLOCK_PICTURE=", "covr="],
            ),
        };
        let (Some(was), Some(is)) = (tool(name, args, &original), tool(name, args, &path)) else {
            continue;
        };
        let pictures = |text: &str| {
            text.lines()
                .filter(|l| marks.iter().any(|m| l.contains(m)))
                .count()
        };
        let shown: Vec<&str> = is.lines().filter(|l| l.contains(new)).collect();
        println!(
            "{ext}: {name} shows {shown:?}, pictures {} before, {} after",
            pictures(&was),
            pictures(&is)
        );
        assert!(!shown.is_empty(), "{ext}: {is}");
        assert!(pictures(&was) > 0, "{ext}: {was}");
        assert_eq!(pictures(&was), pictures(&is), "{ext}");
    }
}

/// Appends what the decoder still gives, or only its next packet.
fn decode(decoder: &mut Decoder, out: &mut Vec<f32>, all: bool) {
    while decoder.next_frames(out).unwrap() && all {}
}

#[test]
fn a_file_that_is_being_played_plays_on() {
    let dir = test_dir("tag-lose-play");
    for ext in ["mp3", "flac", "ogg", "m4a"] {
        // Far more than the reader buffers, so most of it is read after the write.
        let mut args = vec!["-f", "lavfi", "-i", "anoisesrc=d=30:r=44100:seed=1"];
        args.extend(["-metadata", "title=Old"]);
        let Some(fixture) = ffmpeg_fixture(&args, &format!("lose-play.{ext}")) else {
            return;
        };
        let bytes = fs::read(fixture).unwrap();
        assert!(bytes.len() > 200_000, "{ext}: {}", bytes.len());
        let untouched = alone(&dir, &format!("{ext}-untouched"), ext, &bytes);
        let path = alone(&dir, ext, ext, &bytes);
        let mut heard = [Vec::new(), Vec::new()];
        for (samples, played) in heard.iter_mut().zip([&untouched, &path]) {
            let mut decoder = Decoder::open(played).unwrap();
            decode(&mut decoder, samples, false);
            if played == &path {
                write(&path, &title(&"new ".repeat(2000))).unwrap();
                assert!(fs::read(&path).unwrap() != bytes);
            }
            // The player's decoder cannot read on after a seek back from the end of an MP4
            // file, written or not: there the whole file is read after the seek alone.
            if ext != "m4a" {
                decode(&mut decoder, samples, true);
            }
            decoder.seek(std::time::Duration::ZERO).unwrap();
            decode(&mut decoder, samples, true);
        }
        let [want, got] = heard;
        assert!(want.len() > 1_000_000, "{ext}: {}", want.len());
        assert!(
            got == want,
            "{ext}: {} of {} samples",
            got.len(),
            want.len()
        );
    }
}

#[test]
fn support_goes_by_extension_and_content() {
    let dir = test_dir("tag-write-supported");
    let good = dir.join("a.wav");
    write_wav(&good, 4410);
    supported(&good).unwrap();
    let webm = dir.join("a.webm");
    std::fs::copy(&good, &webm).unwrap();
    let text = dir.join("a.mp3");
    std::fs::write(&text, "not audio, only words\n").unwrap();
    for path in [&webm, &text] {
        let got = supported(path);
        assert!(
            matches!(got, Err(TagWriteError::Unsupported)),
            "{path:?}: {got:?}"
        );
    }
    assert!(supported(&dir.join("gone.wav")).is_err());
}

/// The messages of the numbers stand in `tag_write.rs` alone, outside its tests.
#[test]
fn the_rule_for_numbers_stands_in_one_place() {
    fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy();
            if path.is_dir() {
                if name != "tests" {
                    collect(&path, out);
                }
            } else if path.extension().is_some_and(|e| e == "rs") && name != "tests.rs" {
                out.push(path);
            }
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    collect(&root, &mut files);
    assert!(!files.is_empty());
    let rules = ["Year must be a number", "Track must be a number"];
    let mut places: Vec<(&str, String)> = Vec::new();
    for path in &files {
        let text = fs::read_to_string(path).unwrap();
        let kept: String = text
            .lines()
            .take_while(|line| !line.contains("mod tests"))
            .collect::<Vec<_>>()
            .join("\n");
        let name = path.strip_prefix(&root).unwrap().display().to_string();
        for rule in rules {
            for _ in 0..kept.matches(rule).count() {
                places.push((rule, name.clone()));
            }
        }
    }
    for rule in rules {
        let found: Vec<&str> = places
            .iter()
            .filter(|(r, _)| *r == rule)
            .map(|(_, p)| p.as_str())
            .collect();
        assert_eq!(found, ["library/tag_write.rs"], "{rule}");
    }
}

#[test]
fn texts_become_an_edit() {
    let keep = TagEdit::default;
    let set = |v: &str| Change::Set(v.to_string());
    let one_text = |field: usize, v: Option<&'static str>| {
        let mut t = TagText::default();
        match field {
            0 => t.title = v,
            1 => t.artist = v,
            2 => t.album = v,
            3 => t.album_artist = v,
            _ => t.genre = v,
        }
        t
    };
    let text_edit = |field: usize, change: Change<String>| {
        let mut e = keep();
        match field {
            0 => e.title = change,
            1 => e.artist = change,
            2 => e.album = change,
            3 => e.album_artist = change,
            _ => e.genre = change,
        }
        e
    };
    for field in 0..5 {
        let cases: [(Option<&str>, Result<TagEdit, &'static str>); 4] = [
            (None, Ok(keep())),
            (Some(""), Ok(text_edit(field, Change::Clear))),
            (Some("   "), Ok(text_edit(field, Change::Clear))),
            (Some("  New  "), Ok(text_edit(field, set("New")))),
        ];
        for (typed, want) in cases {
            assert_eq!(one_text(field, typed).edit(), want, "{field} {typed:?}");
        }
    }
    let year = |v: Option<&'static str>| TagText {
        year: v,
        ..Default::default()
    };
    let track = |v: Option<&'static str>| TagText {
        track_no: v,
        ..Default::default()
    };
    let year_err = || Err("Year must be a number from 1 to 9999");
    let track_err = || Err("Track must be a number from 1 to 65535");
    let year_cases: [(Option<&str>, Result<TagEdit, &'static str>); 10] = [
        (None, Ok(keep())),
        (
            Some(""),
            Ok(TagEdit {
                year: Change::Clear,
                ..keep()
            }),
        ),
        (
            Some("   "),
            Ok(TagEdit {
                year: Change::Clear,
                ..keep()
            }),
        ),
        (
            Some(" 1999 "),
            Ok(TagEdit {
                year: Change::Set(1999),
                ..keep()
            }),
        ),
        (
            Some("1"),
            Ok(TagEdit {
                year: Change::Set(1),
                ..keep()
            }),
        ),
        (
            Some("9999"),
            Ok(TagEdit {
                year: Change::Set(9999),
                ..keep()
            }),
        ),
        (Some("0"), year_err()),
        (Some("10000"), year_err()),
        (Some("-1"), year_err()),
        (Some("20x3"), year_err()),
    ];
    for (typed, want) in year_cases {
        assert_eq!(year(typed).edit(), want, "year {typed:?}");
    }
    let track_cases: [(Option<&str>, Result<TagEdit, &'static str>); 8] = [
        (None, Ok(keep())),
        (
            Some(""),
            Ok(TagEdit {
                track_no: Change::Clear,
                ..keep()
            }),
        ),
        (
            Some("   "),
            Ok(TagEdit {
                track_no: Change::Clear,
                ..keep()
            }),
        ),
        (
            Some(" 7 "),
            Ok(TagEdit {
                track_no: Change::Set(7),
                ..keep()
            }),
        ),
        (
            Some("1"),
            Ok(TagEdit {
                track_no: Change::Set(1),
                ..keep()
            }),
        ),
        (
            Some("65535"),
            Ok(TagEdit {
                track_no: Change::Set(65535),
                ..keep()
            }),
        ),
        (Some("0"), track_err()),
        (Some("65536"), track_err()),
    ];
    for (typed, want) in track_cases {
        assert_eq!(track(typed).edit(), want, "track {typed:?}");
    }
    // Both numbers wrong: the message of the track, as File info gives it.
    for (y, t) in [("0", "0"), ("20x3", "65536")] {
        let both = TagText {
            year: Some(y),
            track_no: Some(t),
            ..Default::default()
        };
        assert_eq!(both.edit(), track_err(), "{y} {t}");
    }
}
