//! What the player does with a file extension: one row each.

use std::path::Path;

use lofty::file::FileType;

/// What holds the sound, and so who reads what lofty alone cannot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Container {
    Lofty,
    Ogg,
    Matroska,
}

pub struct Format {
    /// Lower case.
    pub ext: &'static str,
    pub container: Container,
    /// Found in folders, by the library scan and by its watcher. A scanned extension must decode
    /// with the symphonia features enabled in `Cargo.toml` (Opus through the libopus adapter);
    /// WavPack, APE and Musepack do not.
    pub scanned: bool,
    /// Content types whose tags are written; empty: never written.
    pub written: &'static [FileType],
    /// Read by tests only: the MIME list of MPRIS and the desktop file are literals.
    #[allow(dead_code)]
    pub mime: &'static [&'static str],
}

const fn row(
    ext: &'static str,
    container: Container,
    scanned: bool,
    written: &'static [FileType],
    mime: &'static [&'static str],
) -> Format {
    Format {
        ext,
        container,
        scanned,
        written,
        mime,
    }
}

pub const FORMATS: &[Format] = &[
    row(
        "mp3",
        Container::Lofty,
        true,
        &[FileType::Mpeg],
        &["audio/mpeg"],
    ),
    row(
        "mp2",
        Container::Lofty,
        true,
        &[FileType::Mpeg],
        &["audio/mp2"],
    ),
    row(
        "mp1",
        Container::Lofty,
        true,
        &[FileType::Mpeg],
        &["audio/mpeg"],
    ),
    row(
        "flac",
        Container::Lofty,
        true,
        &[FileType::Flac],
        &["audio/flac", "audio/x-flac"],
    ),
    row(
        "ogg",
        Container::Ogg,
        true,
        &[FileType::Vorbis],
        &["audio/ogg", "audio/x-vorbis+ogg", "audio/x-flac+ogg"],
    ),
    row(
        "oga",
        Container::Ogg,
        true,
        &[FileType::Vorbis, FileType::Opus],
        &[
            "audio/ogg",
            "audio/x-vorbis+ogg",
            "audio/x-flac+ogg",
            "audio/x-opus+ogg",
        ],
    ),
    row(
        "opus",
        Container::Ogg,
        true,
        &[FileType::Opus],
        &["audio/ogg", "audio/x-opus+ogg"],
    ),
    row(
        "m4a",
        Container::Lofty,
        true,
        &[FileType::Mp4],
        &["audio/mp4", "audio/x-m4a"],
    ),
    row(
        "mp4",
        Container::Lofty,
        true,
        &[FileType::Mp4],
        &["audio/mp4", "video/mp4"],
    ),
    row(
        "aac",
        Container::Lofty,
        true,
        &[FileType::Aac],
        &["audio/aac"],
    ),
    row(
        "wav",
        Container::Lofty,
        true,
        &[FileType::Wav],
        &["audio/x-wav", "audio/vnd.wave"],
    ),
    row(
        "aif",
        Container::Lofty,
        true,
        &[FileType::Aiff],
        &["audio/x-aiff"],
    ),
    row(
        "aiff",
        Container::Lofty,
        true,
        &[FileType::Aiff],
        &["audio/x-aiff"],
    ),
    row(
        "aifc",
        Container::Lofty,
        true,
        &[FileType::Aiff],
        &["audio/x-aifc"],
    ),
    row("webm", Container::Matroska, true, &[], &["video/webm"]),
    row(
        "mka",
        Container::Matroska,
        true,
        &[],
        &["audio/matroska", "audio/x-matroska"],
    ),
    row("mkv", Container::Matroska, false, &[], &[]),
];

/// The row of the extension of `path`, in any case.
pub fn of(path: &Path) -> Option<&'static Format> {
    let ext = path.extension()?.to_str()?;
    FORMATS.iter().find(|f| f.ext.eq_ignore_ascii_case(ext))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    use super::*;

    #[test]
    fn the_scanned_extensions() {
        let scanned: BTreeSet<&str> = FORMATS
            .iter()
            .filter(|f| f.scanned)
            .map(|f| f.ext)
            .collect();
        let expected = BTreeSet::from([
            "mp3", "mp2", "mp1", "flac", "ogg", "oga", "m4a", "mp4", "aac", "wav", "aif", "aiff",
            "aifc", "opus", "webm", "mka",
        ]);
        assert_eq!(scanned, expected);
    }

    #[test]
    fn the_written_extensions() {
        let written: BTreeSet<&str> = FORMATS
            .iter()
            .filter(|f| !f.written.is_empty())
            .map(|f| f.ext)
            .collect();
        let expected = BTreeSet::from([
            "mp3", "mp2", "mp1", "aac", "wav", "aif", "aiff", "aifc", "flac", "ogg", "oga", "opus",
            "m4a", "mp4",
        ]);
        assert_eq!(written, expected);
    }

    #[test]
    fn extensions_are_unique_and_lower_case() {
        let mut seen = BTreeSet::new();
        for f in FORMATS {
            assert_eq!(f.ext, f.ext.to_ascii_lowercase());
            assert!(seen.insert(f.ext), "{} twice", f.ext);
        }
    }

    #[test]
    fn a_row_is_found_by_extension() {
        let row = of(Path::new("a.MKV")).expect("no row for a.MKV");
        assert_eq!(row.ext, "mkv");
        assert_eq!(row.container, Container::Matroska);
        for name in [&b"a"[..], b"a.txt", b"a.mk\xff"] {
            let path = Path::new(OsStr::from_bytes(name));
            assert!(of(path).is_none(), "{path:?}");
        }
    }
}
