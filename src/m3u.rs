//! Minimal M3U / M3U8 reader and writer (#EXTM3U + #EXTINF).

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use crate::library::Track;

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub path: PathBuf,
    pub duration_secs: Option<i64>,
    pub title: Option<String>,
}

/// Parses playlist text. Relative paths are resolved against `base_dir`.
/// URLs are skipped.
pub fn parse(text: &str, base_dir: &Path) -> Vec<Entry> {
    parse_bytes(text.as_bytes(), base_dir)
}

/// Like `parse`, but path lines keep their raw bytes; `#EXTINF` text is read as UTF-8.
pub fn parse_bytes(bytes: &[u8], base_dir: &Path) -> Vec<Entry> {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let mut out = Vec::new();
    let mut pending: Option<(Option<i64>, Option<String>)> = None;
    for line in bytes.split(|&b| b == b'\n') {
        let line = line.trim_ascii();
        if line.is_empty() {
            continue;
        }
        if let Some(info) = line.strip_prefix(b"#EXTINF:") {
            let info = String::from_utf8_lossy(info);
            let (dur, title) = match info.split_once(',') {
                Some((d, t)) => (d, Some(t.trim().to_string()).filter(|t| !t.is_empty())),
                None => (&*info, None),
            };
            // Duration may be followed by attributes: `#EXTINF:123 tvg-id="x",Title`.
            let dur = dur
                .split_whitespace()
                .next()
                .and_then(|d| d.parse::<f64>().ok())
                .filter(|d| d.is_finite() && *d >= 0.0)
                .map(|d| d as i64);
            pending = Some((dur, title));
            continue;
        }
        // A `#` line right after `#EXTINF` is a file name, not a comment (`#EXT*` stays a tag).
        if line.starts_with(b"#") && (pending.is_none() || line.starts_with(b"#EXT")) {
            continue;
        }
        let is_file_url = line.starts_with(b"file://");
        if line.windows(3).any(|w| w == b"://") && !is_file_url {
            pending = None;
            continue;
        }
        let mut raw = line;
        if is_file_url {
            raw = &line[b"file://".len()..];
            if let Some(rest) = raw.strip_prefix(b"localhost")
                && rest.starts_with(b"/")
            {
                raw = rest;
            } else if !raw.starts_with(b"/") {
                // Other hosts are remote, like URLs.
                pending = None;
                continue;
            }
        }
        let raw = percent_decode(raw, is_file_url);
        let p = if has_drive(&raw) {
            // A drive-letter path cannot resolve on Linux; assume the file sits next to the list.
            let name = raw[2..]
                .rsplit(|&b| b == b'\\' || b == b'/')
                .next()
                .unwrap_or(b"");
            base_dir.join(OsStr::from_bytes(name))
        } else if raw.contains(&b'\\') && !raw.contains(&b'/') {
            let fixed: Vec<u8> = raw
                .iter()
                .map(|&b| if b == b'\\' { b'/' } else { b })
                .collect();
            PathBuf::from(OsString::from_vec(fixed))
        } else {
            PathBuf::from(OsString::from_vec(raw))
        };
        let path = crate::paths::resolve(&base_dir.join(p), base_dir);
        let (duration_secs, title) = pending.take().unwrap_or((None, None));
        out.push(Entry {
            path,
            duration_secs,
            title,
        });
    }
    out
}

pub fn read(path: &Path) -> anyhow::Result<Vec<Entry>> {
    let bytes = std::fs::read(path)?;
    let base = path.parent().unwrap_or(Path::new("/"));
    // UTF-8 (raw path bytes kept): valid UTF-8, `.m3u8`, or our `#EXTENC:UTF-8`; else CP1251.
    let utf8 = std::str::from_utf8(&bytes).is_ok()
        || path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("m3u8"))
        || bytes
            .split(|&b| b == b'\n')
            .any(|l| l.trim_ascii().eq_ignore_ascii_case(b"#EXTENC:UTF-8"));
    if utf8 {
        Ok(parse_bytes(&bytes, base))
    } else {
        Ok(parse(&crate::library::tags::decode_cp1251(&bytes), base))
    }
}

