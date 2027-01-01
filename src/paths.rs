//! One rule for paths that enter the player.
//!
//! A path from outside is made absolute and plain once, at its entry: a leading `~` or `~/`
//! becomes the home folder, a relative path is joined to the base it came from, and `.` and `..`
//! are removed by text. `..` after a linked folder means the folder that holds the link, not the
//! folder that holds its target: no link is followed.

use std::path::{Component, Path, PathBuf};

/// `path` made absolute and plain from `base`.
///
/// A leading `~` or `~/` becomes the home folder; a relative path is joined to `base`. Then `.`
/// and `..` are removed by text, and `..` at the root stays at the root. No symlink is followed,
/// so `..` after a linked folder is the parent of the link's own path. `~name` is an ordinary
/// name. Bytes that are not UTF-8 are kept. Never fails.
pub(crate) fn resolve(path: &Path, base: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in base.join(expand_tilde(path)).components() {
        match part {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            _ => out.push(part),
        }
    }
    out
}

pub(crate) fn expand_tilde(p: &Path) -> PathBuf {
    if let Ok(rest) = p.strip_prefix("~")
        && let Some(b) = directories::BaseDirs::new()
    {
        return b.home_dir().join(rest);
    }
    p.to_path_buf()
}

/// The folder of this process; `/` when it cannot be read.
pub(crate) fn current_folder() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"))
}

/// `path` counted from the home folder, as the config writes it.
pub(crate) fn config_folder(path: &Path) -> PathBuf {
    let home = directories::BaseDirs::new()
        .map(|b| b.home_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from("/"));
    resolve(path, &home)
}

/// Every root counted from the home folder, order kept.
pub(crate) fn expand_roots(roots: &[PathBuf]) -> Vec<PathBuf> {
    roots.iter().map(|r| config_folder(r)).collect()
}

/// Whether `path` is `folder` or lies below it; both are already resolved.
pub(crate) fn is_below(path: &Path, folder: &Path) -> bool {
    !folder.as_os_str().is_empty()
        && path
            .strip_prefix(folder)
            .is_ok_and(|rest| rest.components().all(|c| matches!(c, Component::Normal(_))))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    /// `path` without its leading `/`, behind 40 `..` steps, so the working folder does not matter.
    pub(crate) fn relative(path: &Path) -> PathBuf {
        let mut out = PathBuf::new();
        for _ in 0..40 {
            out.push("..");
        }
        out.push(path.strip_prefix("/").unwrap_or(path));
        out
    }

    #[test]
    fn resolve_rule() {
        let check = |path: &Path, want: &Path| {
            let got = resolve(path, Path::new("/b"));
            assert_eq!(got.as_os_str(), want.as_os_str(), "{path:?}");
        };
        check(Path::new("a"), Path::new("/b/a"));
        check(Path::new("../x"), Path::new("/x"));
        check(Path::new("../../x"), Path::new("/x"));
        check(Path::new("/a/./b//c/../d/"), Path::new("/a/b/d"));
        check(Path::new("~x/a"), Path::new("/b/~x/a"));
        check(Path::new("./~/a"), Path::new("/b/~/a"));
        check(Path::new("/.."), Path::new("/"));

        let home = directories::BaseDirs::new()
            .unwrap()
            .home_dir()
            .to_path_buf();
        let check_home = |got: &Path, want: &Path| {
            assert_eq!(got.as_os_str(), want.as_os_str());
        };
        check_home(&resolve(Path::new("~/a"), Path::new("/b")), &home.join("a"));
        check_home(&config_folder(Path::new("Music")), &home.join("Music"));

        let bad = Path::new(OsStr::from_bytes(b"bad\xff"));
        let want = PathBuf::from(OsStr::from_bytes(b"/b/bad\xff"));
        check(bad, &want);
    }

    #[test]
    fn is_below_rule() {
        let check = |path: &str, folder: &str, want: bool| {
            assert_eq!(
                is_below(Path::new(path), Path::new(folder)),
                want,
                "{path} {folder}"
            );
        };
        check("/m/a", "/m", true);
        check("/m", "/m", true);
        check("/a/b", "/", true);
        check("/m//a", "/m", true);
        check("/m/a/../b/x", "/m/a/../b", true);
        check("/m/ab/x", "/m/a", false);
        check("/m/../x", "/m", false);
        check("/m/a/../x", "/m", false);
        check("/m/x", "", false);
        check("x", "", false);
        check("x", "/m", false);
        check("/", "/m", false);
    }
}
