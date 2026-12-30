//! The only code of the player that writes to a music file. A file is never changed in place:
//! a copy beside it is edited and checked, and takes its name only when it is whole.

use std::collections::BTreeMap;
use std::ffi::{CStr, CString};
use std::fmt;
use std::fs::{File, Metadata, OpenOptions, Permissions};
use std::io::{self, Seek};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// Why a file was left as it was. Each message is one sentence that fits after the file name.
#[derive(Debug)]
pub enum TagWriteError {
    NotAFile,
    HardLinked,
    ReadOnlyFile,
    ReadOnlyFolder,
    Unsupported,
    Chained,
    AttributesNotKept,
    ChangedMeanwhile,
    /// The tags of the file could not be read or edited.
    Format(String),
    /// The edited copy differs from the original in more than what was asked.
    CheckFailed(String),
    Io {
        step: Step,
        error: io::Error,
    },
}

impl fmt::Display for TagWriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAFile => f.write_str("this is not a regular file"),
            Self::HardLinked => f.write_str("the file has more than one hard link"),
            Self::ReadOnlyFile => f.write_str("the file is not writable"),
            Self::ReadOnlyFolder => f.write_str("the folder of the file is not writable"),
            Self::Unsupported => f.write_str("tags of this format cannot be changed"),
            Self::Chained => f.write_str("tags of a chained Ogg file cannot be changed"),
            Self::AttributesNotKept => {
                f.write_str("the owner, permissions or extended attributes cannot be kept")
            }
            Self::ChangedMeanwhile => {
                f.write_str("another program changed the file while its tags were written")
            }
            Self::Format(why) => write!(f, "the tags cannot be processed: {why}"),
            Self::CheckFailed(why) => write!(f, "the check of the copy failed: {why}"),
            Self::Io { step, error } => write!(f, "{} failed: {error}", step.doing()),
        }
    }
}

impl std::error::Error for TagWriteError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { error, .. } => Some(error),
            _ => None,
        }
    }
}

/// The steps of a write, in their order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Open,
    Copy,
    Edit,
    Attributes,
    Check,
    SyncCopy,
    Compare,
    Rename,
    SyncFolder,
}

impl Step {
    fn doing(self) -> &'static str {
        match self {
            Self::Open => "opening the file",
            Self::Copy => "copying the file",
            Self::Edit => "editing the copy",
            Self::Attributes => "copying the file attributes",
            Self::Check => "checking the copy",
            Self::SyncCopy => "saving the copy to disk",
            Self::Compare => "looking at the file again",
            Self::Rename => "replacing the file",
            Self::SyncFolder => "saving the folder to disk",
        }
    }
}

#[cfg(test)]
thread_local! {
    static FAIL_AT: std::cell::Cell<Option<Step>> = const { std::cell::Cell::new(None) };
    static ATTR_FAULT: std::cell::Cell<Option<AttrFault>> = const { std::cell::Cell::new(None) };
}

/// What a test makes go wrong while attributes are copied.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AttrFault {
    /// `fchown` is refused.
    Chown,
    /// Setting an extended attribute reports success and does nothing.
    LostSet,
    /// The file system has no extended attributes.
    Unsupported,
}

/// Called before each step. Tests make it fail, or kill the process there.
fn at(step: Step) -> io::Result<()> {
    #[cfg(test)]
    {
        if std::env::var_os("KHZ_TAG_KILL_AT").is_some_and(|v| *v == *format!("{step:?}")) {
            // SAFETY: `raise` has no memory preconditions.
            unsafe { libc::raise(libc::SIGKILL) };
        }
        if FAIL_AT.get() == Some(step) {
            return Err(io::Error::other("injected"));
        }
    }
    let _ = step;
    Ok(())
}

fn failed(step: Step) -> impl FnOnce(io::Error) -> TagWriteError {
    move |error| TagWriteError::Io { step, error }
}

