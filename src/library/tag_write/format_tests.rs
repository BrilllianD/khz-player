//! What is written into each format, what is kept and what is refused.

use std::collections::BTreeMap;
use std::path::PathBuf;

use super::fixtures::*;
use super::raw::{Item, Listing};
use super::tests::{kind_of, written};
use super::*;

fn list(path: &Path) -> Listing {
    let kind = kind_of(path);
    raw::list(&mut File::open(path).unwrap(), kind).unwrap_or_else(|e| panic!("{path:?}: {e}"))
}

/// The bytes outside the tag, joined.
fn outside(path: &Path, listing: &Listing) -> Vec<u8> {
    let bytes = std::fs::read(path).unwrap();
    listing
        .rest
        .iter()
        .flat_map(|r| &bytes[r.start as usize..r.end as usize])
        .copied()
        .collect()
}

fn put(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

fn no_temp_files(dir: &Path) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let name = entry.unwrap().file_name();
        assert!(!name.to_string_lossy().starts_with('.'), "left: {name:?}");
    }
}

fn title(value: &str) -> TagEdit {
    TagEdit {
        title: Change::Set(value.into()),
        ..Default::default()
    }
}

/// Writes `edit` and compares the raw lists: everything that was not edited is still there.
fn kept(path: &Path, edit: &TagEdit) -> (Listing, Listing, Written) {
    let before = list(path);
    let sound = outside(path, &before);
    let written = write(path, edit).unwrap_or_else(|e| panic!("{path:?}: {e}"));
    let after = list(path);
    assert!(outside(path, &after) == sound, "{path:?}: outside the tag");
    assert_eq!(after.offsets, before.offsets, "{path:?}");
    let kind = kind_of(path);
    let edited: Vec<&str> = Field::ALL
        .into_iter()
        .filter(|&f| edit.changes(f))
        .flat_map(|f| f.names(kind).iter().copied())
        .collect();
    let others = |l: &Listing| {
        let mut items: Vec<Item> = l
            .items
            .iter()
            .filter(|i| !edited.contains(&i.key.as_str()) && i.key != "meta:hdlr")
            .cloned()
            .collect();
        items.sort();
        items
    };
    let (was, mut is) = (others(&before), others(&after));
    for item in was {
        let found = is.iter().position(|i| *i == item);
        is.remove(found.unwrap_or_else(|| panic!("{path:?}: lost {item:?}")));
    }
    if before.tagged {
        assert_eq!(is, [], "{path:?}: new items");
    }
    (before, after, written)
}

fn refused(path: &Path, edit: &TagEdit) -> TagWriteError {
    let bytes = std::fs::read(path).unwrap();
    let error = match write(path, edit) {
        Ok(_) => panic!("{path:?} was written"),
        Err(e) => e,
    };
    assert!(std::fs::read(path).unwrap() == bytes, "{path:?} changed");
    no_temp_files(path.parent().unwrap());
    error
}

const OLD_FRAMES: &[(&str, &str)] = &[
    ("TIT2", "Old"),
    ("TPE1", "One"),
    ("TALB", "Alb"),
    ("TPE2", "Band"),
    ("TCON", "Rock"),
    ("TYER", "2003"),
    ("TRCK", "3/12"),
];

fn old_frames(v: u8) -> Vec<Vec<u8>> {
    OLD_FRAMES
        .iter()
        .map(|(id, value)| frame(v, id, &latin(value)))
        .collect()
}

