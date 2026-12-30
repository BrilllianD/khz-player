//! Log file: a player started from a launcher has its standard output on `/dev/null`.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// Size above which the log is moved aside at start-up.
pub const MAX_LEN: u64 = 1024 * 1024;

/// `khz-player.log` in the state directory.
pub fn path() -> Option<PathBuf> {
    khz_player::project_dirs()?
        .state_dir()
        .map(|d| d.join("khz-player.log"))
}

/// Opens the log for appending. Only the user can read a new file: it can hold addresses and paths.
pub fn open(path: &Path) -> io::Result<File> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)
}

/// Copies a log over `max` bytes to `<path>.old` and empties it in place, so that handles which
/// are already open for appending stay valid. Only the instance that holds the lock may call it.
pub fn trim(path: &Path, max: u64) -> io::Result<()> {
    if std::fs::metadata(path)?.len() <= max {
        return Ok(());
    }
    let mut old = path.as_os_str().to_owned();
    old.push(".old");
    std::fs::copy(path, PathBuf::from(old))?;
    OpenOptions::new().write(true).open(path)?.set_len(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn trim_keeps_the_old_log_and_open_handles() {
        let dir = std::env::temp_dir().join(format!("khz-log-{}", std::process::id()));
        let log = dir.join("state/khz-player.log");
        let old = dir.join("state/khz-player.log.old");
        let mut handle = open(&log).unwrap();
        let mode = std::fs::metadata(&log).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);

        handle.write_all(b"first\n").unwrap();
        trim(&log, 6).unwrap();
        assert!(!old.exists());

        handle.write_all(b"second\n").unwrap();
        trim(&log, 6).unwrap();
        assert_eq!(std::fs::read(&old).unwrap(), b"first\nsecond\n");
        handle.write_all(b"third\n").unwrap();
        assert_eq!(std::fs::read(&log).unwrap(), b"third\n");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