/// The copy of a file, removed when dropped unless it has taken the file's place.
struct TempCopy {
    path: PathBuf,
    renamed: bool,
}

impl Drop for TempCopy {
    fn drop(&mut self) {
        if self.renamed {
            return;
        }
        if let Err(e) = std::fs::remove_file(&self.path) {
            tracing::warn!("could not remove {}: {e}", self.path.display());
        }
    }
}

/// Creates an empty private file in `dir` under the first free `.khz-tag-<pid>-<n>.tmp`.
fn create_copy(dir: &Path) -> io::Result<(TempCopy, File)> {
    let mut n = 0u32;
    loop {
        let path = dir.join(format!(".khz-tag-{}-{n}.tmp", std::process::id()));
        let opened = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path);
        match opened {
            Ok(file) => {
                let copy = TempCopy {
                    path,
                    renamed: false,
                };
                return Ok((copy, file));
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => n += 1,
            Err(e) => return Err(e),
        }
    }
}

/// Puts a changed copy of the file at `path` in its place, or leaves the file as it was.
///
/// `admit` sees the resolved path before anything is copied, `edit` changes the copy, and
/// `check` compares the original with the copy. Returns what `check` gave and the stamp the file
/// had before, as `tags::file_stamp` gives it.
fn replace<T>(
    path: &Path,
    admit: impl FnOnce(&Path) -> Result<(), TagWriteError>,
    edit: impl FnOnce(&mut File) -> Result<(), TagWriteError>,
    check: impl FnOnce(&Path, &Path) -> Result<T, TagWriteError>,
) -> Result<(T, (i64, i64)), TagWriteError> {
    at(Step::Open).map_err(failed(Step::Open))?;
    let real = std::fs::canonicalize(path).map_err(failed(Step::Open))?;
    // Looked at before it is opened: opening a FIFO would wait for a writer.
    let before = std::fs::symlink_metadata(&real).map_err(failed(Step::Open))?;
    if !before.is_file() {
        return Err(TagWriteError::NotAFile);
    }
    if before.nlink() > 1 {
        return Err(TagWriteError::HardLinked);
    }
    // A canonical path of a regular file has a parent.
    let dir = real.parent().ok_or(TagWriteError::NotAFile)?;
    if !allowed(&real, libc::W_OK).map_err(failed(Step::Open))? {
        return Err(TagWriteError::ReadOnlyFile);
    }
    if !allowed(dir, libc::W_OK | libc::X_OK).map_err(failed(Step::Open))? {
        return Err(TagWriteError::ReadOnlyFolder);
    }
    admit(&real)?;

    at(Step::Copy).map_err(failed(Step::Copy))?;
    let mut original = File::open(&real).map_err(failed(Step::Copy))?;
    let (mut copy, mut file) = create_copy(dir).map_err(failed(Step::Copy))?;
    io::copy(&mut original, &mut file).map_err(failed(Step::Copy))?;

    at(Step::Edit).map_err(failed(Step::Edit))?;
    file.rewind().map_err(failed(Step::Edit))?;
    edit(&mut file)?;

    // After the edit: writing to a file can take set-id bits and capabilities from it.
    at(Step::Attributes).map_err(failed(Step::Attributes))?;
    keep_attributes(&original, &file)?;

    at(Step::Check).map_err(failed(Step::Check))?;
    let checked = check(&real, &copy.path)?;

    at(Step::SyncCopy).map_err(failed(Step::SyncCopy))?;
    file.sync_all().map_err(failed(Step::SyncCopy))?;

    at(Step::Compare).map_err(failed(Step::Compare))?;
    match std::fs::symlink_metadata(&real) {
        Ok(now) if state(&now) == state(&before) => {}
        Ok(_) => return Err(TagWriteError::ChangedMeanwhile),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Err(TagWriteError::ChangedMeanwhile);
        }
        Err(e) => return Err(failed(Step::Compare)(e)),
    }

    at(Step::Rename).map_err(failed(Step::Rename))?;
    std::fs::rename(&copy.path, &real).map_err(failed(Step::Rename))?;
    copy.renamed = true;

    // The file is replaced; an error from here on cannot take that back.
    let synced = at(Step::SyncFolder).and_then(|()| File::open(dir)?.sync_all());
    if let Err(e) = synced {
        tracing::warn!("could not sync directory {}: {e}", dir.display());
    }
    Ok((checked, (before.mtime().max(0), before.len() as i64)))
}

