mod log_file;

use std::ffi::OsString;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use khz_player::{
    App, Config, Forward, OWNER_WAIT, Signals, forward_to_running, initial_viewport,
    migrate_legacy_dirs, project_dirs, sweep_stale_jobs, temp_root,
};
use tracing_subscriber::prelude::*;
use tracing_subscriber::{EnvFilter, fmt};

const ICON_PNG: &[u8] = include_bytes!("../assets/icons/dark/png/khz-icon-dark-256.png");

const USAGE: &str = "\
Usage: khz-player [OPTIONS] [FILE | FOLDER | PLAYLIST.m3u]...

Adds the arguments to the current playlist and plays the first one. If khz-player
is already running, the files are sent to that window.

Options:
  -h, --help     Print this help and exit
  -V, --version  Print the version and exit
  --             Treat every following argument as a path
";

#[derive(Debug, PartialEq, Eq)]
enum Cli {
    Run(Vec<PathBuf>),
    Version,
    Help,
    Unknown(OsString),
}

/// First option met left to right decides; `--` makes every later argument a path.
fn parse_args(args: impl IntoIterator<Item = OsString>) -> Cli {
    let mut paths = Vec::new();
    let mut options_done = false;
    for arg in args {
        let bytes = arg.as_bytes();
        if options_done || !bytes.starts_with(b"-") {
            paths.push(PathBuf::from(arg));
        } else if bytes == b"--" {
            options_done = true;
        } else if bytes == b"--version" || bytes == b"-V" {
            return Cli::Version;
        } else if bytes == b"--help" || bytes == b"-h" {
            return Cli::Help;
        } else {
            return Cli::Unknown(arg);
        }
    }
    Cli::Run(paths)
}

/// Lock file of the single instance: the runtime dir, else the cache dir.
fn lock_path() -> Option<PathBuf> {
    let base = directories::BaseDirs::new();
    if let Some(dir) = base.as_ref().and_then(|b| b.runtime_dir()) {
        return Some(dir.join("khz-player.lock"));
    }
    let dirs = project_dirs()?;
    let dir = dirs.cache_dir();
    let _ = std::fs::create_dir_all(dir);
    Some(dir.join("instance.lock"))
}

/// `Ok(Some(file))`: this process is the instance and keeps the lock while `file` lives.
/// `Ok(None)`: another process holds it. The lock is `flock` based, so it is released when
/// the process dies.
fn try_instance_lock(path: &Path) -> std::io::Result<Option<std::fs::File>> {
    let file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(path)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(e),
    }
}

/// Messages go to the standard output and to the log file; without the file, to the output only.
fn init_log() {
    let path = log_file::path();
    let file = path.as_deref().map(log_file::open);
    let (file, error) = match file {
        Some(Ok(f)) => (Some(f), None),
        Some(Err(e)) => (None, Some(e)),
        None => (None, None),
    };
    tracing_subscriber::registry()
        .with(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("khz_player=info")),
        )
        .with(fmt::layer())
        .with(file.map(|f| fmt::layer().with_ansi(false).with_writer(Arc::new(f))))
        .init();
    if let (Some(path), Some(e)) = (path, error) {
        tracing::warn!("cannot open the log file {}: {e}", path.display());
    }
}