/// Writes extended M3U. Paths under `base_dir` are written relative to it. Also returns the paths
/// left out, as no line holds them.
pub fn render(tracks: &[Track], base_dir: Option<&Path>) -> (Vec<u8>, Vec<PathBuf>) {
    let mut s = b"#EXTM3U\n#EXTENC:UTF-8\n".to_vec();
    let mut left_out = Vec::new();
    for t in tracks {
        let Some(line) = path_line(&t.path, base_dir) else {
            left_out.push(t.path.clone());
            continue;
        };
        let secs = t.duration_ms.map(|ms| (ms / 1000) as i64).unwrap_or(-1);
        let name = t.display_name().replace(['\r', '\n'], " ");
        s.extend_from_slice(format!("#EXTINF:{secs},{name}\n").as_bytes());
        s.extend_from_slice(&line);
        s.push(b'\n');
    }
    (s, left_out)
}

/// The plainest line that `parse_bytes` reads back as `path`.
fn path_line(path: &Path, base_dir: Option<&Path>) -> Option<Vec<u8>> {
    let base = base_dir.unwrap_or(Path::new("/"));
    let want = crate::paths::resolve(path, base);
    let relative = base_dir
        .and_then(|b| path.strip_prefix(b).ok())
        .unwrap_or(path)
        .as_os_str()
        .as_bytes();
    // Each line is read alone: after `#EXTINF` this player takes a `#` line for a name, others do
    // not.
    let reads_back = |line: &Vec<u8>| {
        !line.contains(&b'\n')
            && matches!(&parse_bytes(line, base)[..], [e] if e.path.as_os_str() == want.as_os_str())
    };
    // `file://` could carry a line feed, but a name with one is left out.
    let url = || (!want.as_os_str().as_bytes().contains(&b'\n')).then(|| file_url(&want));
    [relative.to_vec(), [b"./", relative].concat()]
        .into_iter()
        .find(reads_back)
        .or_else(|| url().filter(reads_back))
}

/// `path` as a `file://` address.
fn file_url(path: &Path) -> Vec<u8> {
    let mut out = b"file://".to_vec();
    for &b in path.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) {
            out.push(b);
        } else {
            out.extend_from_slice(format!("%{b:02X}").as_bytes());
        }
    }
    out
}

/// Writes the list to `path` and returns the paths left out of it.
pub fn write(path: &Path, tracks: &[Track]) -> anyhow::Result<Vec<PathBuf>> {
    let (text, left_out) = render(tracks, path.parent());
    crate::config::write_atomic_in_existing_dir(path, text)?;
    Ok(left_out)
}

fn has_drive(b: &[u8]) -> bool {
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/')
}