/// A file of the extension `ext` with all seven fields, or with none of them.
fn fixture(test: &str, ext: &str, tagged: bool) -> Option<Vec<u8>> {
    if !tagged {
        let bare = sound(test, ext)?;
        // An AAC file without a tag cannot be given one (see `an_aac_without_a_tag_is_refused`):
        // its fields are set into a tag that holds something else.
        return Some(match ext {
            "aac" => [id3(3, &[frame(3, "PRIV", b"o\0x")]), bare].concat(),
            _ => bare,
        });
    }
    let named = [
        ("title", "Old"),
        ("artist", "One"),
        ("album", "Alb"),
        ("album_artist", "Band"),
        ("genre", "Rock"),
        ("date", "2003"),
        ("track", "3/12"),
    ];
    Some(match ext {
        "ogg" | "opus" | "m4a" | "mp4" => sound_tagged(test, ext, &named)?,
        "flac" => flac(
            &sound(test, ext)?,
            b"v",
            Some(&[
                b"TITLE=Old",
                b"ARTIST=One",
                b"ALBUM=Alb",
                b"ALBUMARTIST=Band",
                b"GENRE=Rock",
                b"DATE=2003",
                b"TRACKNUMBER=3/12",
                b"MY KEY=x",
            ]),
            &[(6, flac_picture(3, "image/png", "front", 1, PNG))],
        ),
        _ => {
            let mut frames = old_frames(3);
            frames.push(frame(3, "COMM", b"\0eng\0hello"));
            frames.push(frame(3, "PRIV", b"owner\0\x01\x02\xff\x00\x03"));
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

fn edit_of(field: Field) -> (TagEdit, String) {
    let mut edit = TagEdit::default();
    let text = "Новый é".to_string();
    let value = match field {
        Field::Year => {
            edit.year = Change::Set(1999);
            "1999".to_string()
        }
        Field::Track => {
            edit.track_no = Change::Set(7);
            "7".to_string()
        }
        _ => {
            *match field {
                Field::Title => &mut edit.title,
                Field::Artist => &mut edit.artist,
                Field::Album => &mut edit.album,
                Field::AlbumArtist => &mut edit.album_artist,
                _ => &mut edit.genre,
            } = Change::Set(text.clone());
            text
        }
    };
    (edit, value)
}

fn cleared(field: Field) -> TagEdit {
    let mut edit = TagEdit::default();
    match field {
        Field::Title => edit.title = Change::Clear,
        Field::Artist => edit.artist = Change::Clear,
        Field::Album => edit.album = Change::Clear,
        Field::AlbumArtist => edit.album_artist = Change::Clear,
        Field::Genre => edit.genre = Change::Clear,
        Field::Year => edit.year = Change::Clear,
        Field::Track => edit.track_no = Change::Clear,
    }
    edit
}

fn shows(track: &Track, field: Field) -> Option<String> {
    match field {
        Field::Title => track.title.clone(),
        Field::Artist => track.artist.clone(),
        Field::Album => track.album.clone(),
        Field::AlbumArtist => track.album_artist.clone(),
        Field::Genre => track.genre.clone(),
        Field::Year => track.year.map(|y| y.to_string()),
        Field::Track => track.track_no.map(|n| n.to_string()),
    }
}

/// The value the raw list has for a field written as `value`, over a total of 12 or none.
fn raw_value(kind: FileType, field: Field, value: &str, total: bool) -> Vec<u8> {
    match (kind, field) {
        (FileType::Mp4, Field::Track) => {
            let number: u16 = value.parse().unwrap();
            let total: u16 = if total { 12 } else { 0 };
            [&[0; 10][..], &number.to_be_bytes(), &total.to_be_bytes()].concat()
        }
        (FileType::Mp4, _) => [&[0, 0, 0, 1, 0, 0, 0, 0], value.as_bytes()].concat(),
        (_, Field::Track) if total => format!("{value}/12").into_bytes(),
        _ => value.as_bytes().to_vec(),
    }
}

#[test]
fn every_format_sets_changes_and_clears_every_field() {
    let dir = crate::config::test_dir("tag-write-table");
    let mut failures = Vec::new();
    for (content, ext) in written() {
        let (Some(bare), Some(full)) = (
            fixture("table", content, false),
            fixture("table", content, true),
        ) else {
            return;
        };
        for field in Field::ALL {
            for mode in ["set", "change", "clear"] {
                let what = format!("{content} {ext} {mode} {field:?}");
                let (edit, value) = match mode {
                    "clear" => (cleared(field), None),
                    _ => {
                        let (edit, value) = edit_of(field);
                        (edit, Some(value))
                    }
                };
                let original = if mode == "set" { &bare } else { &full };
                let name = format!("{content}-{mode}-{field:?}.{ext}");
                let path = put(&dir, &name, original);
                let kind = kind_of(&path);
                let outcome = std::panic::catch_unwind(|| {
                    let (before, after, written) = kept(&path, &edit);
                    assert_eq!(shows(&written.track, field), value, "{what}: read back");
                    assert_eq!(written.track.path, path);
                    assert_eq!(written.old_stamp.1, original.len() as i64);
                    let names = field.names(kind);
                    let found: Vec<&Item> = after
                        .items
                        .iter()
                        .filter(|i| names.contains(&i.key.as_str()))
                        .collect();
                    match &value {
                        Some(value) => {
                            let total = before.items.iter().any(|i| i.key == names[0]);
                            let want = Item {
                                key: names[0].into(),
                                value: raw_value(kind, field, value, total),
                                status: 0,
                            };
                            assert_eq!(found, [&want], "{what}");
                        }
                        None => assert!(found.is_empty(), "{what}: {found:?}"),
                    }
                });
                if outcome.is_err() {
                    failures.push(what);
                }
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
    no_temp_files(&dir);
}

#[test]
fn an_empty_edit_writes_nothing_and_blank_text_clears() {
    let dir = crate::config::test_dir("tag-write-empty");
    let Some(full) = fixture("empty", "mp3", true) else {
        return;
    };
    let path = put(&dir, "a.mp3", &full);
    let inode = std::fs::metadata(&path).unwrap().ino();
    let written = write(&path, &TagEdit::default()).unwrap();
    assert_eq!(std::fs::metadata(&path).unwrap().ino(), inode);
    assert_eq!(written.track.title.as_deref(), Some("Old"));
    assert_eq!(written.old_stamp.1, full.len() as i64);

    let (_, after, written) = kept(&path, &title("  "));
    assert_eq!(written.track.title, None);
    assert!(!after.items.iter().any(|i| i.key == "TIT2"));
}

#[test]
fn the_same_edit_twice_and_back_again_gives_the_same_items() {
    let dir = crate::config::test_dir("tag-write-twice");
    for ext in ["mp3", "flac", "ogg", "m4a"] {
        let Some(full) = fixture("twice", ext, true) else {
            return;
        };
        let path = put(&dir, &format!("a.{}", ext.to_uppercase()), &full);
        let sorted = |mut items: Vec<Item>| {
            items.retain(|i| i.key != "meta:hdlr");
            items.sort();
            items
        };
        let (_, first, _) = kept(&path, &title("New"));
        let (_, second, _) = kept(&path, &title("New"));
        assert_eq!(sorted(first.items), sorted(second.items), "{ext}");
        let (_, back, _) = kept(&path, &title("Old"));
        assert_eq!(
            sorted(back.items),
            sorted(list_of(&full, &dir, ext)),
            "{ext}"
        );
    }
}

fn list_of(bytes: &[u8], dir: &Path, ext: &str) -> Vec<Item> {
    list(&put(dir, &format!("list.{ext}"), bytes)).items
}

/// The values of the comments `key`, in the order of the file.
fn values_of(path: &Path, key: &str) -> Vec<String> {
    let items = list(path).items.into_iter().filter(|i| i.key == key);
    items.map(|i| String::from_utf8(i.value).unwrap()).collect()
}

/// A FLAC, Ogg Vorbis or Opus file with exactly these comments, in their order.
fn commented(test: &str, ext: &str, comments: &[(&str, &str)]) -> Option<Vec<u8>> {
    use lofty::config::WriteOptions;
    use lofty::ogg::{OpusFile, VorbisFile};

    if ext == "flac" {
        let lines: Vec<String> = comments.iter().map(|(k, v)| format!("{k}={v}")).collect();
        let lines: Vec<&[u8]> = lines.iter().map(String::as_bytes).collect();
        return Some(flac(&sound(test, ext)?, b"v", Some(&lines), &[]));
    }
    let dir = crate::config::test_dir(&format!("tag-commented-{test}-{ext}"));
    let path = put(&dir, &format!("a.{ext}"), &sound_tagged(test, ext, &[])?);
    let mut reader = std::fs::File::open(&path).unwrap();
    macro_rules! set {
        ($kind:ty) => {{
            let mut file = <$kind>::read_from(&mut reader, ParseOptions::default()).unwrap();
            let tag = file.vorbis_comments_mut();
            tag.take_items().for_each(drop);
            for (key, value) in comments {
                tag.push(key.to_string(), value.to_string());
            }
            file.save_to_path(&path, WriteOptions::default()).unwrap();
        }};
    }
    match ext {
        "opus" => set!(OpusFile),
        _ => set!(VorbisFile),
    }
    Some(std::fs::read(path).unwrap())
}

#[test]
fn comments_that_are_not_edited_keep_their_order() {
    let dir = crate::config::test_dir("tag-write-order");
    let files = [
        ("flac", "flac"),
        ("ogg", "ogg"),
        ("opus", "opus"),
        ("ogg", "oga"),
        ("opus", "oga"),
    ];
    for (content, ext) in files {
        let artists = [("TITLE", "Old"), ("ARTIST", "One"), ("ARTIST", "Two")];
        // Removing the title of this one swaps the two composers, and no error tells it.
        let composers = [("COMPOSER", "One"), ("COMPOSER", "Two"), ("TITLE", "Old")];
        for (name, comments, key) in [
            ("artists", artists, "ARTIST"),
            ("composers", composers, "COMPOSER"),
        ] {
            let Some(bytes) = commented("order", content, &comments) else {
                return;
            };
            let path = put(&dir, &format!("{content}-{name}.{ext}"), &bytes);
            assert_eq!(values_of(&path, key), ["One", "Two"], "{ext} {name}");
            for new in ["First", "Second", "Third"] {
                write(&path, &title(new)).unwrap_or_else(|e| panic!("{ext} {name} {new}: {e}"));
                assert_eq!(values_of(&path, key), ["One", "Two"], "{ext} {name} {new}");
                assert_eq!(values_of(&path, "TITLE"), [new], "{ext} {name}");
            }
        }
    }
}

#[test]
fn entries_of_one_key_that_change_places_are_refused() {
    let listing = |values: &[&str], tagged| Listing {
        items: values
            .iter()
            .map(|v| Item {
                key: "COMPOSER".into(),
                value: v.as_bytes().to_vec(),
                status: 0,
            })
            .collect(),
        tagged,
        ..Default::default()
    };
    let edit = TagEdit::default();
    let same = |new: &[&str], tagged| {
        let old = listing(&["One", "Two"], tagged);
        same_items(&old, &listing(new, tagged), None, FileType::Flac, &edit)
    };
    same(&["One", "Two"], true).unwrap();
    for new in [&["Two", "One"][..], &["One"], &["One", "Two", "Three"]] {
        assert!(same(new, true).is_err(), "{new:?}");
    }
    // A new tag may hold more, around what was there.
    same(&["Zero", "One", "Three", "Two"], false).unwrap();
    assert!(same(&["Two", "Zero", "One"], false).is_err());
}

/// Entries that repeat under one key, in every format that has them, stay in their order and
/// the file is not refused.
#[test]
fn repeated_entries_of_every_format_are_written() {
    let dir = crate::config::test_dir("tag-write-repeated");
    let texts = |id: &str, values: [&[u8]; 2]| values.map(|v| frame(3, id, v));
    for (content, ext) in written() {
        let bytes = match content {
            "m4a" | "mp4" => {
                let Some(bare) = sound_tagged("repeated", content, &[("title", "Old")]) else {
                    return;
                };
                let two: [(u32, u32, &[u8]); 2] = [(1, 0, b"Two"), (1, 0, b"One")];
                let mut items = ilst_item(b"\xa9wrt", &two);
                items.extend(ilst_item(
                    b"covr",
                    &[(14, 0, PNG), (13, 0, b"\xff\xd8\xff\xe0j")],
                ));
                with_items(&bare, &items)
            }
            "flac" => {
                let Some(bare) = sound("repeated", content) else {
                    return;
                };
                flac(
                    &bare,
                    b"v",
                    Some(&[b"ARTIST=Two", b"TITLE=Old", b"ARTIST=One"]),
                    &[
                        (6, flac_picture(4, "image/png", "back", 1, PNG)),
                        (6, flac_picture(3, "image/png", "front", 1, PNG)),
                    ],
                )
            }
            "ogg" | "opus" => {
                let comments = [("ARTIST", "Two"), ("TITLE", "Old"), ("ARTIST", "One")];
                let Some(bytes) = commented("repeated", content, &comments) else {
                    return;
                };
                bytes
            }
            _ => {
                let Some(bare) = sound("repeated", content) else {
                    return;
                };
                // The title is behind the frames that repeat.
                let mut frames = Vec::new();
                frames.push(frame(3, "APIC", &apic(4, "back", "image/png", PNG)));
                frames.push(frame(3, "APIC", &apic(3, "front", "image/png", PNG)));
                frames.extend(texts("TXXX", [b"\0Zed\0z", b"\0Abc\0a"]));
                frames.extend(texts("COMM", [b"\0rus\0two", b"\0eng\0one"]));
                frames.push(frame(3, "TIT2", &latin("Old")));
                let tag = id3(3, &frames);
                match content {
                    "wav" => with_chunk(&bare, b"id3 ", &tag),
                    "aif" | "aiff" | "aifc" => with_chunk(&bare, b"ID3 ", &tag),
                    _ => [tag, bare].concat(),
                }
            }
        };
        let path = put(&dir, &format!("{content}.{ext}"), &bytes);
        for new in ["First", "Second"] {
            write(&path, &title(new)).unwrap_or_else(|e| panic!("{content} {ext} {new}: {e}"));
        }
    }
}

/// The values of the tag by key, without the keys in `but`.
fn by_key(path: &Path, but: &[&str]) -> BTreeMap<String, Vec<Vec<u8>>> {
    let mut map: BTreeMap<String, Vec<Vec<u8>>> = BTreeMap::new();
    for item in list(path).items {
        if !but.contains(&item.key.as_str()) {
            map.entry(item.key).or_default().push(item.value);
        }
    }
    map
}

/// A 2.3 tag with a frame of 2.4 becomes a 2.4 tag, and the entries that repeat stay in order.
#[test]
fn a_newer_frame_in_an_older_tag_keeps_the_order() {
    let dir = crate::config::test_dir("tag-write-newer");
    let Some(bare) = sound("newer", "mp3") else {
        return;
    };
    let comment = |v: &[u8]| frame(3, "COMM", v);
    let picture = |kind, description| {
        let content = apic(kind, description, "image/png", PNG);
        frame(3, "APIC", &content)
    };
    let title_frame = frame(3, "TIT2", &latin("Old"));
    let year = frame(3, "TYER", &latin("2003"));
    let day = frame(3, "TDAT", &latin("0201"));
    let sort = frame(3, "TSOP", &latin("Sort"));
    let dated = |one: Vec<u8>, two: Vec<u8>| {
        let (title, year, day, sort) = (&title_frame, &year, &day, &sort);
        [title, &one, &two, year, day, sort]
            .map(Vec::clone)
            .to_vec()
    };
    let inputs = [
        (
            "front",
            vec![
                comment(b"\0eng\0one"),
                comment(b"\0rus\0two"),
                title_frame.clone(),
                year.clone(),
                sort.clone(),
            ],
        ),
        (
            "comments",
            dated(comment(b"\0eng\0one"), comment(b"\0rus\0two")),
        ),
        ("pictures", dated(picture(4, "back"), picture(3, "front"))),
    ];
    for (name, frames) in inputs {
        let bytes = [id3(3, &frames), bare.clone()].concat();
        let path = put(&dir, &format!("{name}.mp3"), &bytes);
        let before = by_key(&path, &["TIT2"]);
        let year = tags::read(&path).year;
        assert_eq!(year, Some(2003), "{name}");
        for new in ["First", "Second"] {
            write(&path, &title(new)).unwrap_or_else(|e| panic!("{name} {new}: {e}"));
            assert_eq!(by_key(&path, &["TIT2"]), before, "{name} {new}");
            assert_eq!(values_of(&path, "TIT2"), [new], "{name}");
            assert_eq!(tags::read(&path).year, year, "{name} {new}");
        }
        for (change, expected) in [(Change::Set(1999), Some(1999)), (Change::Clear, None)] {
            put(&dir, &format!("{name}.mp3"), &bytes);
            let before = by_key(&path, &["date"]);
            let edit = TagEdit {
                year: change,
                ..Default::default()
            };
            write(&path, &edit).unwrap_or_else(|e| panic!("{name} {expected:?}: {e}"));
            assert_eq!(by_key(&path, &["date"]), before, "{name} {expected:?}");
            assert_eq!(tags::read(&path).year, expected, "{name}");
        }
    }
}

#[test]
fn a_link_is_followed_and_its_path_is_returned() {
    let dir = crate::config::test_dir("tag-write-link");
    let Some(full) = fixture("link", "mp3", true) else {
        return;
    };
    let real = put(&dir, "real.mp3", &full);
    let link = dir.join("link.mp3");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let written = write(&link, &title("New")).unwrap();
    assert_eq!(written.track.path, link);
    assert_eq!(written.track.added_at, None);
    assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
    assert_eq!(tags::read(&real).title.as_deref(), Some("New"));
}

#[test]
fn what_is_not_written_is_refused_before_the_copy() {
    let dir = crate::config::test_dir("tag-write-admit");
    let (Some(mp3), Some(opus)) = (sound("admit", "mp3"), sound("admit", "opus")) else {
        return;
    };
    let oga = crate::audio::decoder::fixtures::ffmpeg_fixture(
        &["-f", "lavfi", "-i", "sine=duration=0.2", "-c:a", "flac"],
        "admit.oga",
    )
    .unwrap();
    let video = crate::audio::decoder::fixtures::ffmpeg_fixture(
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc=s=64x64:d=0.5",
            "-f",
            "lavfi",
            "-i",
            "sine=duration=0.5",
            "-c:v",
            "mpeg4",
            "-c:a",
            "aac",
        ],
        "admit-video.mp4",
    )
    .unwrap();
    let mut cases: Vec<(&str, Vec<u8>)> = vec![
        ("text.mp3", b"just some words, no sound\n".to_vec()),
        ("a.txt", mp3.clone()),
        ("a.webm", mp3.clone()),
        ("flac.oga", std::fs::read(oga).unwrap()),
        ("opus.ogg", opus),
        ("sound.flac", mp3),
        ("video.mp4", std::fs::read(video).unwrap()),
    ];
    let encoders = std::process::Command::new("ffmpeg")
        .args(["-hide_banner", "-encoders"])
        .output()
        .unwrap();
    if String::from_utf8_lossy(&encoders.stdout).contains("libspeex") {
        let speex = crate::audio::decoder::fixtures::ffmpeg_fixture(
            &["-f", "lavfi", "-i", "sine=duration=0.2", "-c:a", "libspeex"],
            "admit-speex.oga",
        )
        .unwrap();
        cases.push(("speex.oga", std::fs::read(speex).unwrap()));
    }
    for (name, bytes) in cases {
        let path = put(&dir, name, &bytes);
        let error = refused(&path, &title("New"));
        assert!(
            matches!(error, TagWriteError::Unsupported),
            "{name}: {error}"
        );
    }
    let links = crate::audio::decoder::fixtures::chained_fixture(
        &[("libvorbis", 44100, "0.2"), ("libvorbis", 48000, "0.2")],
        "admit-chained.ogg",
    )
    .unwrap();
    let links = std::fs::read(links).unwrap();
    for name in ["chained.ogg", "chained.oga"] {
        let chained = put(&dir, name, &links);
        let error = refused(&chained, &title("New"));
        assert!(matches!(error, TagWriteError::Chained), "{name}: {error}");
    }
}

/// lofty estimates the duration of an AAC file from its length, and counts the ten bytes of the
/// header of an ID3v2 tag as sound: with a new tag the file reads as longer than it was.
#[test]
fn an_aac_without_a_tag_is_refused() {
    let dir = crate::config::test_dir("tag-write-aac");
    let Some(bare) = sound("aac", "aac") else {
        return;
    };
    let path = put(&dir, "a.aac", &bare);
    let error = refused(&path, &title("New"));
    assert!(error.to_string().contains("duration"), "{error}");
}

/// Old Russian text as CP1251 bytes under the name of Latin-1.
fn cp1251() -> Vec<Vec<u8>> {
    vec![
        frame(3, "TIT2", b"\0\xcf\xe5\xf1\xed\xff"),
        frame(3, "TPE1", b"\0\xc3\xf0\xf3\xef\xef\xe0"),
    ]
}

/// Frames a tag may hold beside the seven fields.
fn odd(v: u8) -> Vec<Vec<u8>> {
    let pic = |id, mime, description| frame(v, "APIC", &apic(id, description, mime, PNG));
    vec![
        frame(v, "TXXX", b"\0MusicBrainz Album Id\0abc-1"),
        frame(v, "COMM", b"\0eng\0hello"),
        frame(v, "COMM", b"\0engid3v2\0two"),
        frame(v, "PRIV", b"owner\0\x01\x02\xff\x00\x03"),
        frame(v, "UFID", b"http://mb.org\0id-7"),
        frame(v, "USLT", b"\0eng\0la la\nla"),
        frame(v, "POPM", b"me@x\0\xc4\0\0\0\x05"),
        frame(v, "WOAR", b"http://a.b"),
        frame(v, "WXXX", b"\0d\0http://c.d"),
        frame(v, "MCDI", b"\x01\x02\x03"),
        frame(v, "GEOB", b"\0a/b\0f\0d\0xyz"),
        frame(v, "PCNT", b"\0\0\0\x07"),
        frame(v, "XXXY", b"\x01\x02zz"),
        pic(3, "image/png", "front"),
        pic(4, "image/jpeg", "back"),
        pic(3, "image/jpg", "front2"),
    ]
}

fn tagged(v: u8, more: Vec<Vec<u8>>) -> Vec<u8> {
    let mut frames = old_frames(v);
    frames.extend(more);
    id3(v, &frames)
}

#[test]
fn id3_tags_are_kept_or_refused() {
    let dir = crate::config::test_dir("tag-write-id3");
    let Some(bare) = sound("id3", "mp3") else {
        return;
    };
    let with = |tag: Vec<u8>| [tag, bare.clone()].concat();
    let chapter = [
        b"c1\0".to_vec(),
        [0, 900, u32::MAX, u32::MAX]
            .into_iter()
            .flat_map(u32::to_be_bytes)
            .collect(),
        frame(3, "TIT2", &latin("Ch")),
    ]
    .concat();
    let mut v23 = vec![
        frame(3, "TDAT", &latin("0605")),
        frame(3, "TIME", &latin("1230")),
        frame(3, "CHAP", &chapter),
    ];
    v23.extend(odd(3));
    let mut v24 = vec![
        frame(4, "TDRC", &utf8("2003-05-06")),
        frame(4, "TCOM", &utf8("One\0Two")),
        frame(4, "RVA2", b"track\0\x01\0\x10\0"),
        frame(4, "TMCL", &utf8("bass\0Al")),
        frame(4, "TDRL", &utf8("2004-01-01")),
    ];
    v24.extend(odd(4));
    let v22 = id3(
        2,
        &[
            frame(2, "TT2", &latin("Old")),
            frame(2, "TP1", &latin("One")),
            frame(2, "TAL", &latin("Alb")),
            frame(2, "TRK", &latin("3/12")),
            frame(2, "TYE", &latin("2003")),
            frame(2, "TCO", &latin("(17)")),
            frame(2, "TXX", b"\0k\0v"),
            frame(2, "COM", b"\0eng\0hi"),
            frame(2, "PIC", &[b"\0PNG\x03\0", PNG].concat()),
        ],
    );
    let v24_multi = id3(
        4,
        &[
            frame(4, "TIT2", &utf8("Old")),
            frame(4, "TPE1", &utf8("One\0Two")),
            frame(4, "TCON", &utf8("Rock\0Pop")),
        ],
    );
    let one = |id: &str, content: &[u8]| tagged(3, vec![frame(3, id, content)]);
    // Sizes are those before unsynchronisation, which puts a NUL after each 0xFF.
    let unsynced: Vec<u8> = [
        frame(3, "TIT2", b"\x01\xff\xfeO\0l\0d\0"),
        frame(3, "PRIV", b"o\0\xff\xfb\x01"),
    ]
    .concat()
    .into_iter()
    .flat_map(|b| std::iter::once(b).chain((b == 0xff).then_some(0)))
    .collect();
    let keep = [
        ("v23", with(tagged(3, v23))),
        ("v24", with(tagged(4, v24))),
        ("v24multi", with(v24_multi)),
        ("v22", with(v22)),
        ("cp1251", with(id3(3, &cp1251()))),
        ("number", with(one("TLEN", &latin("3000")))),
        (
            "badyear",
            with(id3(3, &[frame(3, "TYER", &latin("unknown"))])),
        ),
        (
            "year0",
            with(tagged(3, vec![frame(3, "TDAT", &latin("0000"))])),
        ),
        ("jpg", with(one("APIC", &apic(3, "", "image/jpg", PNG)))),
        ("trail", with(one("TCOM", b"\x01\xff\xfeA\0\0\0"))),
        ("unsync", with(id3_flagged(3, 0x80, &unsynced))),
        ("rvad", with(one("RVAD", b"\x03\x10\0\x01\0\x01\0\0\0\0"))),
        ("none", bare.clone()),
        ("v1only", [bare.clone(), id3v1()].concat()),
        (
            "apeonly",
            [
                bare.clone(),
                ape(&[("Title", "Old ape"), ("Custom", "keep")]),
            ]
            .concat(),
        ),
        (
            "v2ape1",
            [
                with(tagged(3, odd(3))),
                ape(&[("Title", "Old ape"), ("REPLAYGAIN_TRACK_GAIN", "-3 dB")]),
                id3v1(),
            ]
            .concat(),
        ),
    ];
    for (name, bytes) in &keep {
        let path = put(&dir, &format!("{name}.mp3"), bytes);
        let was = tags::read(&path);
        let (_, after, written) = kept(&path, &title("New"));
        assert_eq!(written.track.title.as_deref(), Some("New"), "{name}");
        assert_eq!(written.track.artist, was.artist, "{name}");
        assert_eq!(written.track.year, was.year, "{name}");
        assert_eq!(written.track.track_no, was.track_no, "{name}");
        let version = match *name {
            "v24" | "v24multi" | "none" | "v1only" | "apeonly" => 4,
            _ => 3,
        };
        assert_eq!(after.id3_version, Some(version), "{name}");
    }
    // Frames that only 2.4 has make the tag 2.4.
    for (name, id) in [("tsop", "TSOP"), ("tsoa", "TSOA"), ("tdrc", "TDRC")] {
        let mut frames = vec![
            frame(3, "TIT2", &latin("Old")),
            frame(3, id, &latin("2003")),
        ];
        frames.push(frame(3, "TORY", &latin("1990")));
        frames.push(frame(3, "IPLS", &latin("prod\0Bob")));
        let path = put(&dir, &format!("{name}.mp3"), &with(id3(3, &frames)));
        let (_, after, _) = kept(&path, &title("New"));
        assert_eq!(after.id3_version, Some(4), "{name}");
    }

    let cut = |content: &[u8]| one("COMM", content);
    let refuse = [
        (
            "dupcomm",
            tagged(
                3,
                vec![
                    frame(3, "COMM", b"\0eng\0one"),
                    frame(3, "COMM", b"\0eng\0two"),
                ],
            ),
        ),
        (
            "duptxxx",
            tagged(
                3,
                vec![frame(3, "TXXX", b"\0k\0one"), frame(3, "TXXX", b"\0k\0two")],
            ),
        ),
        (
            "duptpe1",
            tagged(4, vec![frame(4, "TPE1", &utf8("Second"))]),
        ),
        ("empty", one("TENC", b"")),
        (
            "datalength",
            tagged(
                4,
                vec![frame_flagged(
                    4,
                    "TCOM",
                    &[&syncsafe(4)[..], &utf8("abc")].concat(),
                    1,
                )],
            ),
        ),
        (
            "outdated",
            id3(
                2,
                &[
                    frame(2, "TT2", &latin("Old")),
                    frame(2, "CRM", b"o\0c\0\x01"),
                ],
            ),
        ),
        ("shortcomm", cut(b"\0en")),
        ("shortpic", one("APIC", b"\0image/png")),
    ];
    for (name, tag) in refuse {
        let path = put(&dir, &format!("{name}.mp3"), &with(tag));
        refused(&path, &title("New"));
    }
    // Text the reader changes does not read back.
    for value in ["??", "Ïåñíÿ", "a\0b"] {
        let path = put(&dir, "lost.mp3", &with(tagged(3, vec![])));
        let error = refused(&path, &title(value));
        assert!(
            matches!(error, TagWriteError::CheckFailed(_)),
            "{value:?}: {error}"
        );
    }
    // With the last frame gone, the ID3v1 tag would show.
    let shadow = [
        id3(3, &[frame(3, "TIT2", &latin("Old"))]),
        bare.clone(),
        id3v1(),
    ]
    .concat();
    let path = put(&dir, "shadow.mp3", &shadow);
    let clear = cleared(Field::Title);
    let error = refused(&path, &clear);
    assert!(matches!(error, TagWriteError::CheckFailed(_)), "{error}");

    // At 44.1 kHz lofty cannot find the frames of Layer I.
    let mut layer1 = vec![0xff, 0xff, 0xc0, 0];
    layer1.resize(416, 0);
    let path = put(
        &dir,
        "a.mp1",
        &[tagged(3, vec![]), layer1.repeat(60)].concat(),
    );
    refused(&path, &title("New"));
}

#[test]
fn chunk_files_keep_their_other_chunks_and_old_tags() {
    let dir = crate::config::test_dir("tag-write-chunks");
    for (ext, magic) in [("wav", "info"), ("aiff", "text")] {
        let Some(bare) = sound("chunks", ext) else {
            return;
        };
        let old = match magic {
            "info" => with_chunk(&bare, b"LIST", b"INFOINAM\x04\0\0\0Old\0"),
            _ => with_chunk(&bare, b"NAME", b"Old"),
        };
        let path = put(&dir, &format!("{magic}.{ext}"), &old);
        assert_eq!(tags::read(&path).title.as_deref(), Some("Old"));
        let edit = TagEdit {
            artist: Change::Set("New".into()),
            ..Default::default()
        };
        let (_, after, written) = kept(&path, &edit);
        assert_eq!(written.track.title.as_deref(), Some("Old"), "{ext}");
        assert_eq!(after.id3_version, Some(4), "{ext}");
    }
}

#[test]
fn flac_and_ogg_comments_are_kept_or_refused() {
    let dir = crate::config::test_dir("tag-write-vorbis");
    let Some(bare) = sound("vorbis", "flac") else {
        return;
    };
    let comments: &[&[u8]] = &[
        b"TITLE=Old",
        b"ARTIST=One",
        b"ARTIST=Two",
        b"Album=Alb",
        b"GENRE=Rock",
        b"GENRE=Pop",
        b"tracknumber=03/12",
        b"DISCNUMBER=1/2",
        b"DATE=2003-05-06",
        b"MY KEY=x",
        b"PURL=http://a.b",
        b"replaygain_track_gain=-3.00 dB",
        b"COMMENT=a\nb",
    ];
    let picture = |kind, mime: &str, side| (6, flac_picture(kind, mime, "d", side, PNG));
    let full = flac(
        &bare,
        b"v",
        Some(comments),
        &[
            picture(3, "image/png", 1),
            picture(4, "image/jpg", 1),
            picture(3, "image/webp", 1),
        ],
    );
    // A cue sheet holds at least its lead-out, track 170.
    let mut cue_sheet = vec![0; 396 + 36];
    cue_sheet[395] = 1;
    cue_sheet[396 + 8] = 170;
    let old: Vec<Vec<u8>> = old_frames(3);
    let keep = [
        ("full", full.clone()),
        ("behind-id3", [id3(3, &old), full.clone()].concat()),
        ("noblock", flac(&bare, b"v", None, &[])),
        (
            "picture-only",
            flac(&bare, b"v", None, &[picture(3, "image/png", 1)]),
        ),
        (
            "id3-only",
            [id3(3, &old), flac(&bare, b"v", None, &[])].concat(),
        ),
        (
            "blocks",
            flac(
                &bare,
                b"a vendor",
                Some(&[b"TITLE=Old"]),
                &[
                    (2, b"testdata".to_vec()),
                    (5, cue_sheet),
                    (1, vec![0; 5000]),
                ],
            ),
        ),
        (
            "nosize",
            flac(&bare, b"v", Some(&[b"TITLE=Old"]), &[picture(3, "", 0)]),
        ),
    ];
    for (name, bytes) in &keep {
        let path = put(&dir, &format!("{name}.flac"), bytes);
        let (_, _, written) = kept(&path, &title("New"));
        assert_eq!(written.track.title.as_deref(), Some("New"), "{name}");
    }
    let refuse: [(&str, &[u8]); 4] = [
        ("noequals", b"noequals"),
        ("empty", b"EMPTY="),
        ("notutf8", b"BAD=\xff\xfe"),
        ("badpicture", b"METADATA_BLOCK_PICTURE=!!!"),
    ];
    for (name, comment) in refuse {
        let bytes = flac(&bare, b"v", Some(&[b"TITLE=Old", comment]), &[]);
        let path = put(&dir, &format!("{name}.flac"), &bytes);
        refused(&path, &title("New"));
    }

    for ext in ["ogg", "opus"] {
        let Some(full) = sound_tagged(
            "vorbis",
            ext,
            &[
                ("title", "Old"),
                ("MY KEY", "x"),
                ("comment", "a\nb"),
                ("track", "3/12"),
            ],
        ) else {
            return;
        };
        let path = put(&dir, &format!("full.{ext}"), &full);
        kept(&path, &title("New"));
        let mut pages = Vec::new();
        let mut p = 0;
        while p < full.len() {
            pages.push(p);
            let segments = usize::from(full[p + 26]);
            let body: usize = full[p + 27..p + 27 + segments]
                .iter()
                .map(|&s| usize::from(s))
                .sum();
            p += 27 + segments + body;
        }
        for (name, at) in [
            ("mid", pages[pages.len() / 2]),
            ("last", pages[pages.len() - 1]),
        ] {
            let mut damaged = full.clone();
            damaged[at..at + 4].copy_from_slice(b"XXXX");
            let path = put(&dir, &format!("{name}.{ext}"), &damaged);
            refused(&path, &title("New"));
        }
    }
}

#[test]
fn mp4_atoms_are_kept_or_refused() {
    let dir = crate::config::test_dir("tag-write-mp4");
    let named = [("title", "Old"), ("track", "3/12"), ("date", "2003-05-06")];
    let Some(tail) = sound_tagged("atoms", "m4a", &named) else {
        return;
    };
    let text = |name: &[u8], value: &str| ilst_item(name, &[(1, 0, value.as_bytes())]);
    let free = |name: &[u8], kind, value: &[u8]| {
        let full = |part: &[u8]| [&[0; 4][..], part].concat();
        let data = [&u32::to_be_bytes(kind)[..], &[0; 4], value].concat();
        atom(
            b"----",
            &[
                atom(b"mean", &full(b"com.apple.iTunes")),
                atom(b"name", &full(name)),
                atom(b"data", &data),
            ]
            .concat(),
        )
    };
    let items = [
        ilst_item(b"\xa9ART", &[(1, 0, b"One"), (1, 0, b"Two")]),
        ilst_item(b"disk", &[(0, 0, b"\0\0\0\x01\0\x02")]),
        ilst_item(b"cpil", &[(21, 0, b"\x01")]),
        ilst_item(b"tmpo", &[(21, 0, b"\0\x78")]),
        ilst_item(b"cnID", &[(21, 0, b"\0\0\0\x4d")]),
        ilst_item(b"covr", &[(14, 0, PNG), (13, 0, PNG)]),
        free(b"MB Id", 1, b"abc"),
        free(b"BIN", 0, b"\x01\x02\xff"),
        text(b"purl", "http://a.b"),
    ]
    .concat();
    let mut keep = vec![("tail", with_items(&tail, &items))];
    for ext in ["alac.m4a", "front.m4a", "frag.mp4"] {
        let Some(bytes) = sound("atoms", ext) else {
            return;
        };
        keep.push((ext, bytes));
    }
    let fragmented = keep.pop().unwrap().1;
    for (name, bytes) in &keep {
        let path = put(&dir, &format!("keep-{name}.m4a"), bytes);
        let (_, _, written) = kept(&path, &title("New"));
        assert_eq!(written.track.title.as_deref(), Some("New"), "{name}");
    }
    let refuse = [
        (
            "locale",
            ilst_item(b"\xa9wrt", &[(1, 0x5553_0409, b"Composer")]),
        ),
        ("emptyatom", text(b"\xa9cmt", "")),
        ("nodata", b"\0\0\0\x0cabcd\x01\x02\x03\x04".to_vec()),
    ];
    for (name, items) in refuse {
        let path = put(&dir, &format!("{name}.m4a"), &with_items(&tail, &items));
        refused(&path, &title("New"));
    }
    let path = put(&dir, "frag.mp4", &fragmented);
    refused(&path, &title("New"));
    // Offsets inside the fragments are counted from each `moof`, those of the index from the
    // start of the file.
    let Some(based) = sound("atoms", "dbm.mp4") else {
        return;
    };
    let path = put(&dir, "dbm.mp4", &based);
    let error = refused(&path, &title(&"long ".repeat(400)));
    assert!(error.to_string().contains("fragmented"), "{error}");
}

/// Tags and atoms that players and old programs write: a title is written and everything else
/// is kept.
#[test]
fn unusual_tags_and_atoms_are_kept() {
    let dir = crate::config::test_dir("tag-write-unusual");
    let Some(bare) = sound("unusual", "mp3") else {
        return;
    };
    let base = |text: fn(&str) -> Vec<u8>| {
        [
            ("TIT2", "Old"),
            ("TPE1", "One"),
            ("TALB", "Alb"),
            ("TRCK", "3/12"),
            ("TCON", "Rock"),
            ("TPOS", "1/2"),
        ]
        .map(|(id, value)| frame(3, id, &text(value)))
        .to_vec()
    };
    let with = |mut frames: Vec<Vec<u8>>, more: Vec<Vec<u8>>| {
        frames.extend(more);
        [id3(3, &frames), bare.clone()].concat()
    };
    let picture = |mime, description| frame(3, "APIC", &apic(3, description, mime, PNG));
    let tags_kept = [
        (
            "v23tcmp",
            with(
                base(utf16),
                vec![
                    frame(3, "TCMP", &latin("1")),
                    frame(3, "TSO2", &latin("AS")),
                    frame(3, "TDOR", &latin("1990")),
                    frame(3, "TDRC", &latin("2003")),
                ],
            ),
        ),
        (
            "v23gen",
            with(
                base(latin)[..2].to_vec(),
                vec![
                    frame(3, "TCON", &latin("(17)Rock")),
                    frame(3, "TCOP", &latin("2003 me")),
                ],
            ),
        ),
    ];
    for (name, bytes) in &tags_kept {
        let path = put(&dir, &format!("{name}.mp3"), bytes);
        let was = tags::read(&path);
        let (_, _, written) = kept(&path, &title("New"));
        assert_eq!(written.track.title.as_deref(), Some("New"), "{name}");
        assert_eq!(written.track.genre, was.genre, "{name}");
        assert_eq!(written.track.year, was.year, "{name}");
    }
    // Two pictures of one type and description, which lofty might have merged: both stay.
    let path = put(
        &dir,
        "v23samepic.mp3",
        &with(
            base(latin),
            vec![picture("image/png", ""), picture("image/jpeg", "")],
        ),
    );
    let (_, after, _) = kept(&path, &title("New"));
    assert_eq!(after.items.iter().filter(|i| i.key == "APIC").count(), 2);
    // A picture whose description is UTF-16.
    let content = [&b"\x01image/png\0\x03\xff\xfea\0\0\0"[..], PNG].concat();
    let path = put(
        &dir,
        "v23picutf.mp3",
        &with(base(latin), vec![frame(3, "APIC", &content)]),
    );
    kept(&path, &title("New"));

    let Some(tail) = sound_tagged("unusual", "m4a", &[("title", "Old")]) else {
        return;
    };
    let item = |name: &[u8], kind, value: &[u8]| ilst_item(name, &[(kind, 0, value)]);
    let atoms_kept = [
        ("gnre", item(b"gnre", 0, b"\0\x12")),
        // A `covr` of type 0, which names no image format, is kept.
        ("covr0", item(b"covr", 0, PNG)),
        ("oddtype", item(b"odd1", 99, b"zz")),
        (
            "bigint",
            [
                item(b"plID", 21, b"\0\0\0\x01\x02\x03\x04\x05"),
                item(b"rtng", 21, b"\0\0"),
            ]
            .concat(),
        ),
        (
            "dup",
            [item(b"\xa9cmt", 1, b"a"), item(b"\xa9cmt", 1, b"b")].concat(),
        ),
    ];
    for (name, items) in atoms_kept {
        let path = put(&dir, &format!("{name}.m4a"), &with_items(&tail, &items));
        let was = tags::read(&path);
        if name == "gnre" {
            assert_eq!(was.genre.as_deref(), Some("Rock"));
        }
        let (_, _, written) = kept(&path, &title("New"));
        assert_eq!(written.track.title.as_deref(), Some("New"), "{name}");
        assert_eq!(written.track.genre, was.genre, "{name}");
    }
}

/// The check of `copy` as the edited copy of `original`.
fn checked(dir: &Path, name: &str, original: &[u8], copy: &[u8]) -> Result<(), TagWriteError> {
    let real = put(dir, name, original);
    let copy = put(dir, &format!("copy-of-{name}"), copy);
    let kind = FileType::from_path(&real).unwrap();
    check(&real, &copy, kind, &TagEdit::default())
}

fn replaced(bytes: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    let at = bytes
        .windows(from.len())
        .position(|w| w == from)
        .expect("in the fixture");
    let mut out = bytes.to_vec();
    out.splice(at..at + from.len(), to.iter().copied());
    out
}

#[test]
fn the_check_refuses_a_changed_byte_item_or_picture() {
    let dir = crate::config::test_dir("tag-write-check");
    let Some(bare) = sound("check", "wav") else {
        return;
    };
    let twice = frame(3, "PRIV", b"same\0one");
    let mut frames = old_frames(3);
    frames.extend([
        twice.clone(),
        twice.clone(),
        frame(3, "APIC", &apic(3, "front", "image/png", PNG)),
    ]);
    let original = with_chunk(
        &with_chunk(&bare, b"JUNK", b"keep me!"),
        b"id3 ",
        &id3(3, &frames),
    );
    checked(&dir, "same.wav", &original, &original).unwrap();

    let why = |copy: &[u8]| match checked(&dir, "a.wav", &original, copy) {
        Err(TagWriteError::CheckFailed(why)) => why,
        other => panic!("{other:?}"),
    };
    let mut sound_changed = original.clone();
    let at = 44 + 1000;
    sound_changed[at] ^= 0xff;
    assert!(
        why(&sound_changed).contains("sound"),
        "{}",
        why(&sound_changed)
    );
    let item = replaced(&original, b"Band", b"Bond");
    assert!(why(&item).contains("TPE2"), "{}", why(&item));
    let picture = replaced(&original, b"IEND", b"IENE");
    assert!(why(&picture).contains("APIC"), "{}", why(&picture));
    let rest = replaced(&original, b"keep me!", b"keep me?");
    assert!(why(&rest).contains("outside"), "{}", why(&rest));
    // One of two equal frames is gone.
    frames.remove(frames.len() - 2);
    let once = with_chunk(
        &with_chunk(&bare, b"JUNK", b"keep me!"),
        b"id3 ",
        &id3(3, &frames),
    );
    assert!(why(&once).contains("PRIV"), "{}", why(&once));
}

#[test]
fn an_id3_chunk_with_bytes_behind_its_tag_is_refused() {
    let dir = crate::config::test_dir("tag-write-behind");
    let tag = id3(3, &old_frames(3));
    for (ext, chunk) in [("wav", b"id3 "), ("aiff", b"ID3 ")] {
        let Some(bare) = sound("behind", ext) else {
            return;
        };
        let zeros = with_chunk(&bare, chunk, &[&tag[..], &[0; 7]].concat());
        kept(&put(&dir, &format!("zeros.{ext}"), &zeros), &title("New"));
        for (name, tail) in [("second", &tag[..]), ("data", b"\0\0\0x")] {
            let bytes = with_chunk(&bare, chunk, &[&tag[..], tail].concat());
            let path = put(&dir, &format!("{name}.{ext}"), &bytes);
            let error = refused(&path, &title("New"));
            assert!(
                error.to_string().contains("behind"),
                "{ext} {name}: {error}"
            );
        }
    }
}

#[test]
fn a_smaller_tag_is_written_before_other_chunks_of_a_wav() {
    let dir = crate::config::test_dir("tag-write-shrink");
    let Some(bare) = sound("shrink", "wav") else {
        return;
    };
    let long = "a long title ".repeat(200);
    let long = long.trim();
    let behind = |frames: &[Vec<u8>]| {
        let tagged = with_chunk(&bare, b"id3 ", &id3(3, frames));
        with_chunk(&tagged, b"LAST", b"keep me!")
    };
    let mut frames = old_frames(3);
    frames[0] = frame(3, "TIT2", &latin(long));
    let path = put(&dir, "smaller.wav", &behind(&frames));
    let (_, _, written) = kept(&path, &title("N"));
    assert_eq!(written.track.title.as_deref(), Some("N"));
    let only = behind(&[frame(3, "TIT2", &latin(long))]);
    let path = put(&dir, "cleared.wav", &only);
    let (_, after, written) = kept(&path, &cleared(Field::Title));
    assert_eq!(written.track.title, None);
    assert!(after.items.is_empty(), "{:?}", after.items);
}

#[test]
fn bytes_behind_the_comments_are_refused() {
    let dir = crate::config::test_dir("tag-write-remainder");
    let (Some(bare), Some(vorbis)) = (
        sound("remainder", "flac"),
        sound_tagged("remainder", "ogg", &[("title", "Old"), ("MY KEY", "x")]),
    ) else {
        return;
    };
    let block = [
        &1_u32.to_le_bytes()[..],
        b"v",
        &1_u32.to_le_bytes(),
        &9_u32.to_le_bytes(),
        b"TITLE=Old",
    ]
    .concat();
    for (name, tail) in [("zeros", &[0; 8][..]), ("data", b"\0\0hidden")] {
        let bytes = flac(&bare, b"v", None, &[(4, [&block[..], tail].concat())]);
        let path = put(&dir, &format!("{name}.flac"), &bytes);
        if name == "zeros" {
            kept(&path, &title("New"));
        } else {
            let error = refused(&path, &title("New"));
            assert!(error.to_string().contains("behind"), "{error}");
        }
    }

    // One comment less in the count: the last comment is left behind the others.
    let mut fewer = vorbis.clone();
    let start = fewer.windows(7).position(|w| w == b"\x03vorbis").unwrap() + 7;
    let vendor = u32::from_le_bytes(fewer[start..start + 4].try_into().unwrap()) as usize;
    let count = start + 4 + vendor;
    assert!(fewer[count] > 1);
    fewer[count] -= 1;
    let (at, length) = *ogg_pages(&fewer)
        .iter()
        .find(|(at, length)| (*at..at + length).contains(&count))
        .unwrap();
    ogg_checksum(&mut fewer, at, length);
    let path = put(&dir, "fewer.ogg", &fewer);
    let error = refused(&path, &title("New"));
    assert!(error.to_string().contains("behind"), "{error}");
}

#[test]
fn a_gap_in_the_page_numbers_is_refused() {
    let dir = crate::config::test_dir("tag-write-gap");
    for (content, ext) in [
        ("ogg", "ogg"),
        ("opus", "opus"),
        ("ogg", "oga"),
        ("opus", "oga"),
    ] {
        let Some(whole) = sound_tagged("gap", content, &[("title", "Old")]) else {
            return;
        };
        let mut gap = whole.clone();
        let (at, length) = *ogg_pages(&gap).last().unwrap();
        gap[at + 18] += 1;
        ogg_checksum(&mut gap, at, length);
        kept(
            &put(&dir, &format!("{content}-whole.{ext}"), &whole),
            &title("New"),
        );
        let path = put(&dir, &format!("{content}-gap.{ext}"), &gap);
        let error = refused(&path, &title("New"));
        let text = error.to_string();
        assert!(text.contains("page number"), "{content} {ext}: {text}");
    }
}

#[test]
fn the_only_comment_of_a_flac_is_cleared() {
    let dir = crate::config::test_dir("tag-write-only");
    let Some(bare) = sound("only", "flac") else {
        return;
    };
    let picture = [(6, flac_picture(3, "image/png", "front", 1, PNG))];
    for (name, more) in [("alone", &[][..]), ("picture", &picture[..])] {
        let bytes = flac(&bare, b"a vendor", Some(&[b"TITLE=Old"]), more);
        let path = put(&dir, &format!("{name}.flac"), &bytes);
        let before = list(&path);
        let written =
            write(&path, &cleared(Field::Title)).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(written.track.title, None, "{name}");
        let after = list(&path);
        assert_eq!(outside(&path, &after).len(), outside(&path, &before).len());
        assert!(
            after.items.iter().all(|i| i.key == "PICTURE"),
            "{:?}",
            after.items
        );
        assert_eq!(after.items.len(), more.len(), "{name}");
    }
    // With another comment the block stays, and its vendor with it.
    let bytes = flac(&bare, b"a vendor", Some(&[b"TITLE=Old", b"MY KEY=x"]), &[]);
    kept(&put(&dir, "other.flac", &bytes), &cleared(Field::Title));
}

#[test]
fn a_name_that_only_starts_like_a_field_is_another_item() {
    let dir = crate::config::test_dir("tag-write-names");
    let (Some(flac_bare), Some(mp3)) = (sound("names", "flac"), sound("names", "mp3")) else {
        return;
    };
    let bytes = flac(
        &flac_bare,
        b"v",
        Some(&[b"TITLE=Old", b"TITLE!SORT=old, the"]),
        &[],
    );
    let (_, after, _) = kept(&put(&dir, "a.flac", &bytes), &title("New"));
    assert!(after.items.iter().any(|i| i.key == "TITLE!SORT"));

    let mut frames = old_frames(3);
    frames.push(frame(3, "TXXX", b"\0ALBUMARTIST!X\0mine"));
    let bytes = [id3(3, &frames), mp3].concat();
    let edit = TagEdit {
        album_artist: Change::Set("New".into()),
        ..Default::default()
    };
    let (_, after, _) = kept(&put(&dir, "a.mp3", &bytes), &edit);
    assert!(after.items.iter().any(|i| i.key == "TXXX:ALBUMARTIST!X"));
}

/// lofty takes any MPEG frame near the start for the file: in a Matroska file with an MP3
/// attached, in a program stream, and in containers that the decoder's reader does not know. No
/// tag or zeros in front change that.
#[test]
fn another_container_named_mp3_or_aac_is_refused() {
    use crate::audio::decoder::fixtures::ffmpeg_fixture;

    let dir = crate::config::test_dir("tag-write-other-container");
    let Some(bare) = sound("other", "mp3") else {
        return;
    };
    let attached = put(&dir, "a.mp3", &bare);
    let sine = ["-f", "lavfi", "-i", "sine=duration=0.5"];
    let mut args = sine.to_vec();
    args.extend(["-c:a", "flac", "-attach", attached.to_str().unwrap()]);
    args.extend(["-metadata:s:t", "mimetype=audio/mpeg"]);
    let matroska = ffmpeg_fixture(&args, "other-attached.mka").unwrap();
    let tag = id3(4, &[frame(4, "TIT2", &utf8("Old"))]);

    let junk = [&[7; 90][..], &bare].concat();
    let zeros = [&[0; 64][..], &bare].concat();
    for (name, bytes) in [
        ("bare.mp3", &bare[..]),
        ("cut.mp3", &bare[50..]),
        ("junk.mp3", &junk),
        ("zeros.mp3", &zeros),
    ] {
        let path = put(&dir, name, bytes);
        write(&path, &title("New")).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(tags::read(&path).title.as_deref(), Some("New"), "{name}");
    }

    let made = |format: &[&str], name: &str| {
        // Five seconds: the readers take a shorter ASF or AVI for no MPEG at all.
        let args = [&["-f", "lavfi", "-i", "sine=duration=5"][..], format].concat();
        std::fs::read(ffmpeg_fixture(&args, name).unwrap()).unwrap()
    };
    let mov = made(&["-c:a", "libmp3lame", "-f", "mov"], "other.mov");
    let without_ftyp = mov[20..].to_vec();
    assert_eq!(&without_ftyp[..8], b"\0\0\0\x08wide");
    let sources = [
        ("matroska", std::fs::read(matroska).unwrap()),
        (
            "program mp2",
            made(&["-c:a", "mp2", "-f", "mpeg"], "other-mp2.mpg"),
        ),
        (
            "program mp3",
            made(&["-c:a", "libmp3lame", "-f", "mpeg"], "other-mp3.mpg"),
        ),
        (
            "caf",
            made(&["-c:a", "libmp3lame", "-f", "caf"], "other.caf"),
        ),
        ("mov without ftyp", without_ftyp),
        (
            "asf",
            made(&["-c:a", "libmp3lame", "-f", "asf"], "other.asf"),
        ),
        ("avi", made(&["-c:a", "mp2", "-f", "avi"], "other.avi")),
    ];
    let two_tags = [&tag[..], &tag].concat();
    let fronts: [(&str, &[u8]); 4] = [
        ("bare", &[]),
        ("id3", &tag),
        ("two id3", &two_tags),
        ("zeros", &[0; 64]),
    ];
    let mut wrong = Vec::new();
    for (case, source) in &sources {
        for (front, before) in fronts {
            let bytes = [before, source].concat();
            for name in ["x.mp3", "x.aac"] {
                let path = put(&dir, name, &bytes);
                let support = supported(&path);
                let result = write(&path, &title("New")).map(|w| w.track.title);
                let same = std::fs::read(&path).unwrap() == bytes;
                if !matches!(support, Err(TagWriteError::Unsupported))
                    || !matches!(result, Err(TagWriteError::Unsupported))
                    || !same
                {
                    wrong.push(format!(
                        "{case}, {front}, {name}: {support:?}, {result:?}, same bytes: {same}"
                    ));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    no_temp_files(&dir);
}

/// The marks that the files of the test above do not show, and where each may stand.
#[test]
fn a_mark_of_another_container_is_found_behind_tags_and_zeros() {
    let found = |bytes: &[u8]| starts_another_container(std::io::Cursor::new(bytes)).unwrap();
    for kind in [b"ftyp", b"moov", b"mdat", b"wide", b"free", b"skip"] {
        // A size of eight, and the size 0 of a box that runs to the end of the file.
        for size in [[0, 0, 0, 8], [0; 4]] {
            let bytes = [&size[..], kind, &[0; 8]].concat();
            assert!(found(&bytes), "{bytes:?}");
            assert!(found(&[&[0; 9000][..], &bytes].concat()), "{bytes:?}");
        }
    }
    assert!(found(b"FLV\x01\x05"));
    // A footer adds ten bytes to a tag.
    let footed = [&id3_flagged(4, 0x10, &[0; 4])[..], &[b'3'; 10], b"caff"].concat();
    assert!(found(&footed));
    // MP3 and AAC frames, alone and behind zeros, and words that are no box type there.
    for sound in [&[0xff, 0xfb, 0x90, 0x64][..], &[0xff, 0xf1, 0x50, 0x80]] {
        assert!(!found(sound));
        assert!(!found(&[&[0; 64][..], sound].concat()));
    }
    assert!(!found(b"free"));
    assert!(!found(&[0; 64]));
    assert!(!found(b""));
}

/// Every extension of the table against every kind of content. The expected results are written
/// out here, not taken from the table: a format that the table marks as written without proof is
/// a difference.
#[test]
fn key_check_only_proven_formats_are_written() {
    use crate::audio::decoder::fixtures::{chained_fixture, ffmpeg_fixture};
    use crate::library::formats::FORMATS;

    /// A content, the names it is written under and the names that find it chained.
    struct Content {
        name: &'static str,
        bytes: Vec<u8>,
        written: &'static [&'static str],
        chained: &'static [&'static str],
    }

    const MPEG: &[&str] = &["mp3", "mp2", "mp1", "MP3"];
    const AIFF: &[&str] = &["aif", "aiff", "aifc"];
    let mut contents = Vec::new();
    let mut add = |name, bytes, written, chained| {
        contents.push(Content {
            name,
            bytes,
            written,
            chained,
        });
    };

    let proven: [(&str, &[&str]); 11] = [
        ("mp3", MPEG),
        ("mp2", MPEG),
        ("mp1", MPEG),
        ("flac", &["flac"]),
        ("ogg", &["ogg", "oga"]),
        ("opus", &["opus", "oga"]),
        ("m4a", &["m4a", "mp4"]),
        ("aac", &["aac"]),
        ("wav", &["wav"]),
        ("aiff", AIFF),
        ("aifc", AIFF),
    ];
    for (content, written) in proven {
        let Some(bytes) = fixture("key", content, true) else {
            return;
        };
        add(content, bytes, written, &[]);
    }

    let sine: &[&str] = &["-f", "lavfi", "-i", "sine=duration=0.5"];
    let picture: &[&str] = &["-f", "lavfi", "-i", "testsrc=s=64x64:d=0.5"];
    let made = |args: &[&str], name: &str| {
        let path = ffmpeg_fixture(args, name).expect("ffmpeg");
        std::fs::read(path).unwrap()
    };
    for (name, codec, file) in [
        ("flac in oga", "flac", "key-flac.oga"),
        ("opus in webm", "libopus", "key-opus.webm"),
        ("flac in mka", "flac", "key-flac.mka"),
        ("aac in mkv", "aac", "key-aac.mkv"),
    ] {
        let args = [sine, &["-c:a", codec]].concat();
        add(name, made(&args, file), &[], &[]);
    }

    let mp3 = put(
        &crate::config::test_dir("tag-write-key-source"),
        "a.mp3",
        &sound("key", "mp3").expect("ffmpeg"),
    );
    let attach = [
        "-c:a",
        "flac",
        "-attach",
        mp3.to_str().unwrap(),
        "-metadata:s:t",
        "mimetype=audio/mpeg",
    ];
    let attached = made(&[sine, &attach].concat(), "key-attached.mka");
    add("mp3 attached in mka", attached, &[], &[]);

    for (name, format, file) in [
        ("video in mp4", "mp4", "key-video.mp4"),
        ("video in mkv", "matroska", "key-video.mkv"),
        ("video in mka", "matroska", "key-video.mka"),
    ] {
        let codecs = ["-c:v", "mpeg4", "-c:a", "aac", "-f", format];
        let args = [picture, sine, &codecs].concat();
        add(name, made(&args, file), &[], &[]);
    }

    let args = [sine, &["-c:a", "libmp3lame", "-f", "caf"]].concat();
    add("mp3 in caf", made(&args, "key-mp3.caf"), &[], &[]);
    let args = [sine, &["-c:a", "libmp3lame", "-f", "mov"]].concat();
    let mov = made(&args, "key-mp3.mov")[20..].to_vec();
    add("mp3 in mov without ftyp", mov, &[], &[]);

    let chains: [(&str, &str, u32, &[&str]); 2] = [
        ("vorbis chain", "libvorbis", 44100, &["ogg", "oga"]),
        ("opus chain", "libopus", 48000, &["opus", "oga"]),
    ];
    for (name, codec, rate, chained) in chains {
        let links = [(codec, rate, "0.2"), (codec, rate, "0.2")];
        let path = chained_fixture(&links, &format!("key-{codec}-chain.ogg")).expect("ffmpeg");
        add(name, std::fs::read(path).unwrap(), &[], chained);
    }
    add("text", b"just some words, no sound\n".to_vec(), &[], &[]);

    let names: Vec<&str> = FORMATS
        .iter()
        .map(|f| f.ext)
        .chain(["txt", "MP3"])
        .collect();
    let mut differences = Vec::new();
    let mut to_keep = Vec::new();
    for content in &contents {
        for name in content.written.iter().chain(content.chained) {
            assert!(names.contains(name), "no row for {name}");
        }
        let dir = crate::config::test_dir(&format!("tag-write-key-{}", content.name));
        for &ext in &names {
            let path = put(&dir, &format!("a.{ext}"), &content.bytes);
            let expected = if content.written.contains(&ext) {
                "written"
            } else if content.chained.contains(&ext) {
                "Chained"
            } else {
                "Unsupported"
            };
            let result = match write(&path, &title("New")) {
                Ok(_) => "written".to_string(),
                Err(TagWriteError::Unsupported) => "Unsupported".to_string(),
                Err(TagWriteError::Chained) => "Chained".to_string(),
                Err(e) => format!("error: {e}"),
            };
            let same = std::fs::read(&path).unwrap() == content.bytes;
            // A written file differs from what it was, a refused one does not.
            if result != expected || same == (expected == "written") {
                differences.push(format!(
                    "{} as a.{ext}: expected {expected}, got {result}, same bytes: {same}",
                    content.name
                ));
            }
        }
        no_temp_files(&dir);
        for &ext in content.written {
            to_keep.push((content, dir.join(format!("a.{ext}"))));
        }
    }
    assert!(differences.is_empty(), "{differences:#?}");

    for (content, path) in to_keep {
        std::fs::write(&path, &content.bytes).unwrap();
        kept(&path, &title("New"));
        no_temp_files(path.parent().unwrap());
    }
}