fn main() -> eframe::Result {
    let paths = match parse_args(std::env::args_os().skip(1)) {
        Cli::Run(paths) => paths,
        Cli::Version => {
            println!("khz-player {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Cli::Help => {
            print!("{USAGE}");
            return Ok(());
        }
        Cli::Unknown(a) => {
            eprintln!("khz-player: unknown option {}", a.to_string_lossy());
            eprint!("{USAGE}");
            std::process::exit(2);
        }
    };
    init_log();

    // Taken before the config, the database and the window; held until `main` returns.
    let (lock, wait) = match lock_path().map(|p| try_instance_lock(&p).map_err(|e| (p, e))) {
        Some(Ok(Some(f))) => (Some(f), Duration::ZERO),
        Some(Ok(None)) => (None, OWNER_WAIT),
        Some(Err((p, e))) => {
            tracing::warn!("cannot take the instance lock {}: {e}", p.display());
            (None, Duration::ZERO)
        }
        None => {
            tracing::warn!("no directory for the instance lock");
            (None, Duration::ZERO)
        }
    };

    match forward_to_running(&paths, wait) {
        Forward::Forwarded => return Ok(()),
        Forward::Failed(e) => {
            eprintln!("khz-player: cannot reach the running instance: {e}");
            std::process::exit(1);
        }
        Forward::NotRunning => {}
    }
    if lock.is_some() {
        // The instance lock proves no other instance owns these dirs.
        sweep_stale_jobs(&temp_root());
        if let Some(log) = log_file::path()
            && let Err(e) = log_file::trim(&log, log_file::MAX_LEN)
        {
            tracing::warn!("cannot trim {}: {e}", log.display());
        }
    }
    let signals = Signals::install();
    migrate_legacy_dirs();
    let (cfg, cfg_error) = Config::load();
    let (size, min) = initial_viewport(&cfg);
    // X11 shows this; Wayland compositors take the icon from the desktop file.
    let icon = eframe::icon_data::from_png_bytes(ICON_PNG).expect("embedded icon is a valid PNG");

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("khz-player")
            .with_app_id("khz-player")
            .with_icon(Arc::new(icon))
            .with_inner_size(size)
            .with_min_inner_size(min)
            .with_decorations(false)
            .with_drag_and_drop(true),
        persist_window: false,
        // With vsync, eglSwapBuffers waits for a Wayland frame callback, which
        // Hyprland never sends to windows on hidden workspaces: the UI thread
        // stalls, misses pings and gets an "Application Not Responding" dialog.
        // Frame rate is already capped by our own repaint requests.
        glow_options: eframe::egui_glow::GlowConfiguration {
            vsync: false,
            ..Default::default()
        },
        ..Default::default()
    };
    eframe::run_native(
        "khz-player",
        options,
        Box::new(move |cc| {
            let mut app = App::new(cc, cfg, paths, cfg_error);
            match signals.and_then(|s| s.watch(cc.egui_ctx.clone())) {
                Ok(asked) => app.quit_on(asked),
                Err(e) => tracing::warn!("cannot watch for signals: {e}"),
            }
            Ok(Box::new(app))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStringExt;

    #[test]
    fn embedded_icon_decodes() {
        let i = eframe::icon_data::from_png_bytes(ICON_PNG).unwrap();
        assert_eq!((i.width, i.height), (256, 256));
    }

    fn p(v: &[&str]) -> Cli {
        parse_args(v.iter().map(OsString::from))
    }

    fn run(v: &[&str]) -> Cli {
        Cli::Run(v.iter().map(PathBuf::from).collect())
    }

    #[test]
    fn instance_lock_excludes_second_handle() {
        let dir = std::env::temp_dir().join(format!("khz-lock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("x.lock");
        let first = try_instance_lock(&path).unwrap();
        assert!(first.is_some());
        assert!(try_instance_lock(&path).unwrap().is_none());
        drop(first);
        assert!(try_instance_lock(&path).unwrap().is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn instance_lock_missing_parent_is_error() {
        let dir = std::env::temp_dir().join(format!("khz-nodir-{}", std::process::id()));
        let path = dir.join("x.lock");
        assert!(try_instance_lock(&path).is_err());
    }

    #[test]
    fn parse_args_paths() {
        assert_eq!(p(&["a.mp3", "dir"]), run(&["a.mp3", "dir"]));
    }

    #[test]
    fn parse_args_version() {
        assert_eq!(p(&["--version"]), Cli::Version);
        assert_eq!(p(&["-V"]), Cli::Version);
    }

    #[test]
    fn parse_args_help() {
        assert_eq!(p(&["--help"]), Cli::Help);
        assert_eq!(p(&["-h"]), Cli::Help);
    }

    #[test]
    fn parse_args_unknown() {
        assert_eq!(p(&["-x"]), Cli::Unknown("-x".into()));
        assert_eq!(p(&["-"]), Cli::Unknown("-".into()));
    }

    #[test]
    fn parse_args_double_dash() {
        assert_eq!(
            p(&["--", "-a.mp3", "--version"]),
            run(&["-a.mp3", "--version"])
        );
    }

    #[test]
    fn parse_args_first_option_wins() {
        assert_eq!(p(&["a.mp3", "--version"]), Cli::Version);
    }

    #[test]
    fn parse_args_non_utf8() {
        let raw = OsString::from_vec(b"\xFF.mp3".to_vec());
        assert_eq!(
            parse_args([raw.clone()]),
            Cli::Run(vec![PathBuf::from(raw)])
        );
    }
}
