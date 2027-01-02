//! Cover lookup: embedded picture (cached by content hash) or a cover file next to the track.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use lofty::config::{ParseOptions, ParsingMode};
use lofty::picture::{Picture, PictureType};
use lofty::prelude::*;
use lofty::probe::Probe;
use lofty::tag::Tag;

use super::tags::probe_as;

static SWEPT: std::sync::Once = std::sync::Once::new();

/// Cover of `track`: embedded front cover, else the first embedded JPEG/PNG (written once to
/// the cache), else `cover|folder|front.(jpg|jpeg|png)` in the track's directory.
pub fn find(track: &Path) -> Option<PathBuf> {
    let cache = cache_dir();
    SWEPT.call_once(|| sweep_leftovers(&cache, std::process::id()));
    find_in(track, &cache)
}

pub fn cache_dir() -> PathBuf {
    crate::config::project_dirs()
        .map(|d| d.cache_dir().join("art"))
        .unwrap_or_else(|| std::env::temp_dir().join("khz-player-art"))
}

/// Removes every cached cover except `keep` (the cover in use); a missing cache dir is fine.
pub fn clear_cache(keep: Option<&Path>) -> std::io::Result<()> {
    clear_dir(&cache_dir(), keep)
}

fn find_in(track: &Path, cache: &Path) -> Option<PathBuf> {
    embedded(track)
        .and_then(|d| cache_picture(&d, cache))
        .or_else(|| folder_cover(track_dir(track)?))
}

/// Folder of `track`; a bare relative path has an empty parent, which is the current dir.
fn track_dir(track: &Path) -> Option<&Path> {
    let dir = track.parent()?;
    Some(if dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        dir
    })
}

fn embedded(track: &Path) -> Option<Vec<u8>> {
    let opts = ParseOptions::new()
        .parsing_mode(ParsingMode::Relaxed)
        .read_cover_art(true)
        .read_properties(false)
        .max_junk_bytes(64 * 1024);
    let tagged = match probe_as(track, track, opts).and_then(Probe::read) {
        Ok(t) => t,
        Err(e) => {
            tracing::debug!("cover probe {}: {e}", track.display());
            return None;
        }
    };
    pick_picture(tagged.tags()).map(|p| p.data().to_vec())
}

fn pick_picture(tags: &[Tag]) -> Option<&Picture> {
    let pics = || {
        tags.iter()
            .flat_map(|t| t.pictures())
            .filter(|p| image_ext(p.data()).is_some())
    };
    pics()
        .find(|p| p.pic_type() == PictureType::CoverFront)
        .or_else(|| pics().next())
}

fn image_ext(data: &[u8]) -> Option<&'static str> {
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if data.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("jpg")
    } else {
        None
    }
}

/// FNV-1a 64: stable across Rust releases, so cache names survive upgrades.
fn fnv1a64(data: &[u8]) -> u64 {
    const PRIME: u64 = 0x100000001b3;
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in data {
        h ^= b as u64;
        h = h.wrapping_mul(PRIME);
    }
    h
}

fn cache_picture(data: &[u8], cache: &Path) -> Option<PathBuf> {
    let ext = image_ext(data)?;
    let hash = fnv1a64(data);
    let path = cache.join(format!("{hash:016x}.{ext}"));
    if fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() > 0) {
        return Some(path);
    }
    match crate::config::write_atomic(&path, data) {
        Ok(()) => Some(path),
        Err(e) => {
            tracing::debug!("cover cache {}: {e}", path.display());
            None
        }
    }
}

fn folder_cover(dir: &Path) -> Option<PathBuf> {
    let mut best: Option<((usize, String), PathBuf)> = None;
    for entry in fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::to_lowercase)
        else {
            continue;
        };
        let Some((stem, ext)) = name.rsplit_once('.') else {
            continue;
        };
        let Some(rank) = ["cover", "folder", "front"].iter().position(|s| *s == stem) else {
            continue;
        };
        if !matches!(ext, "jpg" | "jpeg" | "png") {
            continue;
        }
        let key = (rank, name);
        if best.as_ref().is_none_or(|(k, _)| key < *k) {
            best = Some((key, path));
        }
    }
    best.map(|(_, p)| p)
}

