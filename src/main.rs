use std::ffi::OsString;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::Arc;

use khz_player::{app, config, mpris};
use tracing_subscriber::EnvFilter;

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
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("khz_player=info")),
        )
        .init();

    match mpris::forward_to_running(&paths) {
        mpris::Forward::Forwarded => return Ok(()),
        mpris::Forward::Failed(e) => {
            eprintln!("khz-player: cannot reach the running instance: {e}");
            std::process::exit(1);
        }
        mpris::Forward::NotRunning => {}
    }
    config::migrate_legacy_dirs();
    let (cfg, cfg_error) = config::Config::load();
    let (size, min) = app::initial_viewport(&cfg);
    // X11 shows this; Wayland compositors take the icon from the desktop file.
    let icon = eframe::icon_data::from_png_bytes(include_bytes!(
        "../assets/icons/dark/png/khz-icon-dark-256.png"
    ))
    .expect("embedded icon is a valid PNG");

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
        Box::new(move |cc| Ok(Box::new(app::App::new(cc, cfg, paths, cfg_error)))),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStringExt;

    fn p(v: &[&str]) -> Cli {
        parse_args(v.iter().map(OsString::from))
    }

    fn run(v: &[&str]) -> Cli {
        Cli::Run(v.iter().map(PathBuf::from).collect())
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
        assert_eq!(p(&["--", "-a.mp3", "--version"]), run(&["-a.mp3", "--version"]));
    }

    #[test]
    fn parse_args_first_option_wins() {
        assert_eq!(p(&["a.mp3", "--version"]), Cli::Version);
    }

    #[test]
    fn parse_args_non_utf8() {
        let raw = OsString::from_vec(b"\xFF.mp3".to_vec());
        assert_eq!(parse_args([raw.clone()]), Cli::Run(vec![PathBuf::from(raw)]));
    }
}
