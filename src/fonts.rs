//! Picks a system Nerd Font (monospace) and installs it as the primary font.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{FontData, FontDefinitions, FontFamily};

const CANDIDATES: &[&str] = &[
    "/usr/share/fonts/TTF/JetBrainsMonoNerdFont-Regular.ttf",
    "/usr/share/fonts/TTF/CaskaydiaMonoNerdFont-Regular.ttf",
    "/usr/share/fonts/TTF/JetBrainsMonoNLNerdFont-Regular.ttf",
];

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

fn fc_match() -> Option<PathBuf> {
    let mut cmd = Command::new("fc-match");
    cmd.args(["-f", "%{file}", "monospace"]);
    let out = match run_with_timeout(cmd, FC_MATCH_TIMEOUT) {
        Ok(o) => o,
        Err(e) => {
            tracing::warn!("fc-match: {e}");
            return None;
        }
    };
    let p = PathBuf::from(String::from_utf8(out).ok()?.trim());
    if p.is_file() {
        Some(p)
    } else {
        tracing::warn!("fc-match: {} is not a file", p.display());
        None
    }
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
/// reported), then the known candidates that exist.
fn sources(configured: Option<&Path>) -> impl Iterator<Item = PathBuf> {
    configured
        .map(Path::to_path_buf)
        .into_iter()
        .chain(CANDIDATES.iter().map(PathBuf::from).filter(|p| p.is_file()))
}

fn find(configured: Option<&Path>) -> Option<(PathBuf, Vec<u8>)> {
    sources(configured)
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
    if let Some((path, bytes)) = find(configured) {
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
    fn missing_configured_path_is_tried_first() {
        let missing = Path::new("/nonexistent/khz-font.ttf");
        assert_eq!(sources(Some(missing)).next().as_deref(), Some(missing));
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
        assert_ne!(find(Some(&p)).map(|(q, _)| q), Some(p.clone()));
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