fn clear_dir(dir: &Path, keep: Option<&Path>) -> std::io::Result<()> {
    let entries = match fs::read_dir(dir) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        r => r?,
    };
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if Some(path.as_path()) == keep {
            continue;
        }
        // A cover worker may remove or rename an entry between read_dir and here.
        let removed = match entry.file_type() {
            Ok(t) if t.is_dir() => fs::remove_dir_all(&path),
            Ok(_) => fs::remove_file(&path),
            Err(e) => Err(e),
        };
        match removed {
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            r => r?,
        }
    }
    Ok(())
}

/// Removes `.<hash>.<pid>.<n>.tmp` files that other, dead processes left in the cache.
fn sweep_leftovers(cache: &Path, own_pid: u32) {
    let Ok(entries) = fs::read_dir(cache) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let parts: Vec<&str> = name.split('.').collect();
        let foreign = match parts.as_slice() {
            ["", _, pid, seq, "tmp"] | ["", _, _, pid, seq, "tmp"] => {
                pid.parse::<u32>().is_ok_and(|p| p != own_pid)
                    && !seq.is_empty()
                    && seq.bytes().all(|b| b.is_ascii_digit())
            }
            _ => false,
        };
        if foreign
            && path.is_file()
            && let Err(e) = fs::remove_file(&path)
        {
            tracing::debug!("cover sweep {}: {e}", path.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lofty::tag::TagType;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nrest";
    const JPG: &[u8] = &[0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3];

    fn pic(bytes: &[u8], t: PictureType) -> Picture {
        Picture::unchecked(bytes.to_vec()).pic_type(t).build()
    }

    #[test]
    fn fnv1a64_known_vectors() {
        assert_eq!(fnv1a64(b""), 0xcbf29ce484222325);
        assert_eq!(fnv1a64(b"a"), 0xaf63dc4c8601ec8c);
    }

    #[test]
    fn image_ext_from_magic() {
        assert_eq!(image_ext(PNG), Some("png"));
        assert_eq!(image_ext(JPG), Some("jpg"));
        assert_eq!(image_ext(b"GIF89a"), None);
    }

    /// lofty gives no picture for the one-pixel `PNG` of the writer's tests, so ffmpeg makes one.
    #[test]
    fn the_cover_of_an_oga_is_found() {
        use crate::audio::decoder::fixtures::ffmpeg_fixture;
        use crate::library::tag_write::fixtures::{base64, flac_picture};
        let frame = ["-f", "lavfi", "-i", "testsrc=size=64x64", "-frames:v", "1"];
        let Some(png) = ffmpeg_fixture(&frame, "art-oga.png") else {
            return;
        };
        let png = std::fs::read(png).unwrap();
        let block = base64(&flac_picture(3, "image/png", "front", 64, &png));
        let comment = format!("METADATA_BLOCK_PICTURE={block}");
        for (name, codec) in [("art-vorbis.oga", "libvorbis"), ("art-opus.oga", "libopus")] {
            let args = ["-f", "lavfi", "-i", "sine=duration=0.2", "-c:a", codec];
            let track = ffmpeg_fixture(&[&args[..], &["-metadata", &comment]].concat(), name)
                .expect("ffmpeg made the picture");
            assert_eq!(super::embedded(&track).as_ref(), Some(&png), "{name}");
        }
    }

    #[test]
    fn pick_prefers_front_cover() {
        let mut tag = Tag::new(TagType::Id3v2);
        tag.push_picture(pic(JPG, PictureType::Other));
        tag.push_picture(pic(PNG, PictureType::CoverFront));
        let tags = [tag];
        assert_eq!(pick_picture(&tags).unwrap().data(), PNG);

        let mut tag = Tag::new(TagType::Id3v2);
        tag.push_picture(pic(JPG, PictureType::Other));
        tag.push_picture(pic(b"GIF89a", PictureType::CoverFront));
        let tags = [tag];
        assert_eq!(pick_picture(&tags).unwrap().data(), JPG);

        assert!(pick_picture(&[Tag::new(TagType::Id3v2)]).is_none());
    }

    #[test]
    fn cache_name_is_hash_and_ext() {
        let dir = crate::config::test_dir("art-cache").join("sub");
        let p = cache_picture(JPG, &dir).unwrap();
        assert_eq!(p, dir.join(format!("{:016x}.jpg", fnv1a64(JPG))));
        assert_eq!(fs::read(&p).unwrap(), JPG);
        assert_eq!(cache_picture(JPG, &dir), Some(p));
        let names: Vec<_> = fs::read_dir(&dir).unwrap().flatten().collect();
        assert_eq!(names.len(), 1);
        assert!(cache_picture(b"not an image", &dir).is_none());
        fs::remove_dir_all(dir.parent().unwrap()).unwrap();
    }

    #[test]
    fn cache_picture_ignores_empty_file() {
        let dir = crate::config::test_dir("art-empty-hit");
        let p = dir.join(format!("{:016x}.jpg", fnv1a64(JPG)));
        fs::write(&p, b"").unwrap();
        assert_eq!(cache_picture(JPG, &dir), Some(p.clone()));
        assert_eq!(fs::read(&p).unwrap(), JPG);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn folder_fallback_order_and_case() {
        let dir = crate::config::test_dir("art-folder");
        for f in [
            "Front.PNG",
            "Folder.jpg",
            "cover.txt",
            "back.jpg",
            "track.mp3",
        ] {
            fs::write(dir.join(f), b"xx").unwrap();
        }
        let track = dir.join("track.mp3");
        let cache = dir.join("cache");
        assert_eq!(find_in(&track, &cache), Some(dir.join("Folder.jpg")));
        fs::write(dir.join("COVER.jpeg"), b"xx").unwrap();
        assert_eq!(find_in(&track, &cache), Some(dir.join("COVER.jpeg")));
        fs::remove_dir_all(&dir).unwrap();

        let dir = crate::config::test_dir("art-folder-none");
        fs::write(dir.join("back.jpg"), b"xx").unwrap();
        fs::write(dir.join("track.mp3"), b"xx").unwrap();
        assert_eq!(find_in(&dir.join("track.mp3"), &dir.join("cache")), None);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn bare_relative_track_uses_current_dir() {
        assert_eq!(track_dir(Path::new("track.mp3")), Some(Path::new(".")));
        assert_eq!(track_dir(Path::new("a/track.mp3")), Some(Path::new("a")));
        assert_eq!(track_dir(Path::new("/track.mp3")), Some(Path::new("/")));
        assert_eq!(track_dir(Path::new("/")), None);
    }

    #[test]
    fn clear_dir_keeps_in_use() {
        let dir = crate::config::test_dir("art-clear");
        let fill = || {
            for n in ["a.jpg", "b.png", ".x.1.0.tmp"] {
                fs::write(dir.join(n), b"x").unwrap();
            }
        };
        fill();
        clear_dir(&dir, Some(Path::new("/elsewhere/a.jpg"))).unwrap();
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        fill();
        clear_dir(&dir, Some(&dir.join("a.jpg"))).unwrap();
        let names: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(names, ["a.jpg"]);
        clear_dir(&dir, None).unwrap();
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        fs::remove_dir(&dir).unwrap();
        clear_dir(&dir, None).unwrap();
    }

    #[test]
    fn sweep_removes_foreign_leftovers() {
        let dir = crate::config::test_dir("art-sweep");
        let own = std::process::id();
        let mine = format!(".abc.{own}.0.tmp");
        let mine_cover = format!(".abc.jpg.{own}.0.tmp");
        for n in [
            ".abc.1.0.tmp",
            mine.as_str(),
            ".abc.jpg.1.0.tmp",
            mine_cover.as_str(),
            ".notes.123.amended.tmp",
            "abc.jpg",
            "notes.tmp",
        ] {
            fs::write(dir.join(n), b"x").unwrap();
        }
        sweep_leftovers(&dir, own);
        let mut names: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().into_string().unwrap())
            .collect();
        names.sort();
        let mut want = vec![
            mine,
            mine_cover,
            ".notes.123.amended.tmp".to_string(),
            "abc.jpg".to_string(),
            "notes.tmp".to_string(),
        ];
        want.sort();
        assert_eq!(names, want);
        let _ = fs::remove_dir_all(&dir);
    }
}