/// Everything that tells a file has been changed or replaced.
fn state(m: &Metadata) -> (u64, u64, u64, i64, i64, i64, i64) {
    (
        m.dev(),
        m.ino(),
        m.size(),
        m.mtime(),
        m.mtime_nsec(),
        m.ctime(),
        m.ctime_nsec(),
    )
}

/// Whether this process, with its effective ids, may access `path` in `mode`.
fn allowed(path: &Path, mode: libc::c_int) -> io::Result<bool> {
    let path = CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: `path` is a NUL-terminated string that outlives the call.
    let res = unsafe { libc::faccessat(libc::AT_FDCWD, path.as_ptr(), mode, libc::AT_EACCESS) };
    if res == 0 {
        return Ok(true);
    }
    let e = io::Error::last_os_error();
    match e.raw_os_error() {
        Some(libc::EACCES | libc::EPERM | libc::EROFS) => Ok(false),
        _ => Err(e),
    }
}

/// Gives `copy` the owner, group, mode and extended attributes (ACLs are among them) of
/// `original`.
fn keep_attributes(original: &File, copy: &File) -> Result<(), TagWriteError> {
    let want = original.metadata().map_err(failed(Step::Attributes))?;
    let have = copy.metadata().map_err(failed(Step::Attributes))?;
    // The order matters: a change of owner clears set-id bits, a change of mode rewrites the
    // mask of an ACL.
    if (have.uid(), have.gid()) != (want.uid(), want.gid()) {
        change_owner(copy, want.uid(), want.gid()).map_err(|_| TagWriteError::AttributesNotKept)?;
    }
    copy.set_permissions(Permissions::from_mode(want.mode() & 0o7777))
        .map_err(|_| TagWriteError::AttributesNotKept)?;
    let wanted = attributes(original).map_err(failed(Step::Attributes))?;
    let present = attributes(copy).map_err(failed(Step::Attributes))?;
    for (name, value) in &wanted {
        if present.get(name) != Some(value) {
            set_attribute(copy, name, value).map_err(|_| TagWriteError::AttributesNotKept)?;
        }
    }
    // The copy may have got some at its creation, such as the default ACL of the folder.
    for name in present.keys().filter(|name| !wanted.contains_key(*name)) {
        remove_attribute(copy, name).map_err(|_| TagWriteError::AttributesNotKept)?;
    }
    let got = copy.metadata().map_err(failed(Step::Attributes))?;
    if (got.uid(), got.gid(), got.mode()) != (want.uid(), want.gid(), want.mode())
        || attributes(copy).map_err(failed(Step::Attributes))? != wanted
    {
        return Err(TagWriteError::AttributesNotKept);
    }
    Ok(())
}

fn change_owner(file: &File, uid: u32, gid: u32) -> io::Result<()> {
    #[cfg(test)]
    if ATTR_FAULT.get() == Some(AttrFault::Chown) {
        return Err(io::Error::from_raw_os_error(libc::EPERM));
    }
    std::os::unix::fs::fchown(file, Some(uid), Some(gid))
}

