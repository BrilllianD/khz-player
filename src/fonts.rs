//! Picks a system Nerd Font (monospace) and installs it as the primary font.

use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use egui::{FontData, FontDefinitions, FontFamily};

const NERD_FILES: &[&str] = &[
    "JetBrainsMonoNerdFont-Regular.ttf",
    "CaskaydiaMonoNerdFont-Regular.ttf",
    "JetBrainsMonoNLNerdFont-Regular.ttf",
];

const NERD_FAMILIES: &[&str] = &[
    "JetBrainsMono Nerd Font",
    "CaskaydiaMono Nerd Font",
    "JetBrainsMonoNL Nerd Font",
];

/// Directory levels below a font directory that `probe` descends into; the directory itself
/// is depth 0.
const MAX_DEPTH: usize = 4;

/// Longest `fc-match` is given before start-up goes on without it.
const FC_MATCH_TIMEOUT: Duration = Duration::from_secs(2);

/// Runs `cmd` and returns its stdout; kills it and fails past `limit`.
fn run_with_timeout(mut cmd: Command, limit: Duration) -> Result<Vec<u8>, String> {
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {}
            Err(e) => return Err(e.to_string()),
        }
        if start.elapsed() >= limit {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("timed out after {limit:?}"));
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    if !status.success() {
        return Err(format!("exit {status}"));
    }
    let mut out = Vec::new();
    if let Some(mut so) = child.stdout.take() {
        so.read_to_end(&mut out).map_err(|e| e.to_string())?;
    }
    Ok(out)
}

/// Set once an `fc-match` call times out, so the remaining calls do not stack more 2 s waits.
static FC_GAVE_UP: AtomicBool = AtomicBool::new(false);

/// Runs `fc-match` with `args` and returns its stdout.
fn fc(args: &[&str]) -> Option<String> {
    if FC_GAVE_UP.load(Ordering::Relaxed) {
        return None;
    }
    let mut cmd = Command::new("fc-match");
    cmd.args(args);
    match run_with_timeout(cmd, FC_MATCH_TIMEOUT) {
        Ok(out) => String::from_utf8(out).ok(),
        Err(e) => {
            tracing::warn!("fc-match: {e}");
            if e.starts_with("timed out") {
                FC_GAVE_UP.store(true, Ordering::Relaxed);
            }
            None
        }
    }
}

fn fc_match() -> Option<PathBuf> {
    let p = PathBuf::from(fc(&["-f", "%{file}", "monospace"])?.trim());
    if p.is_file() {
        Some(p)
    } else {
        tracing::warn!("fc-match: {} is not a file", p.display());
        None
    }
}

/// Splits `"<file>\t<family>,<family>"` and returns the file only when `want` is one of the
/// families, so a substitute font does not pass for the requested family.
fn family_file(out: &str, want: &str) -> Option<PathBuf> {
    let (file, families) = out.split_once('\t')?;
    families
        .split(',')
        .any(|f| f.trim() == want)
        .then(|| PathBuf::from(file.trim()))
}

fn fc_family(want: &str) -> Option<PathBuf> {
    let out = fc(&["-f", "%{file}\t%{family}", want])?;
    let p = family_file(&out, want)?;
    p.is_file().then_some(p)
}

fn push_unique(dirs: &mut Vec<PathBuf>, p: PathBuf) {
    if !dirs.contains(&p) {
        dirs.push(p);
    }
}

/// Font directories in search order: the XDG data home, `~/.fonts`, then the XDG data dirs,
/// each with `/fonts` appended. Relative and empty entries are skipped.
fn font_dirs(
    data_home: Option<OsString>,
    home: Option<PathBuf>,
    data_dirs: Option<OsString>,
) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    match data_home.filter(|d| !d.is_empty()) {
        Some(d) => {
            let d = PathBuf::from(d);
            if d.is_absolute() {
                push_unique(&mut dirs, d.join("fonts"));
            }
        }
        None => {
            if let Some(home) = &home {
                push_unique(&mut dirs, home.join(".local/share/fonts"));
            }
        }
    }
    if let Some(home) = &home {
        push_unique(&mut dirs, home.join(".fonts"));
    }
    let data_dirs = data_dirs
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| OsString::from("/usr/local/share:/usr/share"));
    for entry in std::env::split_paths(&data_dirs) {
        if entry.as_os_str().is_empty() || entry.is_relative() {
            continue;
        }
        push_unique(&mut dirs, entry.join("fonts"));
    }
    dirs
}

