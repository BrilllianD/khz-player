//! The only code of the player that writes to a music file. A file is never changed in place:
//! a copy beside it is edited and checked, and takes its name only when it is whole.

mod raw;

use std::borrow::Cow;
use std::cell::Cell;
use std::collections::BTreeMap;
use std::ffi::{CStr, CString};
use std::fmt;
use std::fs::{File, Metadata, OpenOptions, Permissions};
use std::io::{self, BufRead, Read, Seek, SeekFrom};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use lofty::TextEncoding;
use lofty::config::{ParseOptions, ParsingMode, WriteOptions};
use lofty::file::{AudioFile, FileType};
use lofty::id3::v2::{Frame, FrameId, Id3v2Tag, TextInformationFrame, TimestampFrame};
use lofty::mp4::{Atom, AtomData, AtomIdent, Ilst, Mp4File};
use lofty::ogg::OggPictureStorage;
use lofty::ogg::tag::VorbisComments;
use lofty::picture::Picture;
use lofty::prelude::*;
use lofty::probe::Probe;
use lofty::tag::items::Timestamp;
use lofty::tag::{Tag, TagType};

use super::{Track, formats, tags};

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

#[cfg(test)]
type Pause = (Step, Box<dyn FnOnce()>);

#[cfg(test)]
thread_local! {
    static PAUSE_AT: std::cell::RefCell<Option<Pause>> = const { std::cell::RefCell::new(None) };
}

/// Runs `hook` once when a write on this thread reaches `step`, so that a test can look at the
/// disk in the middle of a write.
#[cfg(test)]
pub(crate) fn pause_at(step: Step, hook: impl FnOnce() + 'static) {
    PAUSE_AT.set(Some((step, Box::new(hook))));
}