/// The extended attributes of a file; none where the file system has none.
fn attributes(file: &File) -> io::Result<BTreeMap<CString, Vec<u8>>> {
    let fd = file.as_raw_fd();
    let names = sized(|buf, len| {
        #[cfg(test)]
        if ATTR_FAULT.get() == Some(AttrFault::Unsupported) {
            // SAFETY: `__errno_location` points at the errno of this thread.
            unsafe { *libc::__errno_location() = libc::ENOTSUP };
            return -1;
        }
        // SAFETY: `buf` is valid for `len` bytes, or `len` is 0.
        unsafe { libc::flistxattr(fd, buf.cast(), len) }
    });
    let names = match names {
        Err(e) if e.raw_os_error() == Some(libc::ENOTSUP) => return Ok(BTreeMap::new()),
        names => names?,
    };
    names
        .split_inclusive(|&b| b == 0)
        .map(|name| {
            let name = CStr::from_bytes_with_nul(name).map_err(io::Error::other)?;
            let value = sized(|buf, len| {
                // SAFETY: `name` is NUL-terminated; `buf` is valid for `len` bytes, or `len` is 0.
                unsafe { libc::fgetxattr(fd, name.as_ptr(), buf.cast(), len) }
            })?;
            Ok((name.to_owned(), value))
        })
        .collect()
}

/// Runs a call that reports the size it needs when given no room, then fills that room.
fn sized(call: impl Fn(*mut u8, usize) -> isize) -> io::Result<Vec<u8>> {
    let check = |n: isize| usize::try_from(n).map_err(|_| io::Error::last_os_error());
    let len = check(call(std::ptr::null_mut(), 0))?;
    let mut buf = vec![0; len];
    if len > 0 {
        let got = check(call(buf.as_mut_ptr(), len))?;
        buf.truncate(got);
    }
    Ok(buf)
}

