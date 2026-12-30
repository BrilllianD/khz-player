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

/// Scripts that get a fallback face: Japanese, Thai, Arabic.
const FALLBACK_LANGS: &[&str] = &["ja", "th", "ar"];

/// How many `fc-match` candidates per language are tried before giving up on it.
const FALLBACK_CANDIDATES: usize = 3;

/// Longest `fc-match` is given before start-up goes on without it.
const FC_MATCH_TIMEOUT: Duration = Duration::from_secs(2);

/// Why `run_with_timeout` did not return stdout.
#[derive(Debug)]
pub(crate) enum RunError {
    /// The process could not be started, for example a missing binary.
    Spawn(String),
    /// The process ran past the limit and was killed.
    Timeout(Duration),
    /// Any other failure: wait error, unreadable stdout, non-zero exit.
    Other(String),
}

impl std::fmt::Display for RunError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Spawn(e) => write!(f, "cannot run: {e}"),
            Self::Timeout(limit) => write!(f, "timed out after {limit:?}"),
            Self::Other(e) => f.write_str(e),
        }
    }
}

/// Runs `cmd` and returns its stdout; kills it and fails past `limit`.
///
/// A thread drains stdout while the child runs, so output larger than the pipe buffer does not
/// block the child (sorted `fc-match` output can reach that size).
pub(crate) fn run_with_timeout(mut cmd: Command, limit: Duration) -> Result<Vec<u8>, RunError> {
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| RunError::Spawn(e.to_string()))?;
    let mut so = child
        .stdout
        .take()
        .ok_or_else(|| RunError::Other("no stdout pipe".to_string()))?;
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        so.read_to_end(&mut out).map_err(|e| e.to_string())?;
        Ok::<Vec<u8>, String>(out)
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {}
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = reader.join();
                return Err(RunError::Other(e.to_string()));
            }
        }
        if start.elapsed() >= limit {
            let _ = child.kill();
            let _ = child.wait();
            let _ = reader.join();
            return Err(RunError::Timeout(limit));
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let out = reader
        .join()
        .map_err(|_| RunError::Other("stdout reader panicked".to_string()))?
        .map_err(RunError::Other)?;
    if !status.success() {
        return Err(RunError::Other(format!("exit {status}")));
    }
    Ok(out)
}

/// Set once an `fc-match` call times out or cannot be spawned, so the remaining calls neither
/// stack more 2 s waits nor repeat the spawn warning.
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
            if matches!(e, RunError::Spawn(_) | RunError::Timeout(_)) {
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
/// each with `/fonts` appended. A relative or empty value counts as unset, per the XDG spec.
fn font_dirs(
    data_home: Option<OsString>,
    home: Option<PathBuf>,
    data_dirs: Option<OsString>,
) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    match data_home.filter(|d| !d.is_empty()).map(PathBuf::from) {
        Some(d) if d.is_absolute() => push_unique(&mut dirs, d.join("fonts")),
        _ => {
            if let Some(home) = &home {
                push_unique(&mut dirs, home.join(".local/share/fonts"));
            }
        }
    }
    if let Some(home) = &home {
        push_unique(&mut dirs, home.join(".fonts"));
    }
    let absolute = |value: &OsString| -> Vec<PathBuf> {
        std::env::split_paths(value)
            .filter(|e| !e.as_os_str().is_empty() && e.is_absolute())
            .collect()
    };
    let mut entries = data_dirs
        .filter(|d| !d.is_empty())
        .map(|d| absolute(&d))
        .unwrap_or_default();
    if entries.is_empty() {
        entries = absolute(&OsString::from("/usr/local/share:/usr/share"));
    }
    for entry in entries {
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

/// Mirrors `FontRef::from_index(bytes, index)` of read-fonts 0.41.0, the only fallible call in
/// `FontFace::new` of epaint 0.36.2, which panics on `Err`. An egui upgrade must re-check
/// `FontFace::new` and this function.
fn parseable_at(bytes: &[u8], index: u32) -> bool {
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
        if index >= n {
            return false;
        }
        let offsets_end = (n as usize).checked_mul(4).and_then(|l| l.checked_add(12));
        if offsets_end.is_none_or(|end| end > bytes.len()) {
            return false;
        }
        return be_u32(bytes, 12 + 4 * index as usize).is_some_and(|off| sfnt_at(off as usize));
    }
    index == 0 && sfnt_at(0)
}

/// `parseable_at` for the face index zero; the tests use it to check the mirror.
#[cfg(test)]
fn parseable(bytes: &[u8]) -> bool {
    parseable_at(bytes, 0)
}

/// Largest font file read; real font files are far smaller.
const MAX_FONT_BYTES: u64 = 64 * 1024 * 1024;

fn size_rejection(len: u64) -> Option<&'static str> {
    (len > MAX_FONT_BYTES).then_some("file too large")
}