/// The font directories of this system, in search order.
fn system_font_dirs() -> Vec<PathBuf> {
    font_dirs(
        std::env::var_os("XDG_DATA_HOME"),
        std::env::var_os("HOME").map(PathBuf::from),
        std::env::var_os("XDG_DATA_DIRS"),
    )
}

fn collect_fonts(dir: &Path, names: &[&str], depth: usize, hits: &mut Vec<(usize, PathBuf)>) {
    if depth > MAX_DEPTH {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            collect_fonts(&path, names, depth + 1, hits);
        } else if meta.is_file() {
            let rank = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| names.iter().position(|w| *w == n));
            if let Some(rank) = rank {
                hits.push((rank, path));
            }
        }
    }
}

/// Finds files named in `names` under `dirs`, one directory at a time; within a directory the
/// hits are ordered by rank in `names` and then by path.
fn probe(dirs: &[PathBuf], names: &[&str]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for dir in dirs {
        let mut hits = Vec::new();
        collect_fonts(dir, names, 0, &mut hits);
        hits.sort();
        for (_, path) in hits {
            if !out.contains(&path) {
                out.push(path);
            }
        }
    }
    out
}

fn be_u32(b: &[u8], at: usize) -> Option<u32> {
    let s = b.get(at..at.checked_add(4)?)?;
    Some(u32::from_be_bytes(s.try_into().ok()?))
}

/// Mirrors `FontRef::from_index(bytes, 0)` of read-fonts 0.41.0, the only fallible call in
/// `FontFace::new` of epaint 0.36.2, which panics on `Err`. An egui upgrade must re-check
/// `FontFace::new` and this function.
fn parseable(bytes: &[u8]) -> bool {
    const VERSIONS: [u32; 3] = [0x0001_0000, 0x4F54_544F, 0x7472_7565];
    let sfnt_at = |off: usize| {
        off.checked_add(12).is_some_and(|end| end <= bytes.len())
            && be_u32(bytes, off).is_some_and(|v| VERSIONS.contains(&v))
    };
    if bytes.len() >= 12 && &bytes[..4] == b"ttcf" {
        // Collection: no fallback to the single-font branch.
        let Some(n) = be_u32(bytes, 8).filter(|&n| n >= 1) else {
            return false;
        };
        let offsets_end = (n as usize).checked_mul(4).and_then(|l| l.checked_add(12));
        if offsets_end.is_none_or(|end| end > bytes.len()) {
            return false;
        }
        return be_u32(bytes, 12).is_some_and(|off| sfnt_at(off as usize));
    }
    sfnt_at(0)
}

/// Largest font file read; real font files are far smaller.
const MAX_FONT_BYTES: u64 = 64 * 1024 * 1024;

fn size_rejection(len: u64) -> Option<&'static str> {
    (len > MAX_FONT_BYTES).then_some("file too large")
}

/// Reads `path` and returns its bytes when egui can load them, else the reason text.
fn load(path: &Path) -> Result<Vec<u8>, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("not a regular file".into());
    }
    if let Some(r) = size_rejection(meta.len()) {
        return Err(r.into());
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    if parseable(&bytes) {
        Ok(bytes)
    } else {
        Err("not a TrueType/OpenType font".into())
    }
}

/// `Some("Rejected: <reason>")` when `path` cannot be installed, `None` when it can.
pub fn rejection(path: &Path) -> Option<String> {
    load(path).err().map(|r| format!("Rejected: {r}"))
}

/// Font paths to try, in order: the configured one first (not filtered, so a missing file is
/// reported), then the Nerd Font files found in `dirs`.
fn sources(configured: Option<&Path>, dirs: &[PathBuf]) -> impl Iterator<Item = PathBuf> {
    configured
        .map(Path::to_path_buf)
        .into_iter()
        .chain(probe(dirs, NERD_FILES))
}