fn set_attribute(file: &File, name: &CStr, value: &[u8]) -> io::Result<()> {
    #[cfg(test)]
    if ATTR_FAULT.get() == Some(AttrFault::LostSet) {
        return Ok(());
    }
    // SAFETY: `name` is NUL-terminated and `value` is valid for its length.
    let res = unsafe {
        libc::fsetxattr(
            file.as_raw_fd(),
            name.as_ptr(),
            value.as_ptr().cast(),
            value.len(),
            0,
        )
    };
    match res {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

fn remove_attribute(file: &File, name: &CStr) -> io::Result<()> {
    // SAFETY: `name` is NUL-terminated.
    match unsafe { libc::fremovexattr(file.as_raw_fd(), name.as_ptr()) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

#[cfg(test)]
mod replace_tests {
    use super::*;
    use crate::config::test_dir;
    use std::io::{SeekFrom, Write};
    use std::os::unix::fs::symlink;

    fn put(path: &Path, bytes: &[u8]) {
        std::fs::write(path, bytes).unwrap();
    }

    fn bytes(path: &Path) -> Vec<u8> {
        std::fs::read(path).unwrap()
    }

    fn listing(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn append(file: &mut File) -> Result<(), TagWriteError> {
        file.seek(SeekFrom::End(0)).unwrap();
        file.write_all(b"+new").unwrap();
        Ok(())
    }

    /// `replace` with `edit`, nothing refused and nothing checked.
    fn run_with(
        path: &Path,
        edit: impl FnOnce(&mut File) -> Result<(), TagWriteError>,
    ) -> Result<(i64, i64), TagWriteError> {
        replace(path, |_| Ok(()), edit, |_, _| Ok(())).map(|(_, stamp)| stamp)
    }

    fn run(path: &Path) -> Result<(i64, i64), TagWriteError> {
        run_with(path, append)
    }

    fn is_root() -> bool {
        // SAFETY: `geteuid` has no preconditions.
        unsafe { libc::geteuid() == 0 }
    }

    #[test]
    fn every_error_is_one_line_without_a_path() {
        use TagWriteError as E;
        let mut all = vec![
            E::NotAFile,
            E::HardLinked,
            E::ReadOnlyFile,
            E::ReadOnlyFolder,
            E::Unsupported,
            E::Chained,
            E::AttributesNotKept,
            E::ChangedMeanwhile,
            E::Format("bad frame".into()),
            E::CheckFailed("the sound differs".into()),
        ];
        all.extend(
            [
                Step::Open,
                Step::Copy,
                Step::Edit,
                Step::Attributes,
                Step::Check,
                Step::SyncCopy,
                Step::Compare,
                Step::Rename,
                Step::SyncFolder,
            ]
            .map(|step| failed(step)(io::Error::from_raw_os_error(libc::ENOSPC))),
        );
        let mut seen = std::collections::BTreeSet::new();
        for e in all {
            let text = e.to_string();
            assert!(!text.is_empty() && !text.contains(['\n', '/']), "{text:?}");
            assert!(seen.insert(text.clone()), "twice: {text:?}");
        }
        assert_eq!(
            E::Unsupported.to_string(),
            "tags of this format cannot be changed"
        );
        assert!(
            E::CheckFailed("x".into())
                .to_string()
                .starts_with("the check of the copy failed")
        );
    }

    #[test]
    fn a_plain_an_empty_and_an_already_replaced_file_are_replaced() {
        let dir = test_dir("tag-replace-plain");
        for (name, old) in [("a.mp3", &b"old"[..]), ("empty.mp3", b"")] {
            let path = dir.join(name);
            put(&path, old);
            let meta = std::fs::metadata(&path).unwrap();
            let stamp = crate::library::tags::file_stamp(&path).unwrap();

            let (seen, got) = replace(
                &path,
                |real| {
                    assert_eq!(real, path.canonicalize().unwrap());
                    Ok(())
                },
                |file| {
                    assert_eq!(file.stream_position().unwrap(), 0);
                    append(file)
                },
                |original, copy| Ok((bytes(original), bytes(copy), copy.to_owned())),
            )
            .unwrap();

            let new = [old, b"+new"].concat();
            assert_eq!(got, stamp);
            assert_eq!((seen.0, seen.1), (old.to_vec(), new.clone()));
            let copy_name = format!(".khz-tag-{}-0.tmp", std::process::id());
            assert_eq!(seen.2, dir.canonicalize().unwrap().join(copy_name));
            assert_eq!(bytes(&path), new);
            assert_ne!(std::fs::metadata(&path).unwrap().ino(), meta.ino());

            run(&path).unwrap();
            assert_eq!(bytes(&path), [old, b"+new+new"].concat());
        }
        assert_eq!(listing(&dir), ["a.mp3", "empty.mp3"]);
    }

    #[test]
    fn a_symlink_stays_and_its_target_is_replaced() {
        let dir = test_dir("tag-replace-link");
        std::fs::create_dir(dir.join("music")).unwrap();
        let target = dir.join("music/a.mp3");
        put(&target, b"old");
        let link = dir.join("link.mp3");
        symlink("music/a.mp3", &link).unwrap();

        run(&link).unwrap();

        assert_eq!(std::fs::read_link(&link).unwrap(), Path::new("music/a.mp3"));
        assert_eq!(bytes(&target), b"old+new");
        assert_eq!(listing(&dir), ["link.mp3", "music"]);
        assert_eq!(listing(&dir.join("music")), ["a.mp3"]);
    }

    #[test]
    fn a_taken_copy_name_is_left_alone() {
        let dir = test_dir("tag-replace-taken");
        let path = dir.join("a.mp3");
        put(&path, b"old");
        let taken = format!(".khz-tag-{}-0.tmp", std::process::id());
        put(&dir.join(&taken), b"left by a kill");

        run(&path).unwrap();

        assert_eq!(bytes(&path), b"old+new");
        assert_eq!(bytes(&dir.join(&taken)), b"left by a kill");
        assert_eq!(listing(&dir), [taken.as_str(), "a.mp3"]);
    }

    #[test]
    fn what_is_not_a_file_is_refused_unopened() {
        let dir = test_dir("tag-replace-kind");
        std::fs::create_dir(dir.join("folder")).unwrap();
        let fifo = CString::new(dir.join("fifo").as_os_str().as_bytes()).unwrap();
        // SAFETY: `fifo` is a NUL-terminated string.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        symlink("nowhere", dir.join("broken")).unwrap();

        for name in ["folder", "fifo"] {
            let got = run(&dir.join(name));
            assert!(matches!(got, Err(TagWriteError::NotAFile)), "{got:?}");
        }
        for name in ["broken", "missing"] {
            let got = run(&dir.join(name));
            let open = matches!(
                got,
                Err(TagWriteError::Io {
                    step: Step::Open,
                    ..
                })
            );
            assert!(open, "{got:?}");
        }
        assert_eq!(listing(&dir), ["broken", "fifo", "folder"]);
    }

    #[test]
    fn a_refusal_of_admit_edit_or_check_leaves_the_file() {
        let dir = test_dir("tag-replace-closures");
        let path = dir.join("a.mp3");
        put(&path, b"old");
        let no = || TagWriteError::Format("no".into());
        let results = [
            replace(&path, |_| Err(no()), append, |_, _| Ok(())),
            replace(&path, |_| Ok(()), |_| Err(no()), |_, _| Ok(())),
            replace(&path, |_| Ok(()), append, |_, _| Err::<(), _>(no())),
        ];
        for got in results {
            assert!(matches!(got, Err(TagWriteError::Format(_))), "{got:?}");
        }
        assert_eq!(bytes(&path), b"old");
        assert_eq!(listing(&dir), ["a.mp3"]);
    }

    #[test]
    fn a_hard_linked_file_is_refused() {
        let dir = test_dir("tag-replace-hard");
        let path = dir.join("a.mp3");
        put(&path, b"old");
        std::fs::hard_link(&path, dir.join("b.mp3")).unwrap();

        let got = run(&path);

        assert!(matches!(got, Err(TagWriteError::HardLinked)), "{got:?}");
        assert_eq!(bytes(&path), b"old");
        assert_eq!(listing(&dir), ["a.mp3", "b.mp3"]);
    }

    #[test]
    fn a_file_or_folder_that_is_not_writable_is_refused() {
        if is_root() {
            return;
        }
        let dir = test_dir("tag-replace-readonly");
        let folder = dir.join("f");
        std::fs::create_dir(&folder).unwrap();
        let path = folder.join("a.mp3");
        put(&path, b"old");
        let mode = |p: &Path, mode| {
            std::fs::set_permissions(p, Permissions::from_mode(mode)).unwrap();
        };

        mode(&path, 0o444);
        let file = run(&path);
        mode(&path, 0o644);
        mode(&folder, 0o555);
        let parent = run(&path);
        mode(&folder, 0o755);

        assert!(matches!(file, Err(TagWriteError::ReadOnlyFile)), "{file:?}");
        assert!(
            matches!(parent, Err(TagWriteError::ReadOnlyFolder)),
            "{parent:?}"
        );
        assert_eq!(bytes(&path), b"old");
        assert_eq!(listing(&folder), ["a.mp3"]);
    }

    #[test]
    fn a_file_changed_during_the_edit_is_refused() {
        let dir = test_dir("tag-replace-meanwhile");
        type Meddle = fn(&Path);
        let cases: [(&str, Meddle, &[u8], &[&str]); 4] = [
            ("changed", |p| put(p, b"theirs"), b"theirs", &["a.mp3"]),
            (
                "replaced",
                |p| {
                    // Same size and modification time: only the inode tells them apart.
                    let other = p.with_extension("other");
                    put(&other, b"new");
                    let time = std::fs::metadata(p).unwrap().modified().unwrap();
                    File::options()
                        .write(true)
                        .open(&other)
                        .unwrap()
                        .set_modified(time)
                        .unwrap();
                    std::fs::rename(other, p).unwrap();
                },
                b"new",
                &["a.mp3"],
            ),
            (
                "linked",
                |p| std::fs::hard_link(p, p.with_extension("link")).unwrap(),
                b"old",
                &["a.link", "a.mp3"],
            ),
            (
                "removed",
                |p| std::fs::rename(p, p.with_extension("away")).unwrap(),
                b"",
                &["a.away"],
            ),
        ];
        for (name, meddle, left, names) in cases {
            let folder = dir.join(name);
            std::fs::create_dir(&folder).unwrap();
            let path = folder.join("a.mp3");
            put(&path, b"old");

            let got = run_with(&path, |file| {
                meddle(&path);
                append(file)
            });

            assert!(
                matches!(got, Err(TagWriteError::ChangedMeanwhile)),
                "{name}: {got:?}"
            );
            assert_eq!(listing(&folder), names, "{name}");
            if !left.is_empty() {
                assert_eq!(bytes(&path), left, "{name}");
            }
        }
    }

    #[test]
    fn an_error_at_any_step_leaves_the_file_as_it_was() {
        let dir = test_dir("tag-replace-steps");
        let path = dir.join("a.mp3");
        put(&path, b"old");
        let before = state(&std::fs::metadata(&path).unwrap());
        for step in [
            Step::Open,
            Step::Copy,
            Step::Edit,
            Step::Attributes,
            Step::Check,
            Step::SyncCopy,
            Step::Compare,
            Step::Rename,
        ] {
            FAIL_AT.set(Some(step));
            let got = run(&path);
            assert!(
                matches!(&got, Err(TagWriteError::Io { step: s, .. }) if *s == step),
                "{step:?}: {got:?}"
            );
            assert_eq!(bytes(&path), b"old", "{step:?}");
            assert_eq!(
                state(&std::fs::metadata(&path).unwrap()),
                before,
                "{step:?}"
            );
            assert_eq!(listing(&dir), ["a.mp3"], "{step:?}");
        }

        FAIL_AT.set(Some(Step::SyncFolder));
        run(&path).unwrap();
        assert_eq!(bytes(&path), b"old+new");
        assert_eq!(listing(&dir), ["a.mp3"]);
    }

    /// An ACL in the kernel's form: version 2, then entries of tag, rights and id.
    fn acl(entries: &[(u16, u16, u32)]) -> Vec<u8> {
        let mut out = 2u32.to_le_bytes().to_vec();
        for (tag, perm, id) in entries {
            out.extend(tag.to_le_bytes());
            out.extend(perm.to_le_bytes());
            out.extend(id.to_le_bytes());
        }
        out
    }

    const NO_ID: u32 = u32::MAX;
    const ACCESS: &CStr = c"system.posix_acl_access";
    const USER: &CStr = c"user.khz";

    fn set(path: &Path, name: &CStr, value: &[u8]) -> io::Result<()> {
        set_attribute(&File::open(path).unwrap(), name, value)
    }

    fn attrs(path: &Path) -> (u32, u32, u32, BTreeMap<CString, Vec<u8>>) {
        let file = File::open(path).unwrap();
        let m = file.metadata().unwrap();
        (m.mode(), m.uid(), m.gid(), attributes(&file).unwrap())
    }

    #[test]
    fn mode_attributes_and_acl_are_kept_in_a_folder_with_a_default_acl() {
        let dir = test_dir("tag-replace-acl");
        let own = acl(&[
            (0x01, 6, NO_ID),
            (0x02, 4, 12345),
            (0x04, 4, NO_ID),
            (0x10, 4, NO_ID),
            (0x20, 0, NO_ID),
        ]);
        let inherited = acl(&[
            (0x01, 7, NO_ID),
            (0x02, 7, 54321),
            (0x04, 5, NO_ID),
            (0x10, 7, NO_ID),
            (0x20, 0, NO_ID),
        ]);
        // Made before the folder gets its default ACL, so the second one has none.
        let with_acl = dir.join("acl.mp3");
        let without = dir.join("plain.mp3");
        for path in [&with_acl, &without] {
            put(path, b"old");
            std::fs::set_permissions(path, Permissions::from_mode(0o640)).unwrap();
        }
        let prepared = set(&with_acl, USER, b"mine")
            .and_then(|()| set(&with_acl, ACCESS, &own))
            .and_then(|()| set(&dir, c"system.posix_acl_default", &inherited));
        match prepared {
            Err(e) if e.raw_os_error() == Some(libc::ENOTSUP) => {
                eprintln!("skip: no ACL or user attributes on this file system");
                return;
            }
            other => other.unwrap(),
        }

        for path in [&with_acl, &without] {
            let before = attrs(path);
            run(path).unwrap();
            assert_eq!(attrs(path), before, "{path:?}");
            assert_eq!(before.0 & 0o7777, 0o640);
        }
        assert_eq!(attrs(&with_acl).3[ACCESS], own);
        assert_eq!(attrs(&with_acl).3[USER], b"mine");
        assert!(!attrs(&without).3.contains_key(ACCESS));
    }

    #[test]
    fn an_attribute_that_does_not_arrive_is_a_refusal() {
        let dir = test_dir("tag-replace-lost");
        let path = dir.join("a.mp3");
        put(&path, b"old");
        match set(&path, USER, b"mine") {
            Err(e) if e.raw_os_error() == Some(libc::ENOTSUP) => {
                eprintln!("skip: no user attributes on this file system");
                return;
            }
            other => other.unwrap(),
        }

        ATTR_FAULT.set(Some(AttrFault::LostSet));
        let got = run(&path);

        assert!(
            matches!(got, Err(TagWriteError::AttributesNotKept)),
            "{got:?}"
        );
        assert_eq!(bytes(&path), b"old");
        assert_eq!(listing(&dir), ["a.mp3"]);
    }

    #[test]
    fn a_file_system_without_attributes_is_no_error() {
        let dir = test_dir("tag-replace-noattr");
        let path = dir.join("a.mp3");
        put(&path, b"old");
        ATTR_FAULT.set(Some(AttrFault::Unsupported));
        assert!(attributes(&File::open(&path).unwrap()).unwrap().is_empty());
        run(&path).unwrap();
        assert_eq!(bytes(&path), b"old+new");
    }

    #[test]
    fn the_group_is_kept_or_the_write_refused() {
        // SAFETY: a size of 0 only asks for the number of groups.
        let n = unsafe { libc::getgroups(0, std::ptr::null_mut()) };
        let mut groups = vec![0; usize::try_from(n).unwrap()];
        // SAFETY: `groups` has room for `n` ids.
        let n = unsafe { libc::getgroups(n, groups.as_mut_ptr()) };
        groups.truncate(usize::try_from(n).unwrap());
        let dir = test_dir("tag-replace-group");
        let path = dir.join("a.mp3");
        put(&path, b"old");
        let own = std::fs::metadata(&path).unwrap().gid();
        let Some(other) = groups.into_iter().find(|g| *g != own) else {
            eprintln!("skip: the user has no second group");
            return;
        };
        std::os::unix::fs::chown(&path, None, Some(other)).unwrap();
        std::fs::set_permissions(&path, Permissions::from_mode(0o2660)).unwrap();

        run(&path).unwrap();
        let m = std::fs::metadata(&path).unwrap();
        assert_eq!((m.gid(), m.mode() & 0o7777), (other, 0o2660));

        ATTR_FAULT.set(Some(AttrFault::Chown));
        let got = run(&path);
        assert!(
            matches!(got, Err(TagWriteError::AttributesNotKept)),
            "{got:?}"
        );
        assert_eq!(bytes(&path), b"old+new");
        assert_eq!(listing(&dir), ["a.mp3"]);
    }
}