fn percent_decode(b: &[u8], enabled: bool) -> Vec<u8> {
    if !enabled || !b.contains(&b'%') {
        return b.to_vec();
    }
    let hex = |c: u8| char::from(c).to_digit(16).map(|d| d as u8);
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2]))
        {
            out.push(h << 4 | l);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_keep_tilde_and_lose_dots() {
        let base = Path::new("/music");
        let cases = [
            ("../a/./x.mp3", "/a/x.mp3"),
            ("/m/b/../x.mp3", "/m/x.mp3"),
            ("~/x.mp3", "/music/~/x.mp3"),
            ("~x.mp3", "/music/~x.mp3"),
        ];
        for (line, want) in cases {
            let got = parse(&format!("{line}\n"), base);
            assert_eq!(
                got[0].path.as_os_str(),
                Path::new(want).as_os_str(),
                "{line}"
            );
        }
    }

    #[test]
    fn parse_extended() {
        let text = "#EXTM3U\n#EXTINF:225,Nero - Satisfy\nNero - Satisfy.mp3\n\n#EXTINF:-1,\n/abs/b.flac\nhttp://radio/stream\n# comment\nsub/../c.ogg\n";
        let e = parse(text, Path::new("/music"));
        assert_eq!(e.len(), 3);
        assert_eq!(e[0].path, PathBuf::from("/music/Nero - Satisfy.mp3"));
        assert_eq!(e[0].duration_secs, Some(225));
        assert_eq!(e[0].title.as_deref(), Some("Nero - Satisfy"));
        assert_eq!(e[1].path, PathBuf::from("/abs/b.flac"));
        assert_eq!(e[1].duration_secs, None);
        assert_eq!(e[2].path, PathBuf::from("/music/c.ogg"));
        assert_eq!(e[2].title, None);
    }

    #[test]
    fn extinf_nan_has_no_duration() {
        let e = parse(
            "#EXTINF:nan,T\na.mp3\n#EXTINF:inf,U\nb.mp3\n#EXTINF:-0.5,V\nc.mp3\n",
            Path::new("/m"),
        );
        assert_eq!(e.len(), 3);
        assert_eq!(e[0].duration_secs, None);
        assert_eq!(e[0].title.as_deref(), Some("T"));
        assert_eq!(e[1].duration_secs, None);
        assert_eq!(e[1].title.as_deref(), Some("U"));
        assert_eq!(e[2].duration_secs, None);
    }

    #[test]
    fn parse_file_url_and_bom() {
        let e = parse("\u{feff}file:///a/b%20c.mp3\r\n", Path::new("/x"));
        assert_eq!(e[0].path, PathBuf::from("/a/b c.mp3"));
    }

    #[test]
    fn roundtrip() {
        let mut t = Track::from_path(PathBuf::from("/music/Rock/a.mp3"));
        t.artist = Some("A".into());
        t.title = Some("B".into());
        t.duration_ms = Some(61_500);
        let t2 = Track::from_path(PathBuf::from("/other/x.flac"));
        let text = String::from_utf8(render(&[t, t2], Some(Path::new("/music"))).0).unwrap();
        assert!(text.contains("#EXTINF:61,A - B\nRock/a.mp3\n"));
        let e = parse(&text, Path::new("/music"));
        assert_eq!(e[0].path, PathBuf::from("/music/Rock/a.mp3"));
        assert_eq!(e[1].path, PathBuf::from("/other/x.flac"));
        assert_eq!(e[1].duration_secs, None);
    }

    fn one(text: &str) -> Vec<Entry> {
        parse(text, Path::new("/music"))
    }

    #[test]
    fn hash_name_after_extinf() {
        let e = one("#EXTINF:1,T\n#hash.mp3\n# comment\nb.mp3\n");
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].path, PathBuf::from("/music/#hash.mp3"));
        assert_eq!(e[1].path, PathBuf::from("/music/b.mp3"));
        assert!(one("# comment\n").is_empty());
    }

    #[test]
    fn file_localhost() {
        let e = one("file://localhost/a/b%20c.mp3\n");
        assert_eq!(e[0].path, PathBuf::from("/a/b c.mp3"));
    }

    #[test]
    fn file_other_host_skipped() {
        assert!(one("file://host/x.mp3\n").is_empty());
    }

    #[test]
    fn windows_drive_path() {
        let e = one("C:\\Music\\Rock\\a.mp3\n");
        assert_eq!(e[0].path, PathBuf::from("/music/a.mp3"));
    }

    #[test]
    fn windows_relative_path() {
        let e = one("Rock\\b.mp3\n");
        assert_eq!(e[0].path, PathBuf::from("/music/Rock/b.mp3"));
    }

    #[test]
    fn backslash_with_slash_kept() {
        let e = one("/a/x\\y.mp3\n");
        assert_eq!(e[0].path, PathBuf::from("/a/x\\y.mp3"));
    }

    #[test]
    fn extinf_attributes() {
        let e = one("#EXTINF:123 tvg-id=\"x\" group-title=\"y\",Title\na.mp3\n");
        assert_eq!(e[0].duration_secs, Some(123));
        assert_eq!(e[0].title.as_deref(), Some("Title"));
    }

    #[test]
    fn read_cp1251() {
        let dir = crate::config::test_dir("m3u-cp1251");
        let f = dir.join("l.m3u");
        std::fs::write(&f, b"#EXTM3U\n\xcf\xf0\xe8\xe2\xe5\xf2.mp3\n").unwrap();
        let e = read(&f).unwrap();
        assert_eq!(e[0].path, dir.join("Привет.mp3"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_unmarked_utf8_m3u() {
        let dir = crate::config::test_dir("m3u-utf8");
        let f = dir.join("l.m3u");
        std::fs::write(&f, "#EXTM3U\nКино.mp3\n").unwrap();
        assert_eq!(read(&f).unwrap()[0].path, dir.join("Кино.mp3"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_unmarked_m3u8_keeps_raw_bytes() {
        let dir = crate::config::test_dir("m3u8-raw");
        let f = dir.join("l.m3u8");
        std::fs::write(&f, b"#EXTM3U\n/m/bad\xff.mp3\n").unwrap();
        assert_eq!(read(&f).unwrap()[0].path, raw_path());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn raw_path() -> PathBuf {
        PathBuf::from(OsStr::from_bytes(b"/m/bad\xff.mp3"))
    }

    #[test]
    fn write_read_keeps_raw_path_bytes() {
        let dir = crate::config::test_dir("m3u-raw");
        let f = dir.join("l.m3u");
        write(&f, &[Track::from_path(raw_path())]).unwrap();
        assert_eq!(read(&f).unwrap()[0].path, raw_path());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn export_over_existing_keeps_old_on_failure() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::config::test_dir("m3u-ro");
        let f = dir.join("a.m3u");
        std::fs::write(&f, "#EXTM3U\nold.mp3\n").unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        if std::fs::File::create(dir.join("probe")).is_ok() {
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        let res = write(&f, &[Track::from_path("/new.mp3".into())]);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let content = std::fs::read_to_string(&f).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(res.is_err());
        assert_eq!(content, "#EXTM3U\nold.mp3\n");
    }

    #[test]
    fn export_to_missing_dir_fails() {
        let dir = crate::config::test_dir("m3u-missing");
        let missing = dir.join("missing");
        let res = write(&missing.join("l.m3u"), &[Track::from_path("/a.mp3".into())]);
        assert!(res.is_err());
        assert!(!missing.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn export_keeps_existing_file_mode() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::config::test_dir("m3u-mode");
        let f = dir.join("private.m3u");
        std::fs::write(&f, "#EXTM3U\nold.mp3\n").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)).unwrap();
        write(&f, &[Track::from_path("/new.mp3".into())]).unwrap();
        let mode = std::fs::metadata(&f).unwrap().permissions().mode() & 0o777;
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn export_replaces_symlink() {
        let dir = crate::config::test_dir("m3u-symlink");
        let real = dir.join("real.m3u");
        let link = dir.join("link.m3u");
        std::fs::write(&real, "#EXTM3U\nreal.mp3\n").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        write(&link, &[Track::from_path("/new.mp3".into())]).unwrap();
        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_file()
        );
        assert_eq!(
            std::fs::read_to_string(&real).unwrap(),
            "#EXTM3U\nreal.mp3\n"
        );
        assert_eq!(read(&link).unwrap()[0].path, PathBuf::from("/new.mp3"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_url_keeps_percent_byte() {
        let e = parse_bytes(b"file:///m/bad%FF.mp3\n", Path::new("/x"));
        assert_eq!(e[0].path, raw_path());
    }

    fn named(path: &[u8], title: &str) -> Track {
        let mut t = Track::from_path(PathBuf::from(OsStr::from_bytes(path)));
        t.title = Some(title.into());
        t
    }

    #[test]
    fn every_name_without_a_line_feed_comes_back() {
        // Below the folder of the music: the name, and whether only `file://` can hold it.
        let names: &[(&[u8], bool)] = &[
            (b"a.mp3", false),
            (b" a.mp3", false),
            (b"\ta.mp3", false),
            (b"\x0ca.mp3", false),
            (b"a.mp3 ", true),
            (b"a.mp3\t", true),
            (b"a.mp3\x0c", true),
            (b"a.mp3\r", true),
            (b" ", true),
            (b"#a.mp3", false),
            (b"#EXTINF:1,a.mp3", false),
            (b"#EXT", false),
            (b"a\\b.mp3", false),
            (b"C:\\x", false),
            (b"C:/x", false),
            (b"~", false),
            (b"~a", false),
            (b"%20.mp3", false),
            (b"file:", false),
            (b"a#b", false),
            (b"dir /a.mp3", false),
            (b"a\rb.mp3", false),
            ("50% Кино.mp3 ".as_bytes(), true),
            (b"bad\xff%.mp3 ", true),
            (b"bad\xff.mp3", false),
            (b"a\nb.mp3", true),
        ];
        // The list in the folder of the music, in `/`, elsewhere and in a folder with a line feed.
        for list in ["/music", "/", "/other", "/li\nsts"] {
            let base = Path::new(list);
            // Music below the folder of the list, and music that may lie outside it.
            for music in [list.trim_end_matches('/'), "/music"] {
                let mut tracks = Vec::new();
                let mut want = Vec::new();
                for (i, (name, needs_url)) in names.iter().enumerate() {
                    let path = [music.as_bytes(), b"/", name].concat();
                    let title = format!("t{i}");
                    let t = named(&path, &title);
                    // A `file://` line is not written for a path with a line feed.
                    if !(name.contains(&b'\n') || *needs_url && music.contains('\n')) {
                        want.push((t.path.clone(), title));
                    }
                    tracks.push(t);
                }
                let (text, left) = render(&tracks, Some(base));
                let got = parse_bytes(&text, base);
                let case = format!("list in {list:?}, music in {music:?}");
                let got: Vec<_> = got
                    .iter()
                    .map(|e| (e.path.as_os_str(), e.title.as_deref().unwrap()))
                    .collect();
                let expected: Vec<_> = want
                    .iter()
                    .map(|(p, t)| (p.as_os_str(), t.as_str()))
                    .collect();
                assert_eq!(got, expected, "{case}");
                assert_eq!(left.len(), names.len() - want.len(), "{case}");
            }
        }
    }

    #[test]
    fn one_written_line_per_form() {
        let cases: &[(&[u8], &[u8])] = &[
            (b"/music/a.mp3", b"a.mp3"),
            (b"/music/~a", b"~a"),
            (b"/music/%20.mp3", b"%20.mp3"),
            (b"/music/dir /a\rb", b"dir /a\rb"),
            (b"/music/ a.mp3", b"./ a.mp3"),
            (b"/music/#a.mp3", b"./#a.mp3"),
            (b"/music/a\\b", b"./a\\b"),
            (b"/music/C:/x", b"./C:/x"),
            (b"/else/a.mp3", b"/else/a.mp3"),
            (b"/music/a.mp3 ", b"file:///music/a.mp3%20"),
            (b"/else/a-b_c~ ", b"file:///else/a-b_c~%20"),
            (
                b"/music/%\xd0\x9a\xff# ",
                b"file:///music/%25%D0%9A%FF%23%20",
            ),
        ];
        for (path, line) in cases {
            let (text, left) = render(&[named(path, "T")], Some(Path::new("/music")));
            let want = [b"#EXTM3U\n#EXTENC:UTF-8\n#EXTINF:-1,T\n", *line, b"\n"].concat();
            assert_eq!(
                text.escape_ascii().to_string(),
                want.escape_ascii().to_string()
            );
            assert!(left.is_empty());
        }
    }

    #[test]
    fn a_name_with_a_line_feed_is_left_out_with_its_extinf() {
        let tracks = [
            named(b"/music/a.mp3", "A"),
            named(b"/music/b\nb.mp3", "B"),
            named(b"/music/#c.mp3", "C"),
        ];
        let (text, left) = render(&tracks, Some(Path::new("/music")));
        assert_eq!(
            String::from_utf8(text).unwrap(),
            "#EXTM3U\n#EXTENC:UTF-8\n#EXTINF:-1,A\na.mp3\n#EXTINF:-1,C\n./#c.mp3\n"
        );
        assert_eq!(left, [PathBuf::from("/music/b\nb.mp3")]);
        let (text, left) = render(&tracks[1..2], Some(Path::new("/music")));
        assert_eq!(text, b"#EXTM3U\n#EXTENC:UTF-8\n");
        assert_eq!(left.len(), 1);
    }

    #[test]
    fn render_newline_and_hash_name() {
        let mut t = Track::from_path(PathBuf::from("/music/a.mp3"));
        t.title = Some("a\nb".into());
        let t2 = Track::from_path(PathBuf::from("/music/#x.mp3"));
        let text = String::from_utf8(render(&[t, t2], Some(Path::new("/music"))).0).unwrap();
        assert!(text.contains("#EXTINF:-1,a b\n"));
        assert!(text.contains("\n./#x.mp3\n"));
        let e = parse(&text, Path::new("/music"));
        assert_eq!(e[1].path, PathBuf::from("/music/#x.mp3"));
    }
}