/// Reads `path` and returns its bytes when egui can load face `index` of it, else the reason
/// text. `limit` applies the 64 MiB size check (the primary font keeps it).
fn load_face(path: &Path, index: u32, limit: bool) -> Result<Vec<u8>, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("not a regular file".into());
    }
    if limit && let Some(r) = size_rejection(meta.len()) {
        return Err(r.into());
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    if parseable_at(&bytes, index) {
        Ok(bytes)
    } else {
        Err("not a TrueType/OpenType font".into())
    }
}

/// Reads face zero of `path` and returns its bytes when egui can load them, else the reason.
fn load(path: &Path) -> Result<Vec<u8>, String> {
    load_face(path, 0, true)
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

/// A loaded fallback font face.
struct Face {
    name: String,
    path: PathBuf,
    index: u32,
    bytes: Vec<u8>,
}

/// Parses sorted `fc-match` output of `"<file>\t<index>\t<langs>"` lines and keeps the faces
/// whose `|`-separated langset contains `lang` exactly, in order, once per masked `(path, index)`.
/// Only the low 16 bits of the index are the face number: fontconfig stores a named-instance
/// number (a variable font instance) in the upper bits, and egui cannot load those as collection
/// indices. Several instances of one face mask to the same pair and would otherwise be loaded
/// again and again.
fn lang_faces(out: &str, lang: &str) -> Vec<(PathBuf, u32)> {
    let mut faces: Vec<(PathBuf, u32)> = Vec::new();
    for line in out.lines() {
        let mut fields = line.split('\t');
        let Some(file) = fields.next() else { continue };
        let Some(index) = fields.next().and_then(|i| i.parse::<u32>().ok()) else {
            continue;
        };
        let index = index & 0xFFFF;
        let Some(langs) = fields.next() else { continue };
        if langs.split('|').any(|l| l == lang) {
            let face = (PathBuf::from(file), index);
            if !faces.contains(&face) {
                faces.push(face);
            }
        }
    }
    faces
}

/// True when face `index` of `bytes` has vector outlines: a `glyf`, `CFF ` or `CFF2` table.
/// Bitmap-only faces (`.otb`) pass `parseable_at`, but egui has no glyphs to draw from them.
fn has_outlines(bytes: &[u8], index: u32) -> bool {
    let base = if bytes.len() >= 12 && &bytes[..4] == b"ttcf" {
        match be_u32(bytes, 12 + 4 * index as usize) {
            Some(off) => off as usize,
            None => return false,
        }
    } else {
        0
    };
    (|| {
        let count_at = base.checked_add(4)?;
        let count = u16::from_be_bytes(
            bytes
                .get(count_at..count_at.checked_add(2)?)?
                .try_into()
                .ok()?,
        );
        let tag = |i: usize| -> Option<&[u8]> {
            let at = base.checked_add(12)?.checked_add(i.checked_mul(16)?)?;
            bytes.get(at..at.checked_add(4)?)
        };
        Some(
            (0..count as usize)
                .any(|i| tag(i).is_some_and(|t| t == b"glyf" || t == b"CFF " || t == b"CFF2")),
        )
    })()
    .unwrap_or(false)
}

/// Logs one warning per language, and only when it has candidate failures and none loaded.
fn warn_fallback_failed(lang: &str, failures: &[String]) {
    if !failures.is_empty() {
        tracing::warn!(
            "fallback font ({lang}): no usable font ({})",
            failures.join("; ")
        );
    }
}

/// Loads a system face for each language in `FALLBACK_LANGS`, skipping faces already chosen
/// (or the primary at index 0) and trying at most `FALLBACK_CANDIDATES` per language. When no
/// candidate loads, logs one warning for that language.
fn find_fallbacks(primary: Option<&Path>) -> Vec<Face> {
    let mut faces: Vec<Face> = Vec::new();
    let mut chosen: Vec<(PathBuf, u32)> = Vec::new();
    for lang in FALLBACK_LANGS {
        let Some(out) = fc(&[
            "-s",
            "-f",
            "%{file}\t%{index}\t%{lang}\n",
            &format!(":lang={lang}"),
        ]) else {
            continue;
        };
        let mut tried = 0;
        let mut failures: Vec<String> = Vec::new();
        let mut loaded = false;
        for (path, index) in lang_faces(&out, lang) {
            if tried >= FALLBACK_CANDIDATES {
                break;
            }
            if chosen.contains(&(path.clone(), index)) {
                continue;
            }
            if primary.is_some_and(|p| p == path && index == 0) {
                continue;
            }
            tried += 1;
            match load_face(&path, index, false) {
                Ok(bytes) if has_outlines(&bytes, index) => {
                    let face = Face {
                        name: format!("fallback-{lang}"),
                        path,
                        index,
                        bytes,
                    };
                    tracing::info!(
                        "fallback font ({lang}): {} #{}",
                        face.path.display(),
                        face.index
                    );
                    chosen.push((face.path.clone(), face.index));
                    faces.push(face);
                    loaded = true;
                    break;
                }
                Ok(_) => failures.push(format!("{}: no outlines", path.display())),
                Err(r) => failures.push(format!("{}: {r}", path.display())),
            }
        }
        if !loaded {
            warn_fallback_failed(lang, &failures);
        }
    }
    faces
}

/// Assembles the egui font definitions: the primary (if any) first in both families, then the
/// egui defaults, then each fallback in order. The bool says whether the primary is a Nerd Font.
fn definitions(
    primary: Option<(PathBuf, Vec<u8>)>,
    fallbacks: Vec<Face>,
) -> (FontDefinitions, bool) {
    let mut defs = FontDefinitions::default();
    let mut nerd = false;
    if let Some((path, bytes)) = primary {
        defs.font_data
            .insert("system-mono".into(), Arc::new(FontData::from_owned(bytes)));
        for fam in [FontFamily::Monospace, FontFamily::Proportional] {
            defs.families
                .entry(fam)
                .or_default()
                .insert(0, "system-mono".into());
        }
        nerd = path.to_string_lossy().contains("Nerd");
    }
    for face in fallbacks {
        defs.font_data.insert(
            face.name.clone(),
            Arc::new(FontData {
                index: face.index,
                ..FontData::from_owned(face.bytes)
            }),
        );
        for fam in [FontFamily::Monospace, FontFamily::Proportional] {
            defs.families
                .entry(fam)
                .or_default()
                .push(face.name.clone());
        }
    }
    (defs, nerd)
}

/// Returns true when a Nerd Font was installed (icon glyphs available).
pub fn install(ctx: &egui::Context, configured: Option<&Path>) -> bool {
    let primary = find(configured, &system_font_dirs());
    if let Some((path, _)) = &primary {
        tracing::info!("font: {}", path.display());
    }
    let fallbacks = find_fallbacks(primary.as_ref().map(|(path, _)| path.as_path()));
    let (defs, nerd) = definitions(primary, fallbacks);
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
        assert!(matches!(e, RunError::Timeout(_)), "{e:?}");
        assert!(t.elapsed() < Duration::from_secs(1));
        let mut ok = Command::new("printf");
        ok.arg("x");
        assert_eq!(
            run_with_timeout(ok, Duration::from_secs(5)).unwrap(),
            b"x".to_vec()
        );
        assert!(run_with_timeout(Command::new("false"), Duration::from_secs(5)).is_err());
    }

    #[test]
    fn run_with_timeout_reports_missing_binary() {
        let missing = Command::new("/nonexistent/khz-fc-match");
        let e = run_with_timeout(missing, Duration::from_secs(1)).unwrap_err();
        assert!(matches!(e, RunError::Spawn(_)), "{e:?}");
    }

    #[test]
    fn run_with_timeout_drains_large_output() {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", "head -c 200000 /dev/zero"]);
        let t = Instant::now();
        let out = run_with_timeout(cmd, Duration::from_secs(5)).unwrap();
        assert_eq!(out.len(), 200000);
        assert!(t.elapsed() < Duration::from_secs(1), "{:?}", t.elapsed());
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
    fn relative_xdg_values_fall_back_to_defaults() {
        let home = PathBuf::from("/home/u");
        let dirs = font_dirs(
            Some("rel/data".into()),
            Some(home.clone()),
            Some("rel/share".into()),
        );
        assert_eq!(
            dirs,
            vec![
                home.join(".local/share/fonts"),
                home.join(".fonts"),
                PathBuf::from("/usr/local/share/fonts"),
                PathBuf::from("/usr/share/fonts"),
            ]
        );
    }

    #[test]
    fn fallback_failures_log_one_warning_per_language() {
        use std::sync::{Arc, Mutex};

        #[derive(Clone)]
        struct Buf(Arc<Mutex<Vec<u8>>>);
        impl std::io::Write for Buf {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(b);
                Ok(b.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Buf {
            type Writer = Buf;
            fn make_writer(&'a self) -> Buf {
                self.clone()
            }
        }

        let buf = Buf(Arc::new(Mutex::new(Vec::new())));
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_max_level(tracing::Level::WARN)
            .with_writer(buf.clone())
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            warn_fallback_failed(
                "ja",
                &[
                    "/a.ttf: no outlines".into(),
                    "/b.ttf: not a TrueType/OpenType font".into(),
                    "/c.ttf: no such file".into(),
                ],
            );
            warn_fallback_failed("th", &[]);
        });
        let log = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
        assert_eq!(log.matches("fallback font (ja)").count(), 1, "{log}");
        assert!(!log.contains("fallback font (th)"), "{log}");
    }

    #[test]
    fn has_outlines_rejects_bitmap_only_faces() {
        fn sfnt(tags: &[&[u8; 4]]) -> Vec<u8> {
            let mut v = vec![0, 1, 0, 0];
            v.extend((tags.len() as u16).to_be_bytes());
            v.extend([0; 6]);
            for tag in tags {
                v.extend(*tag);
                v.extend([0; 12]);
            }
            v
        }
        assert!(has_outlines(&sfnt(&[b"head", b"glyf"]), 0));
        assert!(has_outlines(&sfnt(&[b"CFF "]), 0));
        assert!(has_outlines(&sfnt(&[b"CFF2"]), 0));
        assert!(!has_outlines(&sfnt(&[b"EBDT", b"EBLC"]), 0));
        assert!(!has_outlines(b"junk", 0));

        let glyf = sfnt(&[b"head", b"glyf"]);
        let bitmap = sfnt(&[b"EBDT", b"EBLC"]);
        let first = 12 + 4 * 2;
        let coll = ttc(
            2,
            &[first as u32, (first + glyf.len()) as u32],
            &[glyf, bitmap].concat(),
        );
        assert!(has_outlines(&coll, 0));
        assert!(!has_outlines(&coll, 1));
        assert!(!has_outlines(&coll, 2));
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
    fn lang_faces_filters_by_lang() {
        let out = "/usr/share/fonts/liberation/LiberationSans-Regular.ttf\t0\ten|de|fr\n\
/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc\t2\tja|zh-cn|ko\n\
/usr/share/fonts/noto-cjk/NotoSansCJK-VF.ttc\t65536\tja|zh-cn|ko\n\
/usr/share/fonts/noto-cjk/NotoSansCJK-VF.ttc\t131072\tja|zh-cn|ko\n\
/x/broken.ttf\tx\tja\n\
/x/not-arabic.ttf\t0\tbar|mar\n";
        assert_eq!(
            lang_faces(out, "ja"),
            vec![
                (
                    PathBuf::from("/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc"),
                    2
                ),
                (
                    PathBuf::from("/usr/share/fonts/noto-cjk/NotoSansCJK-VF.ttc"),
                    0
                ),
            ]
        );
        assert!(lang_faces(out, "ar").is_empty());
    }

    #[test]
    fn families_keep_primary_first_fallback_last() {
        let defaults = FontDefinitions::default();
        let hack = defaults.font_data["Hack"].font.to_vec();
        let ubuntu = defaults.font_data["Ubuntu-Light"].font.to_vec();
        let (defs, nerd) = definitions(
            Some(("/x/JetBrainsMonoNerdFont-Regular.ttf".into(), hack)),
            vec![Face {
                name: "fallback-ja".into(),
                path: "/x/NotoSansCJK-Regular.ttc".into(),
                index: 0,
                bytes: ubuntu,
            }],
        );
        assert!(nerd);
        assert_eq!(defs.font_data["fallback-ja"].index, 0);
        for fam in [FontFamily::Monospace, FontFamily::Proportional] {
            let mut want = vec!["system-mono".to_string()];
            want.extend(defaults.families[&fam].iter().cloned());
            want.push("fallback-ja".to_string());
            assert_eq!(defs.families[&fam], want, "{fam:?}");
        }

        let (plain, nerd) = definitions(None, vec![]);
        assert!(!nerd);
        for fam in [FontFamily::Monospace, FontFamily::Proportional] {
            assert_eq!(plain.families[&fam], defaults.families[&fam], "{fam:?}");
        }

        let ctx = egui::Context::default();
        ctx.set_fonts(defs);
        ctx.run_ui(egui::RawInput::default(), |_| {})
            .drop_without_applying_deltas();
    }

    #[test]
    fn font_only_in_user_dir_is_found() {
        let home = test_dir("font-user-dir");
        let dir = home.join(".local/share/fonts/nerd");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("JetBrainsMonoNerdFont-Regular.ttf");
        let hack = FontDefinitions::default().font_data["Hack"].font.to_vec();
        std::fs::write(&path, hack).unwrap();

        let dirs = font_dirs(None, Some(home), Some("/nonexistent-khz".into()));
        let found = find(None, &dirs).map(|(p, _)| p);
        assert_eq!(found, Some(path));
    }

    #[test]
    fn fallback_renders_japanese() {
        let ctx = egui::Context::default();
        let faces = find_fallbacks(None);
        if !faces.iter().any(|f| f.name == "fallback-ja") {
            eprintln!("skipped: no Japanese system font found");
            return;
        }
        ctx.set_fonts(definitions(None, faces).0);
        ctx.run_ui(egui::RawInput::default(), |_| {})
            .drop_without_applying_deltas();
        let text = "日本語のタイトル";
        assert!(
            ctx.fonts_mut(|f| f.has_glyphs(&egui::FontId::proportional(14.0), text)),
            "proportional"
        );
        assert!(
            ctx.fonts_mut(|f| f.has_glyphs(&egui::FontId::monospace(14.0), text)),
            "monospace"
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
    fn parseable_at_checks_index() {
        let sfnt = |tag: &[u8]| [tag, &[0u8; 8]].concat();
        let two = ttc(
            2,
            &[20, 32],
            &[sfnt(&[0, 1, 0, 0]), sfnt(&[0, 1, 0, 0])].concat(),
        );
        assert!(parseable_at(&two, 0));
        assert!(parseable_at(&two, 1));
        assert!(!parseable_at(&two, 2));
        assert!(!parseable_at(&sfnt(&[0, 1, 0, 0]), 1));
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