fn find(configured: Option<&Path>, dirs: &[PathBuf]) -> Option<(PathBuf, Vec<u8>)> {
    sources(configured, dirs)
        .chain(NERD_FAMILIES.iter().filter_map(|f| fc_family(f)))
        .chain(std::iter::once_with(fc_match).flatten())
        .find_map(|p| match load(&p) {
            Ok(bytes) => Some((p, bytes)),
            Err(r) => {
                tracing::warn!("font {}: {r}", p.display());
                None
            }
        })
}

/// Returns true when a Nerd Font was installed (icon glyphs available).
pub fn install(ctx: &egui::Context, configured: Option<&Path>) -> bool {
    let mut defs = FontDefinitions::default();
    let mut nerd = false;
    if let Some((path, bytes)) = find(configured, &system_font_dirs()) {
        defs.font_data
            .insert("system-mono".into(), Arc::new(FontData::from_owned(bytes)));
        for fam in [FontFamily::Monospace, FontFamily::Proportional] {
            defs.families
                .entry(fam)
                .or_default()
                .insert(0, "system-mono".into());
        }
        nerd = path.to_string_lossy().contains("Nerd");
        tracing::info!("font: {}", path.display());
    }
    ctx.set_fonts(defs);
    nerd
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::test_dir;

    #[test]
    fn run_with_timeout_kills_and_reports() {
        let mut sleep = Command::new("sleep");
        sleep.arg("5");
        let t = Instant::now();
        let e = run_with_timeout(sleep, Duration::from_millis(100)).unwrap_err();
        assert!(e.starts_with("timed out"), "{e}");
        assert!(t.elapsed() < Duration::from_secs(1));
        let mut ok = Command::new("printf");
        ok.arg("x");
        assert_eq!(
            run_with_timeout(ok, Duration::from_secs(5)),
            Ok(b"x".to_vec())
        );
        assert!(run_with_timeout(Command::new("false"), Duration::from_secs(5)).is_err());
    }

    #[test]
    fn font_dirs_follow_xdg() {
        let home = PathBuf::from("/home/u");
        let all = font_dirs(
            Some("/data".into()),
            Some(home.clone()),
            Some("/usr/local/share:/usr/share".into()),
        );
        assert_eq!(
            all,
            vec![
                PathBuf::from("/data/fonts"),
                home.join(".fonts"),
                PathBuf::from("/usr/local/share/fonts"),
                PathBuf::from("/usr/share/fonts"),
            ]
        );

        let no_data_home = font_dirs(
            None,
            Some(home.clone()),
            Some("/usr/local/share:/usr/share".into()),
        );
        assert_eq!(no_data_home.first(), Some(&home.join(".local/share/fonts")));

        let no_data_dirs = font_dirs(Some("/data".into()), Some(home.clone()), None);
        assert_eq!(
            no_data_dirs,
            vec![
                PathBuf::from("/data/fonts"),
                home.join(".fonts"),
                PathBuf::from("/usr/local/share/fonts"),
                PathBuf::from("/usr/share/fonts"),
            ]
        );

        let relative = font_dirs(
            Some("/data".into()),
            Some(home.clone()),
            Some("rel/share:/usr/share".into()),
        );
        assert!(!relative.contains(&PathBuf::from("rel/share/fonts")));

        let duplicate = font_dirs(
            Some("/data".into()),
            Some(home.clone()),
            Some("/usr/share:/usr/share".into()),
        );
        assert_eq!(
            duplicate
                .iter()
                .filter(|d| *d == Path::new("/usr/share/fonts"))
                .count(),
            1
        );
    }

    #[test]
    fn probe_finds_nested_by_rank() {
        let root = test_dir("font-probe");
        let a = root.join("a");
        let nested = a.join("b/c/d");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(a.join("CaskaydiaMonoNerdFont-Regular.ttf"), b"").unwrap();
        std::fs::write(nested.join("JetBrainsMonoNerdFont-Regular.ttf"), b"").unwrap();
        let too_deep = nested.join("e");
        std::fs::create_dir_all(&too_deep).unwrap();
        std::fs::write(too_deep.join("JetBrainsMonoNLNerdFont-Regular.ttf"), b"").unwrap();
        let second = test_dir("font-probe-second");
        std::fs::write(second.join("JetBrainsMonoNerdFont-Regular.ttf"), b"").unwrap();

        let got = probe(&[root.clone(), second.clone()], NERD_FILES);
        assert_eq!(
            got,
            vec![
                nested.join("JetBrainsMonoNerdFont-Regular.ttf"),
                a.join("CaskaydiaMonoNerdFont-Regular.ttf"),
                second.join("JetBrainsMonoNerdFont-Regular.ttf"),
            ]
        );
    }

    #[test]
    fn family_file_rejects_substitute() {
        assert_eq!(
            family_file(
                "/usr/share/fonts/liberation/LiberationSans-Regular.ttf\tLiberation Sans",
                "JetBrainsMono Nerd Font"
            ),
            None
        );
        assert_eq!(
            family_file(
                "/x/JetBrainsMonoNerdFont-Regular.ttf\tJetBrainsMono Nerd Font,JetBrainsMono NF",
                "JetBrainsMono Nerd Font"
            ),
            Some(PathBuf::from("/x/JetBrainsMonoNerdFont-Regular.ttf"))
        );
    }

    #[test]
    fn missing_configured_path_is_tried_first() {
        let missing = Path::new("/nonexistent/khz-font.ttf");
        assert_eq!(sources(Some(missing), &[]).next().as_deref(), Some(missing));
    }

    #[test]
    fn rejects_text_file_and_install_does_not_panic() {
        let dir = test_dir("font-bad");
        let p = dir.join("bad.ttf");
        std::fs::write(&p, "not a font").unwrap();
        assert_eq!(
            rejection(&p).as_deref(),
            Some("Rejected: not a TrueType/OpenType font")
        );
        assert_ne!(find(Some(&p), &[]).map(|(q, _)| q), Some(p.clone()));
        let ctx = egui::Context::default();
        install(&ctx, Some(&p));
        ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.label("khz");
        })
        .drop_without_applying_deltas();
    }

    #[test]
    fn accepts_egui_default_fonts() {
        for (name, d) in &FontDefinitions::default().font_data {
            assert!(parseable(&d.font), "{name}");
        }
    }

    fn ttc(num: u32, offsets: &[u32], tail: &[u8]) -> Vec<u8> {
        let mut v = b"ttcf".to_vec();
        v.extend([0, 1, 0, 0]);
        v.extend(num.to_be_bytes());
        for o in offsets {
            v.extend(o.to_be_bytes());
        }
        v.extend(tail);
        v
    }

    #[test]
    fn byte_check_mirrors_from_index() {
        let sfnt = |tag: &[u8]| [tag, &[0u8; 8]].concat();
        assert!(parseable(&sfnt(b"OTTO")));
        assert!(parseable(&sfnt(&[0, 1, 0, 0])));
        assert!(parseable(&sfnt(b"true")));
        assert!(!parseable(b"OTTO\0\0\0\0\0\0\0"));
        assert!(!parseable(&sfnt(b"wOFF")));
        assert!(!parseable(&ttc(0, &[], &[0; 12])));
        assert!(!parseable(&ttc(2, &[20], &sfnt(&[0, 1, 0, 0]))));
        assert!(!parseable(&ttc(1, &[1000], &[0; 12])));
        assert!(!parseable(&ttc(1, &[20], &[0, 1, 0, 0, 0, 0])));
        assert!(!parseable(&ttc(1, &[16], &sfnt(b"ttcf"))));
        assert!(parseable(&ttc(1, &[16], &sfnt(&[0, 1, 0, 0]))));
    }

    #[test]
    fn rejects_directory_and_oversize_without_reading() {
        let dir = test_dir("font-dir");
        assert_eq!(
            rejection(&dir).as_deref(),
            Some("Rejected: not a regular file")
        );
        assert_eq!(size_rejection(MAX_FONT_BYTES), None);
        assert_eq!(size_rejection(MAX_FONT_BYTES + 1), Some("file too large"));
    }

    #[test]
    fn rejection_reports_missing_file() {
        let p = test_dir("font-missing").join("none.ttf");
        assert!(rejection(&p).unwrap().starts_with("Rejected: "));
    }
}