/// Called before each step. Tests make it wait or fail, or kill the process there.
fn at(step: Step) -> io::Result<()> {
    #[cfg(test)]
    {
        if std::env::var_os("KHZ_TAG_KILL_AT").is_some_and(|v| *v == *format!("{step:?}")) {
            // SAFETY: `raise` has no memory preconditions.
            unsafe { libc::raise(libc::SIGKILL) };
        }
        if let Some((_, hook)) = PAUSE_AT.with_borrow_mut(|p| p.take_if(|p| p.0 == step)) {
            hook();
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
    /// Device and inode of the file that was created under `path`.
    id: (u64, u64),
    renamed: bool,
}

impl TempCopy {
    /// Whether `path` still names the file that was created, not one put there since.
    fn is_in_place(&self) -> bool {
        std::fs::symlink_metadata(&self.path).is_ok_and(|m| (m.dev(), m.ino()) == self.id)
    }
}

impl Drop for TempCopy {
    fn drop(&mut self) {
        if self.renamed || !self.is_in_place() {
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
                let made = file.metadata()?;
                let copy = TempCopy {
                    path,
                    id: (made.dev(), made.ino()),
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
    // The folder may be shared: what was checked and synced is the file, not its name.
    if !copy.is_in_place() {
        return Err(TagWriteError::ChangedMeanwhile);
    }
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

/// What to do with one field.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Change<T> {
    #[default]
    Keep,
    Clear,
    Set(T),
}

impl<T> Change<T> {
    fn is_keep(&self) -> bool {
        matches!(self, Self::Keep)
    }

    fn set(&self) -> Option<&T> {
        match self {
            Self::Set(v) => Some(v),
            _ => None,
        }
    }

    /// What a field that was `old` is after the change.
    fn applied(&self, old: Option<T>) -> Option<T>
    where
        T: Clone,
    {
        match self {
            Self::Keep => old,
            _ => self.set().cloned(),
        }
    }
}

/// The fields a write may change.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TagEdit {
    pub title: Change<String>,
    pub artist: Change<String>,
    pub album: Change<String>,
    pub album_artist: Change<String>,
    pub genre: Change<String>,
    pub year: Change<u32>,
    pub track_no: Change<u32>,
}

impl TagEdit {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Text is trimmed; to set it to nothing is to clear it.
    fn normalized(&self) -> Self {
        let text = |c: &Change<String>| match c {
            Change::Set(v) if v.trim().is_empty() => Change::Clear,
            Change::Set(v) => Change::Set(v.trim().to_string()),
            c => c.clone(),
        };
        Self {
            title: text(&self.title),
            artist: text(&self.artist),
            album: text(&self.album),
            album_artist: text(&self.album_artist),
            genre: text(&self.genre),
            year: self.year.clone(),
            track_no: self.track_no.clone(),
        }
    }

    fn texts(&self) -> [(Field, &Change<String>); 5] {
        [
            (Field::Title, &self.title),
            (Field::Artist, &self.artist),
            (Field::Album, &self.album),
            (Field::AlbumArtist, &self.album_artist),
            (Field::Genre, &self.genre),
        ]
    }

    fn changes(&self, field: Field) -> bool {
        !match field {
            Field::Title => self.title.is_keep(),
            Field::Artist => self.artist.is_keep(),
            Field::Album => self.album.is_keep(),
            Field::AlbumArtist => self.album_artist.is_keep(),
            Field::Genre => self.genre.is_keep(),
            Field::Year => self.year.is_keep(),
            Field::Track => self.track_no.is_keep(),
        }
    }
}

/// The texts typed for the fields of an edit; `None` for a field that is to stay as it is.
#[derive(Debug, Clone, Copy, Default)]
pub struct TagText<'a> {
    pub title: Option<&'a str>,
    pub artist: Option<&'a str>,
    pub album: Option<&'a str>,
    pub album_artist: Option<&'a str>,
    pub genre: Option<&'a str>,
    pub year: Option<&'a str>,
    pub track_no: Option<&'a str>,
}

impl TagText<'_> {
    /// Spaces around a text are dropped and an empty one clears its field. The error is a
    /// sentence for the user.
    pub fn edit(self) -> Result<TagEdit, &'static str> {
        let string = |v: Option<&str>| match v.map(str::trim) {
            None => Change::Keep,
            Some("") => Change::Clear,
            Some(v) => Change::Set(v.to_string()),
        };
        let number = |v: Option<&str>, max: u32, why: &'static str| match v.map(str::trim) {
            None => Ok(Change::Keep),
            Some("") => Ok(Change::Clear),
            Some(v) => v
                .parse()
                .ok()
                .filter(|n| (1..=max).contains(n))
                .map(Change::Set)
                .ok_or(why),
        };
        let TagText {
            title,
            artist,
            album,
            album_artist,
            genre,
            year,
            track_no,
        } = self;
        let track_no = number(track_no, 65535, "Track must be a number from 1 to 65535")?;
        let year = number(year, 9999, "Year must be a number from 1 to 9999")?;
        Ok(TagEdit {
            title: string(title),
            artist: string(artist),
            album: string(album),
            album_artist: string(album_artist),
            genre: string(genre),
            year,
            track_no,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Title,
    Artist,
    Album,
    AlbumArtist,
    Genre,
    Year,
    Track,
}

impl Field {
    const ALL: [Self; 7] = [
        Self::Title,
        Self::Artist,
        Self::Album,
        Self::AlbumArtist,
        Self::Genre,
        Self::Year,
        Self::Track,
    ];

    /// Every name the reader takes for the field in a tag of `kind`, the one written first.
    fn names(self, kind: FileType) -> &'static [&'static str] {
        match kind {
            FileType::Flac | FileType::Vorbis | FileType::Opus => match self {
                Self::Title => &["TITLE"],
                Self::Artist => &["ARTIST"],
                Self::Album => &["ALBUM"],
                Self::AlbumArtist => &["ALBUMARTIST", "ALBUM ARTIST"],
                Self::Genre => &["GENRE"],
                Self::Year => &["DATE", "YEAR"],
                Self::Track => &["TRACKNUMBER", "TRACKNUM"],
            },
            FileType::Mp4 => match self {
                Self::Title => &["\u{a9}nam"],
                Self::Artist => &["\u{a9}ART"],
                Self::Album => &["\u{a9}alb"],
                Self::AlbumArtist => &["aART"],
                Self::Genre => &["\u{a9}gen", "gnre"],
                Self::Year => &["\u{a9}day"],
                Self::Track => &["trkn"],
            },
            // ID3v2, with the keys of the raw list.
            _ => match self {
                Self::Title => &["TIT2"],
                Self::Artist => &["TPE1"],
                Self::Album => &["TALB"],
                Self::AlbumArtist => &["TPE2", "TXXX:ALBUMARTIST", "TXXX:ALBUM ARTIST"],
                Self::Genre => &["TCON"],
                Self::Year => &["date", "TYER", "TDAT", "TIME"],
                Self::Track => &["TRCK"],
            },
        }
    }

    fn item_keys(self) -> &'static [ItemKey] {
        match self {
            Self::Title => &[ItemKey::TrackTitle],
            Self::Artist => &[ItemKey::TrackArtist],
            Self::Album => &[ItemKey::AlbumTitle],
            Self::AlbumArtist => &[ItemKey::AlbumArtist],
            Self::Genre => &[ItemKey::Genre],
            Self::Year => &[ItemKey::RecordingDate, ItemKey::Year],
            Self::Track => &[ItemKey::TrackNumber],
        }
    }
}

/// A file whose tags have been written.
#[derive(Debug)]
pub struct Written {
    /// The file as it now reads, under the path that was given.
    pub track: Track,
    /// `(mtime, size)` of the file before the write.
    pub old_stamp: (i64, i64),
}

/// Changes the tags of `path` as `edit` asks and nothing else, or leaves the file as it is.
/// Blocking file I/O.
pub fn write(path: &Path, edit: &TagEdit) -> Result<Written, TagWriteError> {
    let edit = edit.normalized();
    if edit.is_empty() {
        let old_stamp = tags::file_stamp(path)
            .ok_or_else(|| failed(Step::Open)(io::Error::from(io::ErrorKind::NotFound)))?;
        return Ok(Written {
            track: tags::read(path),
            old_stamp,
        });
    }
    // Set by the admission, which `replace` runs first.
    let kind = Cell::new(FileType::Mpeg);
    let ((), old_stamp) = replace(
        path,
        |real| admit(real).map(|k| kind.set(k)),
        |file| edit_tags(file, kind.get(), &edit),
        |real, copy| check(real, copy, kind.get(), &edit),
    )?;
    Ok(Written {
        track: tags::read(path),
        old_stamp,
    })
}

/// Whether the tags of the file at `path` can be written, as far as its start tells. A chained
/// Ogg file passes: finding one reads the whole file, which `write` does.
pub fn supported(path: &Path) -> Result<(), TagWriteError> {
    let real = std::fs::canonicalize(path).map_err(failed(Step::Open))?;
    file_type(&real).map(drop)
}

/// The type of a file that may be written: what its content is, if its extension allows that.
fn file_type(real: &Path) -> Result<FileType, TagWriteError> {
    let written = formats::of(real).map_or(&[][..], |f| f.written);
    if written.is_empty() {
        return Err(TagWriteError::Unsupported);
    }
    // Not `Probe::open`: it takes the extension's word for content that has no known start.
    let start = File::open(real).map_err(failed(Step::Open))?;
    let content = Probe::new(io::BufReader::new(start))
        .options(tags::parse_opts())
        .guess_file_type()
        .map_err(failed(Step::Open))?
        .file_type();
    let kind = content
        .filter(|kind| written.contains(kind) && !tags::has_video(real))
        .ok_or(TagWriteError::Unsupported)?;
    if matches!(kind, FileType::Mpeg | FileType::Aac) && !plays_as(real, kind)? {
        return Err(TagWriteError::Unsupported);
    }
    Ok(kind)
}

/// Whether the file may be taken for `kind` (MPEG or AAC): it does not start as another container,
/// and the decoder's reader sees that format too. lofty takes any such frame near the start for the
/// file, as in a Matroska file with an MP3 attached, and the tag would go in front of the other
/// container.
///
/// The start is looked at behind ID3v2 tags and zeros only: a container behind other junk is left
/// to the decoder's reader, which does not know all of them. A search through the sound would
/// refuse ordinary files.
fn plays_as(real: &Path, kind: FileType) -> Result<bool, TagWriteError> {
    if File::open(real)
        .and_then(starts_another_container)
        .map_err(failed(Step::Open))?
    {
        return Ok(false);
    }
    let names: &[&str] = match kind {
        FileType::Aac => &["aac"],
        _ => &["mp1", "mp2", "mp3"],
    };
    Ok(tags::open_format(real, real).is_some_and(|r| names.contains(&r.format_info().short_name)))
}

/// Whether the mark of a container that is neither MPEG nor AAC stands where the sound should
/// start: behind any ID3v2 tags and zeros.
fn starts_another_container(mut file: impl Read + Seek) -> io::Result<bool> {
    let mut tags_end = 0;
    let mut header = Vec::with_capacity(10);
    loop {
        header.clear();
        file.seek(SeekFrom::Start(tags_end))?;
        file.by_ref().take(10).read_to_end(&mut header)?;
        if header.len() < 10 || !header.starts_with(b"ID3") {
            break;
        }
        let size = header[6..]
            .iter()
            .fold(0, |n, &b| n << 7 | u64::from(b & 0x7f));
        let footer = if header[5] & 0x10 != 0 { 10 } else { 0 };
        tags_end += 10 + size + footer;
    }

    file.seek(SeekFrom::Start(tags_end))?;
    let mut file = io::BufReader::new(file);
    let mut zeros = 0;
    loop {
        let buffer = file.fill_buf()?;
        if buffer.is_empty() {
            return Ok(false);
        }
        let found = buffer.iter().position(|&b| b != 0);
        let skipped = found.unwrap_or(buffer.len());
        file.consume(skipped);
        zeros += skipped;
        if found.is_some() {
            break;
        }
    }
    // The last zeros stay in view: they may be the start of a pack header or of the size of a box.
    let lead = zeros.min(4);
    let mut start = vec![0; lead];
    file.take(8).read_to_end(&mut start)?;
    let sound = &start[lead..];

    // An MPEG program stream: the reader takes it for MP2.
    let pack = lead >= 2 && sound.starts_with(&[1, 0xBA]);
    // CAF, RIFF (AVI), FLV and ASF.
    let magic = [b"caff", b"RIFF", b"FLV\x01", b"0&\xb2u"]
        .iter()
        .any(|mark| sound.starts_with(*mark));
    // MP4 and QuickTime: the type of a box follows the four bytes of its size.
    let boxed = start.windows(4).skip(4).any(|kind| {
        matches!(
            kind,
            b"ftyp" | b"moov" | b"mdat" | b"wide" | b"free" | b"skip"
        )
    });
    Ok(pack || magic || boxed)
}

/// `file_type` of a file that is no chained Ogg.
fn admit(real: &Path) -> Result<FileType, TagWriteError> {
    let kind = file_type(real)?;
    if matches!(kind, FileType::Vorbis | FileType::Opus)
        && crate::audio::decoder::scan_chain_path(real).is_some_and(|links| links.len() > 1)
    {
        return Err(TagWriteError::Chained);
    }
    Ok(kind)
}

fn format_error(e: impl fmt::Display) -> TagWriteError {
    TagWriteError::Format(e.to_string())
}

/// An error of lofty, which names only the format in its own text: an I/O error among its causes
/// is reported as one (an early end of the file aside), and of any other the innermost cause is
/// in the text.
fn lofty_error(e: impl std::error::Error + 'static) -> TagWriteError {
    let mut cause: &(dyn std::error::Error + 'static) = &e;
    loop {
        if let Some(io) = cause.downcast_ref::<io::Error>() {
            // The reader ran out of bytes: the file is malformed, the disk is fine.
            if io.kind() == io::ErrorKind::UnexpectedEof {
                return format_error(io);
            }
            let error = io.raw_os_error().map_or_else(
                || io::Error::new(io.kind(), io.to_string()),
                io::Error::from_raw_os_error,
            );
            return failed(Step::Edit)(error);
        }
        let Some(next) = cause.source() else {
            break;
        };
        cause = next;
    }
    let (outer, inner) = (e.to_string(), cause.to_string());
    TagWriteError::Format(if outer == inner {
        outer
    } else {
        format!("{outer}: {inner}")
    })
}

/// What lofty reads with while it edits; the same is given to it for the write.
fn edit_options(implicit_conversions: bool) -> ParseOptions {
    ParseOptions::new()
        .parsing_mode(ParsingMode::Relaxed)
        .max_junk_bytes(64 * 1024)
        .implicit_conversions(implicit_conversions)
}

/// The tag that `tags::read` shows.
fn shown_tag(file: &mut File, kind: FileType) -> Result<Option<Tag>, TagWriteError> {
    file.rewind().map_err(failed(Step::Edit))?;
    let tagged = Probe::new(io::BufReader::new(&mut *file))
        .options(edit_options(true))
        .set_file_type(kind)
        .read()
        .map_err(lofty_error)?;
    Ok(tagged.primary_tag().or_else(|| tagged.first_tag()).cloned())
}

/// The part of a track number that follows the number itself, such as the total in `3/12`.
fn after_number(value: &str) -> &str {
    value.find('/').map_or("", |i| &value[i..])
}

fn edit_tags(file: &mut File, kind: FileType, edit: &TagEdit) -> Result<(), TagWriteError> {
    let listing = raw::list(file, kind).map_err(format_error)?;
    // A tag of an older version stays 2.3 unless it holds what only 2.4 can.
    let older = matches!(listing.id3_version, Some(2 | 3));
    let v23 = older && !listing.v24_only;
    let options = edit_options(older && listing.v24_only);
    let mut write = WriteOptions::new();
    write.parse_options(options);
    write.lossy_text_encoding(false);
    // With padding lofty leaves a `JUNK` chunk where a WAV tag shrinks before other chunks, a
    // part outside the tag that the original does not have.
    if kind == FileType::Wav {
        write = write.preferred_padding(0);
    }
    let write = write.use_id3v23(v23);
    // Without the tag that is edited, the one shown now becomes it.
    let shown = if listing.tagged {
        None
    } else {
        shown_tag(file, kind)?
    };
    file.rewind().map_err(failed(Step::Edit))?;
    let f = file;
    macro_rules! id3 {
        ($type:ty) => {{
            let parsed = <$type>::read_from(f, options).map_err(lofty_error)?;
            let mut tag = match (parsed.id3v2(), shown) {
                (Some(tag), _) => {
                    let mut tag = tag.clone();
                    // lofty moves frames when it makes the date of a 2.3 tag, so the order
                    // is taken from a second read that leaves the date alone.
                    if older && listing.v24_only {
                        f.rewind().map_err(failed(Step::Edit))?;
                        let plain =
                            <$type>::read_from(f, edit_options(false)).map_err(lofty_error)?;
                        if let Some(plain) = plain.id3v2() {
                            in_order_of(&mut tag, plain);
                        }
                    }
                    tag
                }
                (None, Some(shown)) => converted_id3(shown, edit),
                (None, None) => Id3v2Tag::default(),
            };
            edit_id3(&mut tag, edit)?;
            f.rewind().map_err(failed(Step::Edit))?;
            tag.save_to(f, write).map_err(lofty_error)?;
        }};
    }
    macro_rules! ogg {
        ($type:ty) => {{
            let mut parsed = <$type>::read_from(f, options).map_err(lofty_error)?;
            edit_vorbis(parsed.vorbis_comments_mut(), edit);
            f.rewind().map_err(failed(Step::Edit))?;
            parsed.save_to(f, write).map_err(lofty_error)?;
        }};
    }
    match kind {
        FileType::Mpeg => id3!(lofty::mpeg::MpegFile),
        FileType::Aac => id3!(lofty::aac::AacFile),
        FileType::Wav => id3!(lofty::iff::wav::WavFile),
        FileType::Aiff => id3!(lofty::iff::aiff::AiffFile),
        FileType::Flac => {
            let mut parsed = lofty::flac::FlacFile::read_from(f, options).map_err(lofty_error)?;
            // lofty would write an ID3v2 tag in front anew; left out, it stays as it is.
            parsed.remove_id3v2();
            if let Some(shown) = shown {
                let mut comments = converted_vorbis(shown);
                // The pictures of the file's own blocks are written from there.
                for i in (0..comments.pictures().len()).rev() {
                    let data = comments.pictures()[i].0.data();
                    if parsed.pictures().iter().any(|(p, _)| p.data() == data) {
                        comments.remove_picture(i);
                    }
                }
                parsed.set_vorbis_comments(comments);
            } else if parsed.vorbis_comments().is_none() {
                parsed.set_vorbis_comments(VorbisComments::default());
            }
            if let Some(comments) = parsed.vorbis_comments_mut() {
                edit_vorbis(comments, edit);
            }
            f.rewind().map_err(failed(Step::Edit))?;
            parsed.save_to(f, write).map_err(lofty_error)?;
        }
        FileType::Vorbis => ogg!(lofty::ogg::VorbisFile),
        FileType::Opus => ogg!(lofty::ogg::OpusFile),
        FileType::Mp4 => {
            let parsed = Mp4File::read_from(f, options).map_err(lofty_error)?;
            let mut list = match (parsed.ilst(), shown) {
                (Some(list), _) => list.clone(),
                (None, Some(shown)) => Ilst::from(shown),
                (None, None) => Ilst::default(),
            };
            edit_ilst(&mut list, edit)?;
            f.rewind().map_err(failed(Step::Edit))?;
            list.save_to(f, write).map_err(lofty_error)?;
        }
        _ => return Err(TagWriteError::Unsupported),
    }
    Ok(())
}

/// Puts the frames of `tag` in the order they have in `plain`; those that `plain` lacks go last.
fn in_order_of(tag: &mut Id3v2Tag, plain: &Id3v2Tag) {
    let mut frames: Vec<Frame<'static>> = (&*tag).into_iter().cloned().collect();
    frames.sort_by_key(|frame| {
        plain
            .into_iter()
            .position(|p| p == frame)
            .unwrap_or(usize::MAX)
    });
    tag.retain(|_| false);
    for frame in frames {
        tag.insert(frame);
    }
}

fn converted_id3(shown: Tag, edit: &TagEdit) -> Id3v2Tag {
    // The year of ID3v1 and APE tags is not carried over by the conversion.
    let date = shown.date().filter(|_| edit.year.is_keep());
    let mut tag = Id3v2Tag::from(shown);
    if let Some(date) = date
        && tag.get(&frame_id("TDRC")).is_none()
    {
        tag.insert(date_frame(date));
    }
    tag
}

fn converted_vorbis(shown: Tag) -> VorbisComments {
    // The reader repairs CP1251 text in ID3 tags only.
    let legacy = matches!(shown.tag_type(), TagType::Id3v1 | TagType::Id3v2);
    let mut comments = VorbisComments::from(shown);
    if legacy {
        let pairs: Vec<(String, String)> = comments
            .items()
            .map(|(k, v)| (k.to_string(), tags::fix_cp1251(v)))
            .collect();
        for (key, _) in &pairs {
            comments.remove(key).for_each(drop);
        }
        for (key, value) in pairs {
            comments.push(key, value);
        }
    }
    comments
}

fn frame_id(id: &'static str) -> FrameId<'static> {
    FrameId::Valid(Cow::Borrowed(id))
}

fn date_frame(date: Timestamp) -> Frame<'static> {
    Frame::Timestamp(TimestampFrame::new(
        frame_id("TDRC"),
        TextEncoding::UTF8,
        date,
    ))
}

/// As `edit_vorbis`, removes with `retain`: `Id3v2Tag::remove` swaps the frames that stay.
fn edit_id3(tag: &mut Id3v2Tag, edit: &TagEdit) -> Result<(), TagWriteError> {
    let text = |id, value: String| {
        Frame::Text(TextInformationFrame::new(
            frame_id(id),
            TextEncoding::UTF8,
            value,
        ))
    };
    for (field, change) in edit.texts() {
        if change.is_keep() {
            continue;
        }
        let id = field.names(FileType::Mpeg)[0];
        tag.retain(|frame| frame.id() != &frame_id(id));
        if field == Field::AlbumArtist {
            tag.retain(|frame| {
                !matches!(frame, Frame::UserText(t)
                    if ["ALBUMARTIST", "ALBUM ARTIST"]
                        .iter()
                        .any(|d| t.description.eq_ignore_ascii_case(d)))
            });
        }
        if let Some(value) = change.set() {
            tag.insert(text(id, value.clone()));
        }
    }
    if !edit.year.is_keep() {
        for id in ["TYER", "TDAT", "TIME", "TDRC"] {
            tag.retain(|frame| frame.id() != &frame_id(id));
        }
        if let Some(&year) = edit.year.set() {
            // `set_date` inserts a text frame, which the 2.3 writer drops.
            tag.insert(date_frame(Timestamp {
                year: u16::try_from(year).map_err(format_error)?,
                ..Default::default()
            }));
        }
    }
    if !edit.track_no.is_keep() {
        let old = tag.get_text(&frame_id("TRCK")).map(str::to_string);
        tag.retain(|frame| frame.id() != &frame_id("TRCK"));
        if let Some(n) = edit.track_no.set() {
            let rest = old.as_deref().map_or("", after_number);
            tag.insert(text("TRCK", format!("{n}{rest}")));
        }
    }
    Ok(())
}

/// Removes the comments of `names` and leaves the others in their order, which
/// `VorbisComments::remove` does not: it swaps them.
fn remove_comments(comments: &mut VorbisComments, names: &[&str]) {
    let named = |key: &str| names.iter().any(|n| n.eq_ignore_ascii_case(key));
    if !comments.items().any(|(k, _)| named(k)) {
        return;
    }
    // A key that the reader took and `push` would drop: then the list cannot be built anew,
    // and the check refuses the file if `remove` changes an order that counts.
    let pushable =
        |k: &str| !k.is_empty() && k.bytes().all(|b| (0x20..=0x7d).contains(&b) && b != b'=');
    if !comments.items().all(|(k, _)| pushable(k)) {
        for name in names {
            comments.remove(name).for_each(drop);
        }
        return;
    }
    let items: Vec<(String, String)> = comments.take_items().collect();
    for (key, value) in items.into_iter().filter(|(k, _)| !named(k)) {
        comments.push(key, value);
    }
}

fn edit_vorbis(comments: &mut VorbisComments, edit: &TagEdit) {
    // What follows the old track number, read before the edits borrow the list.
    let rest = comments
        .get("TRACKNUMBER")
        .or_else(|| comments.get("TRACKNUM"))
        .map_or_else(String::new, |v| after_number(v).to_string());
    let mut put = |field: Field, value: Option<String>| {
        let names = field.names(FileType::Vorbis);
        match value {
            // `insert` removes the comments of its key in order, whatever the other keys are.
            Some(value) => {
                remove_comments(comments, &names[1..]);
                comments.insert(names[0].to_string(), value);
            }
            None => remove_comments(comments, names),
        }
    };
    for (field, change) in edit.texts() {
        if !change.is_keep() {
            put(field, change.set().cloned());
        }
    }
    if !edit.year.is_keep() {
        put(Field::Year, edit.year.set().map(u32::to_string));
    }
    if !edit.track_no.is_keep() {
        let value = edit.track_no.set().map(|n| format!("{n}{rest}"));
        put(Field::Track, value);
    }
}

/// As `edit_id3`: `Ilst::remove` swaps the atoms that stay, and `set_track` calls it.
fn edit_ilst(list: &mut Ilst, edit: &TagEdit) -> Result<(), TagWriteError> {
    let mut put = |field: Field, value: Option<String>| {
        let name = field.names(FileType::Mp4)[0];
        let mut four = [0; 4];
        for (byte, c) in four.iter_mut().zip(name.chars()) {
            *byte = c as u8;
        }
        let ident = AtomIdent::Fourcc(four);
        list.retain(|atom| atom.ident() != &ident);
        if field == Field::Genre {
            list.retain(|atom| atom.ident() != &AtomIdent::Fourcc(*b"gnre"));
        }
        if let Some(value) = value {
            list.insert(Atom::new(ident, AtomData::UTF8(value)));
        }
    };
    for (field, change) in edit.texts() {
        if !change.is_keep() {
            put(field, change.set().cloned());
        }
    }
    if !edit.year.is_keep() {
        put(Field::Year, edit.year.set().map(u32::to_string));
    }
    if !edit.track_no.is_keep() {
        let trkn = AtomIdent::Fourcc(*b"trkn");
        // The number is set in a list of its own, which keeps the total of the old atom.
        let mut number = Ilst::default();
        if let Some(&n) = edit.track_no.set() {
            u16::try_from(n).map_err(format_error)?;
            if let Some(old) = list.get(&trkn) {
                number.insert(old.clone());
            }
            number.set_track(n);
        }
        list.retain(|atom| atom.ident() != &trkn);
        for atom in number {
            list.insert(atom);
        }
    }
    Ok(())
}

fn differs(what: impl Into<String>) -> TagWriteError {
    TagWriteError::CheckFailed(what.into())
}

/// Refuses a copy that differs from the original in more than the edit.
fn check(real: &Path, copy: &Path, kind: FileType, edit: &TagEdit) -> Result<(), TagWriteError> {
    if edit
        .texts()
        .iter()
        .any(|(_, c)| c.set().is_some_and(|v| v.contains('\0')))
    {
        return Err(differs("a text holds a NUL"));
    }
    same_sound(real, copy)?;
    let mut old_file = File::open(real).map_err(failed(Step::Check))?;
    let mut new_file = File::open(copy).map_err(failed(Step::Check))?;
    let old = raw::list(&mut old_file, kind).map_err(differs)?;
    let new = raw::list(&mut new_file, kind).map_err(differs)?;
    same_rest(&mut old_file, &old, &mut new_file, &new)?;
    let shown = if old.tagged {
        None
    } else {
        shown_tag(&mut old_file, kind)?
    };
    same_items(&old, &new, shown.as_ref(), kind, edit)?;
    if let Some(shown) = shown {
        let now = shown_tag(&mut new_file, kind)?;
        kept_from(&shown, now.as_ref(), edit)?;
    }
    same_track(real, copy, edit)
}

/// The packets of every track, and what the container says about the tracks.
fn same_sound(real: &Path, copy: &Path) -> Result<(), TagWriteError> {
    let open =
        |file| tags::open_format(file, real).ok_or_else(|| differs("the sound cannot be read"));
    let (mut old, mut new) = (open(real)?, open(copy)?);
    let tracks = |r: &dyn symphonia::core::formats::FormatReader| {
        r.tracks()
            .iter()
            .map(|t| {
                format!(
                    "{:?}",
                    (
                        t.id,
                        &t.codec_params,
                        t.num_frames,
                        t.duration,
                        t.delay,
                        t.padding,
                        t.start_ts,
                        t.time_base,
                    )
                )
            })
            .collect::<Vec<_>>()
    };
    if tracks(old.as_ref()) != tracks(new.as_ref()) {
        return Err(differs("the tracks differ"));
    }
    let mut packets = 0_u64;
    loop {
        let read = |e: symphonia::core::errors::Error| differs(format!("the sound: {e}"));
        match (
            old.next_packet().map_err(read)?,
            new.next_packet().map_err(read)?,
        ) {
            (Some(a), Some(b))
                if (a.track_id, a.pts, a.dur, a.trim_start, a.trim_end)
                    == (b.track_id, b.pts, b.dur, b.trim_start, b.trim_end)
                    && a.data == b.data =>
            {
                packets += 1;
            }
            (None, None) if packets > 0 => return Ok(()),
            (None, None) => return Err(differs("there is no sound")),
            _ => return Err(differs(format!("packet {packets} of the sound differs"))),
        }
    }
}

/// Every byte outside the tag, and where the sound is.
fn same_rest(
    old_file: &mut File,
    old: &raw::Listing,
    new_file: &mut File,
    new: &raw::Listing,
) -> Result<(), TagWriteError> {
    if old.offsets != new.offsets {
        return Err(differs("the chunk offsets or block types differ"));
    }
    let lengths = |l: &raw::Listing| l.rest.iter().map(|r| r.end - r.start).collect::<Vec<_>>();
    if lengths(old) != lengths(new) {
        return Err(differs("the parts outside the tag differ in size"));
    }
    let mut a = vec![0; 64 * 1024];
    let mut b = a.clone();
    for (from, to) in old.rest.iter().zip(&new.rest) {
        old_file
            .seek(SeekFrom::Start(from.start))
            .and_then(|_| new_file.seek(SeekFrom::Start(to.start)))
            .map_err(failed(Step::Check))?;
        let mut left = from.end - from.start;
        while left > 0 {
            let n = usize::try_from(left).map_or(a.len(), |l| l.min(a.len()));
            old_file
                .read_exact(&mut a[..n])
                .and_then(|()| new_file.read_exact(&mut b[..n]))
                .map_err(failed(Step::Check))?;
            if a[..n] != b[..n] {
                return Err(differs(format!(
                    "bytes outside the tag differ, near byte {}",
                    from.end - left
                )));
            }
            left -= n as u64;
        }
    }
    Ok(())
}

/// The value the raw list must have for an edited field; `None` when it is cleared.
fn expected_value(
    field: Field,
    kind: FileType,
    edit: &TagEdit,
    old: &[raw::Item],
    shown: Option<&Tag>,
) -> Option<Vec<u8>> {
    let old_item = |names: &[&str]| {
        names
            .iter()
            .find_map(|n| old.iter().find(|i| i.key == *n && i.status == 0))
            .map(|i| i.value.as_slice())
    };
    let text = match field {
        Field::Year => edit.year.set()?.to_string(),
        Field::Track => {
            let n = *edit.track_no.set()?;
            if kind == FileType::Mp4 {
                let total = old_item(&["trkn"])
                    .and_then(|v| v.get(12..14))
                    .map(<[u8]>::to_vec)
                    .or_else(|| {
                        let total = shown?.track_total()?;
                        Some(u16::try_from(total).ok()?.to_be_bytes().to_vec())
                    })
                    .unwrap_or_else(|| vec![0, 0]);
                let mut value = vec![0; 10];
                value.extend(u16::try_from(n).ok()?.to_be_bytes());
                value.extend(total);
                return Some(value);
            }
            let rest = match old_item(field.names(kind)) {
                Some(old) => after_number(&String::from_utf8_lossy(old)).to_string(),
                None => shown
                    .and_then(Tag::track_total)
                    .map_or_else(String::new, |t| format!("/{t}")),
            };
            format!("{n}{rest}")
        }
        _ => edit
            .texts()
            .into_iter()
            .find(|(f, _)| *f == field)
            .and_then(|(_, c)| c.set().cloned())?,
    };
    Some(if kind == FileType::Mp4 {
        // Type 1 is UTF-8; locale 0.
        [&[0, 0, 0, 1, 0, 0, 0, 0], text.as_bytes()].concat()
    } else {
        text.into_bytes()
    })
}

/// The items of the tag: the unedited ones as they were and, of one key, in their order; the
/// edited ones once, as asked.
fn same_items(
    old: &raw::Listing,
    new: &raw::Listing,
    shown: Option<&Tag>,
    kind: FileType,
    edit: &TagEdit,
) -> Result<(), TagWriteError> {
    let edited: Vec<Field> = Field::ALL
        .into_iter()
        .filter(|&f| edit.changes(f))
        .collect();
    let others = |listing: &raw::Listing| {
        let mut items: Vec<raw::Item> = listing
            .items
            .iter()
            .filter(|i| {
                !edited
                    .iter()
                    .any(|f| f.names(kind).contains(&i.key.as_str()))
            })
            .cloned()
            .collect();
        // Stable: entries that share key and status stay as the file has them.
        items.sort_by(|a, b| (&a.key, a.status).cmp(&(&b.key, b.status)));
        items
    };
    let mut was = others(old);
    // lofty writes no comment block without comments, and the vendor goes with the block. Every
    // comment that was not cleared must still be found below.
    if kind == FileType::Flac && !new.tagged {
        was.retain(|i| i.key != "vendor");
    }
    let mut is = others(new);
    // The first item of an MP4 list brings the handler of its box.
    if !was.iter().any(|i| i.key == "meta:hdlr") {
        is.retain(|i| i.key != "meta:hdlr");
    }
    // `was` is found in `is` in its order; what stays in `is` is new.
    let mut from = 0;
    for item in &was {
        match is[from..].iter().position(|i| i == item) {
            Some(i) => {
                from += i;
                is.remove(from);
            }
            None => return Err(differs(format!("item {} is lost or changed", item.key))),
        }
    }
    // A new tag has more: what the shown tag held.
    if old.tagged
        && let Some(item) = is.first()
    {
        return Err(differs(format!("item {} is new or changed", item.key)));
    }
    for &field in &edited {
        let names = field.names(kind);
        let found: Vec<&raw::Item> = new
            .items
            .iter()
            .filter(|i| names.contains(&i.key.as_str()))
            .collect();
        let right = match expected_value(field, kind, edit, &old.items, shown) {
            Some(value) => {
                matches!(found[..], [i] if i.key == names[0] && i.status == 0 && i.value == value)
            }
            None => found.is_empty(),
        };
        if !right {
            return Err(differs(format!("item {} is not what was asked", names[0])));
        }
    }
    Ok(())
}

/// A new tag holds what the tag that was shown held, apart from the edited fields.
fn kept_from(shown: &Tag, now: Option<&Tag>, edit: &TagEdit) -> Result<(), TagWriteError> {
    let empty = Tag::new(TagType::Id3v2);
    let now = now.unwrap_or(&empty);
    let dates = [ItemKey::RecordingDate, ItemKey::Year];
    let skipped = |key: ItemKey| {
        // Compared below, as the formats differ in the names they use.
        dates.contains(&key)
            || matches!(key, ItemKey::TrackTotal | ItemKey::EncoderSoftware)
            || Field::ALL
                .into_iter()
                .any(|f| edit.changes(f) && f.item_keys().contains(&key))
    };
    for item in shown.items().filter(|i| !skipped(i.key())) {
        let same = |a: &str, b: &str| tags::fix_cp1251(a) == tags::fix_cp1251(b);
        let kept = now.items().any(|n| {
            n.key() == item.key()
                && match (item.value().text(), n.value().text()) {
                    (Some(a), Some(b)) => same(a, b),
                    _ => item.value() == n.value(),
                }
        });
        if !kept {
            return Err(differs(format!("{:?} is not carried over", item.key())));
        }
    }
    if edit.year.is_keep() && shown.date().is_some() && shown.date() != now.date() {
        return Err(differs("the date is not carried over"));
    }
    if edit.track_no != Change::Clear && shown.track_total() != now.track_total() {
        return Err(differs("the track total is not carried over"));
    }
    let lost = |p: &Picture| !now.pictures().iter().any(|n| n.data() == p.data());
    if shown.pictures().iter().any(lost) {
        return Err(differs("a picture is not carried over"));
    }
    Ok(())
}

/// The player reads of the copy what it read of the original, with the edit applied.
fn same_track(real: &Path, copy: &Path, edit: &TagEdit) -> Result<(), TagWriteError> {
    let mut want = tags::read_as(real, real);
    let mut got = tags::read_as(copy, real);
    want.title = edit.title.applied(want.title.take());
    want.artist = edit.artist.applied(want.artist.take());
    want.album = edit.album.applied(want.album.take());
    want.album_artist = edit.album_artist.applied(want.album_artist.take());
    want.genre = edit.genre.applied(want.genre.take());
    want.year = edit.year.applied(want.year);
    want.track_no = edit.track_no.applied(want.track_no);
    // These go with the bytes of the tag.
    (got.meta, got.size, got.bitrate) = (want.meta, want.size, want.bitrate);
    if got != want {
        let what = [
            ("title", got.title != want.title),
            ("artist", got.artist != want.artist),
            ("album", got.album != want.album),
            ("album artist", got.album_artist != want.album_artist),
            ("genre", got.genre != want.genre),
            ("year", got.year != want.year),
            ("track number", got.track_no != want.track_no),
            ("duration", got.duration_ms != want.duration_ms),
        ];
        let what = what.iter().find(|w| w.1).map_or("a property", |w| w.0);
        return Err(differs(format!("{what} does not read back")));
    }
    Ok(())
}

#[cfg(test)]
pub(super) mod fixtures;
#[cfg(test)]
mod format_tests;
#[cfg(test)]
pub(crate) mod tests;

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

    #[test]
    fn a_file_that_ends_early_is_malformed() {
        let cause = io::Error::new(io::ErrorKind::UnexpectedEof, "failed to fill whole buffer");
        let error = lofty_error(cause);
        assert!(matches!(error, TagWriteError::Format(_)), "{error:?}");
        assert!(
            error.to_string().contains("failed to fill whole buffer"),
            "{error}"
        );
    }

    #[test]
    fn a_lofty_error_keeps_its_cause() {
        #[derive(Debug)]
        struct Outer(Box<dyn std::error::Error + 'static>);
        impl fmt::Display for Outer {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("failed to write file")
            }
        }
        impl std::error::Error for Outer {
            fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
                Some(self.0.as_ref())
            }
        }
        let full = io::Error::from_raw_os_error(libc::ENOSPC);
        let error = lofty_error(Outer(Box::new(Outer(Box::new(full)))));
        assert!(
            matches!(&error, TagWriteError::Io { step: Step::Edit, error }
                if error.kind() == io::ErrorKind::StorageFull),
            "{error:?}"
        );
        assert!(
            error.to_string().contains("No space left on device"),
            "{error}"
        );
        let error = lofty_error(Outer(Box::new(Outer("a bad frame".into()))));
        assert!(
            matches!(&error, TagWriteError::Format(why)
                if why == "failed to write file: a bad frame"),
            "{error:?}"
        );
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
