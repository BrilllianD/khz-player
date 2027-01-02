//! yt-dlp download job. Verified 2026-11-27 with yt-dlp 2026.10.26 (notes in ~/mem khz-player
//! `notes/yt-dlp-output-contract.md`): with `--no-quiet` the `KHZ|T`, `KHZ|P`, `KHZ|S` and
//! `KHZ|F` lines arrive on stdout and only `WARNING:`/`ERROR:` on stderr (both pipes are read).
//! Missing numbers render as `NA`. The streams were rechecked with yt-dlp 2026.12.12.
//! `KHZ|P` carries downloaded, total, estimate, eta and speed; a `WARNING:` or
//! `[download] Got error:` line that mentions `Retrying` becomes `Retrying(text)`.
//! R1 `--no-quiet` is passed because `--print` implies quiet, which hides the retry lines of the
//! media download. R2 `NA` is the only token: nothing added. R3 `--embed-thumbnail` works for
//! Opus with mutagen installed (cover in the `.opus`). R4 a repeated download is a new one and
//! still prints `KHZ|F`: no `--force-overwrites`, and yt-dlp never writes into the download
//! folder. Audio `.opus`, AAC only `.m4a`, video `.mp4`.
//! Postprocessors: ExtractAudio, VideoConvertor (the WAV to FLAC step, reported for every audio
//! download), FixupM4a, Merger, Metadata, EmbedThumbnail, MoveFiles.
//! Sites that yt-dlp lacks come from the yt-dlp plugin modules in `src/ytdlp/`, see `unpack_plugin`.
//!
//! Event order: stdout and stderr are read by two threads, so order holds only within one
//! stream; consumers must tolerate any order between the two.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crossbeam_channel::RecvTimeoutError;
use walkdir::WalkDir;

use crate::job::{self, Cancel, Job, Sink, Terminal};
use crate::library::{Track, tags};

/// Grace between SIGTERM and SIGKILL on cancel and on quit.
const KILL_AFTER: Duration = Duration::from_secs(1);
/// Longest quit waits for a cancelled download to stop (cancel poll `TICK` + `KILL_AFTER` +
/// reap and cleanup).
pub const QUIT_WAIT: Duration = Duration::from_millis(1500);
/// No real progress for this long fails the job (see `StallClock`); longer than the 220 s after
/// which yt-dlp gives up on a dead file itself.
const STALL_LIMIT: Duration = Duration::from_secs(300);
/// Grace after yt-dlp exits to read lines still in its pipes.
const EXIT_DRAIN: Duration = Duration::from_millis(300);
/// Poll interval for pipe reads and child status.
const TICK: Duration = Duration::from_millis(100);
/// Longest a tool may take to print its version.
pub const PROBE_LIMIT: Duration = Duration::from_secs(5);
/// Poll interval of a version probe.
const PROBE_TICK: Duration = Duration::from_millis(20);

/// The yt-dlp plugin of khz-player: module file stem, name for the user, source.
const PLUGINS: &[(&str, &str, &str)] = &[
    (
        "khz_mailru",
        "Mail.ru Music",
        include_str!("ytdlp/khz_mailru.py"),
    ),
    (
        "khz_bilibili",
        "Bilibili",
        include_str!("ytdlp/khz_bilibili.py"),
    ),
    (
        "khz_links",
        "audio links",
        include_str!("ytdlp/khz_links.py"),
    ),
];

static JOB_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Paths of the external tools; the default finds both on `PATH`.
#[derive(Debug, Clone)]
pub struct Tools {
    pub ytdlp: PathBuf,
    pub ffmpeg: PathBuf,
}

impl Default for Tools {
    fn default() -> Self {
        Self {
            ytdlp: PathBuf::from("yt-dlp"),
            ffmpeg: PathBuf::from("ffmpeg"),
        }
    }
}

/// A program or library whose version is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Ytdlp,
    Ffmpeg,
    Mpv,
}

/// Probe answers: `Ok(version line)` or the reason it failed; `None` while checking.
#[derive(Debug, Clone, Default)]
pub struct ToolStatus {
    pub ytdlp: Option<Result<String, String>>,
    pub ffmpeg: Option<Result<String, String>>,
    pub mpv: Option<Result<String, String>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub url: String,
    pub dest: PathBuf,
    pub keep_video: bool,
    pub playlist: bool,
    pub max_height: u32,
}

#[derive(Debug, Clone, PartialEq)]
// `File` carries a whole `Track`; events are few, so it is not boxed.
#[allow(clippy::large_enum_variant)]
pub enum DownloadEvent {
    Title(String),
    /// `speed` is bytes/s; `total` is `total_bytes`, else `total_bytes_estimate`.
    Progress {
        percent: Option<f32>,
        downloaded: Option<u64>,
        total: Option<u64>,
        speed: Option<f64>,
        eta_secs: Option<u64>,
    },
    /// Postprocessor name.
    Stage(String),
    /// Final path in `dest`, once per finished item; `track` is its tags, read in the job thread.
    File {
        path: PathBuf,
        track: Option<Track>,
    },
    /// Text of a yt-dlp line that reports a retry (`Retrying (n/m)`).
    Retrying(String),
    Done {
        files: Vec<PathBuf>,
    },
    Failed(String),
    Cancelled,
}

impl Terminal for DownloadEvent {
    fn is_terminal(&self) -> bool {
        matches!(
            self,
            DownloadEvent::Done { .. } | DownloadEvent::Failed(_) | DownloadEvent::Cancelled
        )
    }
}

/// Process groups of the version probes that still run, so that quitting can kill them.
#[derive(Clone, Default)]
pub struct ProbeGroups(Arc<Mutex<Groups>>);

#[derive(Default)]
struct Groups {
    /// Leaders that are not reaped yet, so that no id here can have been reused.
    pids: Vec<u32>,
    /// Quitting: no probe starts any more.
    closed: bool,
}

impl ProbeGroups {
    fn lock(&self) -> MutexGuard<'_, Groups> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Kills every listed probe and refuses new ones. A probe that is still in its spawn is not
    /// waited for: it kills its own child.
    pub fn close(&self) {
        let mut groups = self.lock();
        groups.closed = true;
        for &pid in &groups.pids {
            kill_group(pid, libc::SIGKILL);
        }
    }
}

/// A listed probe group. Dropping it kills the group and takes it off the list, which has to
/// happen before the leader is reaped.
struct Listed<'a> {
    groups: &'a ProbeGroups,
    pid: u32,
}

impl Drop for Listed<'_> {
    fn drop(&mut self) {
        let mut groups = self.groups.lock();
        kill_group(self.pid, libc::SIGKILL);
        groups.pids.retain(|&p| p != self.pid);
    }
}

/// Test hook of a thread's next probe: runs with the child's pid right after the spawn, as part
/// of the spawn step.
#[cfg(test)]
type SpawnHook = Box<dyn FnOnce(u32)>;

#[cfg(test)]
thread_local! {
    static AFTER_SPAWN: std::cell::RefCell<Option<SpawnHook>> = Default::default();
}

/// Version of `tool`: the first line that `<ytdlp> --version` or `<ffmpeg> -version` prints,
/// or that of libmpv. The two programs get up to `limit`; libmpv is asked with no limit.
/// Never call on the UI thread.
pub fn probe(
    tool: Tool,
    tools: &Tools,
    limit: Duration,
    groups: &ProbeGroups,
) -> Result<String, String> {
    let (bin, flag) = match tool {
        Tool::Ytdlp => (&tools.ytdlp, "--version"),
        Tool::Ffmpeg => (&tools.ffmpeg, "-version"),
        Tool::Mpv => return crate::video::libmpv_version(),
    };
    if groups.lock().closed {
        return Err("quitting".into());
    }
    // Spawned without the lock: exec can hang, on a dead network mount for one.
    let mut child = retry_busy(|| {
        Command::new(bin)
            .arg(flag)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()
    })
    .map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => "not found".to_string(),
        _ => e.to_string(),
    })?;
    #[cfg(test)]
    if let Some(hook) = AFTER_SPAWN.take() {
        hook(child.id());
    }
    let pid = child.id();
    let mut list = groups.lock();
    if list.closed {
        // `close` ran during the spawn and could not know this child.
        drop(list);
        kill_group(pid, libc::SIGKILL);
        std::thread::spawn(move || child.wait());
        return Err("quitting".into());
    }
    list.pids.push(pid);
    drop(list);
    let listed = Listed { groups, pid };
    let (tx, rx) = crossbeam_channel::unbounded();
    if let Some(out) = child.stdout.take() {
        pump(out, tx.clone(), false);
    }
    if let Some(err) = child.stderr.take() {
        pump(err, tx.clone(), true);
    }
    drop(tx);
    let started = Instant::now();
    while !child_exited(pid).map_err(|e| e.to_string())? {
        if started.elapsed() >= limit {
            drop(listed);
            // A process stuck in the kernel must not hold the answer.
            std::thread::spawn(move || child.wait());
            return Err(format!("no answer after {limit:?}"));
        }
        std::thread::sleep(PROBE_TICK);
    }
    // Kills the group: children of the tool may still hold the pipes.
    drop(listed);
    let status = child.wait().map_err(|e| e.to_string())?;
    let (mut first_out, mut first_err) = (None, None);
    let deadline = Instant::now() + EXIT_DRAIN;
    while let Ok((stderr, line)) = rx.recv_deadline(deadline) {
        let first = if stderr {
            &mut first_err
        } else {
            &mut first_out
        };
        first.get_or_insert_with(|| line.trim().to_string());
    }
    if !status.success() {
        return Err(format!("exit {status}: {}", first_err.unwrap_or_default()));
    }
    first_out
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "no version".to_string())
}

/// Trimmed URL, or why it cannot be passed to yt-dlp.
pub fn validate_url(s: &str) -> Result<String, String> {
    let t = s.trim();
    if t.is_empty() {
        return Err("empty URL".into());
    }
    if t.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("URL must be one line".into());
    }
    let lower = t.to_ascii_lowercase();
    let rest = lower
        .strip_prefix("http://")
        .or_else(|| lower.strip_prefix("https://"));
    match rest {
        Some(r) if !r.is_empty() => Ok(t.to_string()),
        _ => Err("URL must start with http:// or https://".into()),
    }
}

/// Parent of the per-job temp dirs.
pub fn temp_root() -> PathBuf {
    crate::config::project_dirs()
        .map(|d| d.cache_dir().join("downloads"))
        .unwrap_or_else(|| std::env::temp_dir().join("khz-player-downloads"))
}

/// Removes `job-*` directories left under `root` by an earlier session; anything else is kept.
pub fn sweep_stale_jobs(root: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    let mut removed = 0usize;
    for entry in entries.flatten() {
        if !entry.file_name().to_string_lossy().starts_with("job-") {
            continue;
        }
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if !ft.is_dir() {
            continue;
        }
        match std::fs::remove_dir_all(entry.path()) {
            Ok(()) => removed += 1,
            Err(e) => {
                tracing::warn!("remove stale job dir {}: {e}", entry.path().display());
            }
        }
    }
    if removed > 0 {
        tracing::info!("removed {removed} stale job dirs under {}", root.display());
    }
}

fn na_none(s: &str) -> Option<f64> {
    match s.trim() {
        "" | "NA" | "None" => None,
        t => t.parse::<f64>().ok().filter(|v| v.is_finite()),
    }
}

/// Parses one `KHZ|` protocol line; anything else is `None`.
pub fn parse_line(line: &str) -> Option<DownloadEvent> {
    let line = line.trim_end_matches(['\r', '\n']);
    let rest = line.strip_prefix("KHZ|")?;
    let (tag, body) = rest.split_once('|')?;
    match tag {
        "T" => Some(DownloadEvent::Title(body.to_string())),
        "F" => Some(DownloadEvent::File {
            path: PathBuf::from(body),
            track: None,
        }),
        "S" => {
            let (name, status) = body.split_once('|')?;
            (status == "started" && name != "MetadataParser")
                .then(|| DownloadEvent::Stage(name.to_string()))
        }
        "P" => {
            let f: Vec<&str> = body.split('|').collect();
            if f.len() != 4 && f.len() != 5 {
                return None;
            }
            let downloaded = na_none(f[0]).filter(|v| *v >= 0.0);
            let total = na_none(f[1])
                .filter(|v| *v > 0.0)
                .or_else(|| na_none(f[2]).filter(|v| *v > 0.0));
            let percent = match (downloaded, total) {
                (Some(d), Some(t)) => Some((d / t * 100.0).clamp(0.0, 100.0) as f32),
                _ => None,
            };
            let eta_secs = na_none(f[3])
                .filter(|v| *v >= 0.0)
                .map(|v| v.round() as u64);
            let speed = f.get(4).and_then(|s| na_none(s)).filter(|v| *v >= 0.0);
            Some(DownloadEvent::Progress {
                percent,
                downloaded: downloaded.map(|v| v.round() as u64),
                total: total.map(|v| v.round() as u64),
                speed,
                eta_secs,
            })
        }
        _ => None,
    }
}

/// Text of a yt-dlp line that reports a retry; anything else is `None`.
pub fn retry_text(line: &str) -> Option<String> {
    let line = line.trim();
    let body = if let Some(rest) = line.strip_prefix("WARNING:") {
        rest.trim()
    } else if line.starts_with("[download] Got error:") {
        line
    } else {
        return None;
    };
    body.contains("Retrying").then(|| body.to_string())
}

/// Longest announced pause that is honoured; a huge one would overflow `Instant` arithmetic.
const PAUSE_MAX: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// Pause that yt-dlp announces: `[x] Sleeping 12.50 seconds ...` or `[wait] Waiting for 01:00:00 - ...`.
fn announced_pause(line: &str) -> Option<Duration> {
    let (tag, rest) = line.strip_prefix('[')?.split_once("] ")?;
    let pause = if let Some(rest) = rest.strip_prefix("Sleeping ") {
        let secs = rest.split_whitespace().next()?.parse::<f64>().ok()?;
        Duration::try_from_secs_f64(secs).ok()?
    } else if tag == "wait" {
        let clock = rest
            .strip_prefix("Waiting for ")?
            .split_whitespace()
            .next()?;
        let mut parts = clock.split(':').map(|p| p.parse::<u64>().ok());
        let (Some(Some(h)), Some(Some(m)), Some(Some(s)), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return None;
        };
        let secs = h.saturating_mul(3600).saturating_add(m.saturating_mul(60));
        Duration::from_secs(secs.saturating_add(s))
    } else {
        return None;
    };
    Some(pause.min(PAUSE_MAX))
}

/// Bytes of the plain files in `job_dir` and in `home`, where yt-dlp moves them.
fn bytes_on_disk(job_dir: &Path, home: &Path) -> u64 {
    let plain = |dir: &Path| -> u64 {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return 0;
        };
        entries
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
            .filter_map(|e| e.metadata().ok())
            .map(|m| m.len())
            .sum()
    };
    plain(job_dir) + plain(home)
}

/// Clock behind the stall limit: it restarts only when the download moves on.
struct StallClock {
    /// Start of the current quiet period; in the future during an announced pause.
    since: Instant,
    /// Time of the last disk scan.
    scanned: Instant,
    /// Byte count in the last `KHZ|P` line.
    bytes: u64,
    /// Result of the last disk scan.
    disk: u64,
    retrying: bool,
    /// Last retry or `ERROR:` text since real progress.
    reason: Option<String>,
}

impl StallClock {
    fn new(now: Instant) -> Self {
        Self {
            since: now,
            scanned: now,
            bytes: 0,
            disk: 0,
            retrying: false,
            reason: None,
        }
    }

    /// Records real progress.
    fn moved(&mut self, now: Instant) {
        self.since = now;
        self.retrying = false;
        self.reason = None;
    }

    /// Judges one output line of yt-dlp.
    fn line(&mut self, line: &str, now: Instant) {
        let line = line.trim();
        match parse_line(line) {
            Some(DownloadEvent::Progress { downloaded, .. }) => {
                // Compared with the last line only: the next file starts again at zero.
                if let Some(d) = downloaded {
                    if d > self.bytes {
                        self.moved(now);
                    }
                    self.bytes = d;
                }
            }
            Some(_) => self.moved(now),
            None if line.starts_with("KHZ|S|") => self.moved(now),
            None => {
                if let Some(t) = retry_text(line) {
                    self.reason = Some(t);
                    self.retrying = true;
                } else if let Some(msg) = line.strip_prefix("ERROR:") {
                    self.reason = Some(msg.trim().to_string());
                } else if !line.is_empty()
                    && !line.starts_with("WARNING:")
                    // Retry loops print their ordinary lines again and again.
                    && (!self.retrying || line.starts_with("[wait]"))
                {
                    self.since = now + announced_pause(line).unwrap_or_default();
                }
            }
        }
    }

    /// Takes the result of a disk scan.
    fn disk(&mut self, size: u64, now: Instant) {
        if size > self.disk {
            // A scan runs late and may find bytes written before an announced pause: growth
            // never moves the clock back.
            self.since = self.since.max(now);
            self.retrying = false;
            self.reason = None;
        }
        self.disk = size;
        self.scanned = now;
    }

    fn stalled(&self, limit: Duration, now: Instant) -> bool {
        now.saturating_duration_since(self.since) >= limit
    }
}

/// Longest `Failed` cause, in chars.
const CAUSE_MAX: usize = 300;

/// Cause text of a failed run: last `ERROR:` text, else last other stderr line, else `status`.
fn failure_cause(last_error: Option<&str>, last_stderr: Option<&str>, status: &str) -> String {
    cap_cause(last_error.or(last_stderr).unwrap_or(status))
}

/// Caps `s` at `CAUSE_MAX` chars, marking the cut with `…`.
fn cap_cause(s: &str) -> String {
    if s.chars().count() <= CAUSE_MAX {
        return s.to_string();
    }
    let mut out: String = s.chars().take(CAUSE_MAX - 1).collect();
    out.push('…');
    out
}

/// Lower-case pieces of a failure cause and the sentence that names it; the first match wins.
/// The pieces come from yt-dlp 2026.12.12 and from this module's own texts.
const PLAIN_CAUSES: &[(&[&str], &str)] = &[
    (
        &["no space left on device", "disk quota exceeded"],
        "the disk is full",
    ),
    (
        &["yt-dlp not found", "cannot run yt-dlp"],
        "yt-dlp is missing or cannot be started",
    ),
    (&["ffmpeg not found"], "ffmpeg is missing"),
    (
        &[
            "geo restriction",
            "in your country",
            "in your region",
            "http error 451",
        ],
        "not available in your country",
    ),
    (
        &[
            "sign in to",
            "private video",
            "is private",
            "registered users",
            "--cookies",
            "--username",
            "http error 401",
        ],
        "the page is private or needs a sign-in",
    ),
    (
        &[
            "unsupported url",
            "is not a valid url",
            "invalid url",
            "no suitable extractor",
        ],
        "this address is not supported",
    ),
    // Before the next row: YouTube's rate limit starts with `Video unavailable`.
    (
        &["rate-limited", "try again later"],
        "the site refused, try again later",
    ),
    (
        &[
            "http error 404",
            "http error 410",
            "video unavailable",
            "does not exist",
            "has been removed",
            "this video is not available",
        ],
        "the page or video was not found",
    ),
    (
        &["http error 403", "http error 429"],
        "the site refused, try again later",
    ),
    (
        &[
            "failed to resolve",
            "name or service not known",
            "name resolution",
            "network is unreachable",
            "no route to host",
        ],
        "the site cannot be reached, check the network",
    ),
    (
        &[
            "http error 5",
            "timed out",
            "connection refused",
            "connection reset",
            "no progress from yt-dlp",
        ],
        "the server did not answer",
    ),
    (
        &[
            "yt-dlp exited with",
            "cannot wait for yt-dlp",
            "stopped unexpectedly",
        ],
        "yt-dlp stopped unexpectedly",
    ),
];

/// `raw` without the places where a title or an address stands, which name no cause: the leading
/// `[extractor] id: ` of yt-dlp, quoted absolute paths and words with an `http(s)://` address.
fn without_names(raw: &str) -> String {
    let mut rest = raw;
    if let Some((extractor, after)) = raw.strip_prefix('[').and_then(|r| r.split_once("] ")) {
        // `[Errno 28] …` is not a prefix: no extractor has a space in its name.
        if !extractor.contains(' ') {
            rest = after.split_once(": ").map_or(after, |(_id, cause)| cause);
        }
    }
    let mut unquoted = String::new();
    while let Some(start) = ["'/", "\"/"]
        .iter()
        .filter_map(|open| rest.find(open))
        .min()
    {
        let (before, quoted) = rest.split_at(start);
        let (quote, path) = quoted.split_at(1);
        unquoted.push_str(before);
        // A quote inside the path is escaped or, as in `don't`, followed by a letter. No closing
        // quote: the cause was cut inside the path.
        rest = path
            .match_indices(quote)
            .map(|(i, _)| (&path[..i], &path[i + 1..]))
            .find(|(name, after)| {
                !name.ends_with('\\') && !after.starts_with(char::is_alphanumeric)
            })
            .map_or("", |(_, after)| after);
    }
    unquoted.push_str(rest);
    unquoted
        .split_whitespace()
        .filter(|w| !w.contains("http://") && !w.contains("https://"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// One short sentence, without tool output, for the raw cause of a failed download.
pub(crate) fn plain_cause(raw: &str) -> &'static str {
    let raw = without_names(&raw.to_lowercase());
    PLAIN_CAUSES
        .iter()
        .find(|(pieces, _)| pieces.iter().any(|p| raw.contains(p)))
        .map_or("something went wrong, see Details", |(_, sentence)| {
            sentence
        })
}

fn prefixed(prefix: &str, path: &Path) -> OsString {
    let mut s = OsString::from(prefix);
    s.push(path.as_os_str());
    s
}

/// The yt-dlp argv for `req`; the user's yt-dlp config still applies (no `--ignore-config`).
pub fn build_args(req: &Request, job_dir: &Path) -> Vec<OsString> {
    let mut a: Vec<OsString> = Vec::new();
    a.extend([
        "--newline",
        "--progress",
        "--no-simulate",
        "--no-quiet",
        "--color",
        "never",
        "--no-exec",
        "--progress-template",
        "download:KHZ|P|%(progress.downloaded_bytes)s|%(progress.total_bytes)s|%(progress.total_bytes_estimate)s|%(progress.eta)s|%(progress.speed)s",
        "--progress-template",
        "postprocess:KHZ|S|%(progress.postprocessor)s|%(progress.status)s",
        "--print",
        "before_dl:KHZ|T|%(title)s",
        "--print",
        "after_move:KHZ|F|%(filepath)s",
        "--replace-in-metadata",
        "title",
        "[\\r\\n]+",
        " ",
        "-o",
        "%(title).180B [%(id)s].%(ext)s",
    ].map(OsString::from));
    a.push("-P".into());
    a.push(prefixed("home:", &job_dir.join("home")));
    a.push("-P".into());
    a.push(prefixed("temp:", job_dir));
    let mut tail: Vec<String> = vec![
        if req.playlist {
            "--yes-playlist"
        } else {
            "--no-playlist"
        }
        .into(),
        "--embed-metadata".into(),
        "--embed-thumbnail".into(),
    ];
    if req.keep_video {
        let h = req.max_height;
        tail.extend([
            "-f".into(),
            "bv*+ba/b".into(),
            "-S".into(),
            format!("res:{h},vcodec:h264,acodec:aac"),
            "--merge-output-format".into(),
            "mp4".into(),
        ]);
    } else {
        tail.extend([
            "-f".into(),
            "bestaudio/best".into(),
            "-x".into(),
            // yt-dlp cannot embed a cover into these and would fail; every other codec, and
            // what an `--audio-format` in the user's config made, stays as it is.
            "--recode-video".into(),
            "wav>flac/aiff>flac/aif>flac".into(),
        ]);
    }
    tail.push("--".into());
    a.extend(tail.into_iter().map(OsString::from));
    a.push(OsString::from(&req.url));
    a
}

fn kill_group(pid: u32, sig: libc::c_int) {
    // SAFETY: plain syscall with a negative pid (process group); no memory is touched. The
    // result is ignored: ESRCH means the group is already gone.
    unsafe {
        libc::kill(-(pid as libc::pid_t), sig);
    }
}

/// True once the child has exited, without reaping it (`waitid` with `WNOWAIT`). The unreaped
/// zombie leader keeps its process group id reserved until `child.wait()`.
fn child_exited(pid: u32) -> std::io::Result<bool> {
    loop {
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        // SAFETY: `waitid` writes into `info` we own; `WNOHANG | WNOWAIT` does not reap and
        // returns immediately.
        let r = unsafe {
            libc::waitid(
                libc::P_PID,
                pid as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        };
        if r == 0 {
            // SAFETY: `waitid` succeeded and initialized `info`; `si_pid` reads its pid field.
            return Ok(unsafe { info.si_pid() } != 0);
        }
        let err = std::io::Error::last_os_error();
        if err.kind() != std::io::ErrorKind::Interrupted {
            return Err(err);
        }
    }
}

fn stop_group(child: &mut std::process::Child, pid: u32) {
    kill_group(pid, libc::SIGTERM);
    let deadline = Instant::now() + KILL_AFTER;
    while Instant::now() < deadline {
        if matches!(child_exited(pid), Ok(true)) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    // The leader is still a zombie here, so its pgid stays reserved: SIGKILL also sweeps
    // stragglers (an ffmpeg child) without targeting a reused group id. Then reap the leader.
    kill_group(pid, libc::SIGKILL);
    let _ = child.wait();
}

/// Reads `r` line by line (lossy UTF-8) into `tx`, tagged with its stream, until EOF.
fn pump<R: Read + Send + 'static>(
    r: R,
    tx: crossbeam_channel::Sender<(bool, String)>,
    stderr: bool,
) {
    std::thread::spawn(move || {
        let mut br = BufReader::new(r);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match br.read_until(b'\n', &mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    if tx
                        .send((stderr, String::from_utf8_lossy(&buf).into_owned()))
                        .is_err()
                    {
                        break;
                    }
                }
            }
        }
    });
}

/// Runs `make` until it stops failing with ETXTBSY: a script written a moment ago can still be
/// open for write in another thread's fork.
fn retry_busy<T>(mut make: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    let mut tries = 0;
    loop {
        match make() {
            Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) && tries < 5 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(20));
            }
            other => return other,
        }
    }
}

/// `env` is added to the inherited environment.
fn spawn_child(
    tools: &Tools,
    args: &[OsString],
    env: &[(&str, OsString)],
) -> std::io::Result<std::process::Child> {
    retry_busy(|| {
        Command::new(&tools.ytdlp)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("PYTHONUNBUFFERED", "1")
            .envs(env.iter().map(|(k, v)| (k, v)))
            .process_group(0)
            .spawn()
    })
}

/// Starts the download on a background job. Exactly one terminal event ends it.
pub fn start(
    req: Request,
    tools: Tools,
    temp_root: PathBuf,
    repaint: egui::Context,
) -> Job<DownloadEvent> {
    start_with(req, tools, temp_root, repaint, STALL_LIMIT)
}

fn start_with(
    req: Request,
    tools: Tools,
    temp_root: PathBuf,
    repaint: egui::Context,
    stall: Duration,
) -> Job<DownloadEvent> {
    start_with_timing(
        req,
        tools,
        temp_root,
        repaint,
        RunOpts {
            stall,
            exit_drain: EXIT_DRAIN,
            cutoff_gate: None,
            copy: false,
            copy_gate: None,
            #[cfg(test)]
            skew: Default::default(),
        },
    )
}

/// Test hook run at the exit-drain cutoff, before draining: lets a test queue lines
/// deterministically at the cutoff.
type CutoffGate = Box<dyn FnOnce(&crossbeam_channel::Receiver<(bool, String)>) + Send>;

/// Test hook called with the part file after each copied chunk.
type CopyGate = Box<dyn FnMut(&Path) + Send>;

/// Longest a stopped job waits for lines already in the channel before its terminal event.
const STOP_DRAIN: Duration = Duration::from_millis(100);

struct RunOpts {
    stall: Duration,
    exit_drain: Duration,
    cutoff_gate: Option<CutoffGate>,
    /// Tests: every move goes through the copy path, as to another file system.
    copy: bool,
    copy_gate: Option<CopyGate>,
    /// Tests: seconds added to the clock of the stall limit.
    #[cfg(test)]
    skew: Arc<AtomicU64>,
}

impl RunOpts {
    /// The clock of the stall limit.
    fn now(&self) -> Instant {
        let now = Instant::now();
        #[cfg(test)]
        let now = now + Duration::from_secs(self.skew.load(Ordering::SeqCst));
        now
    }
}

fn start_with_timing(
    req: Request,
    tools: Tools,
    temp_root: PathBuf,
    repaint: egui::Context,
    opts: RunOpts,
) -> Job<DownloadEvent> {
    job::spawn("download", repaint, move |sink, cancel| {
        let n = JOB_COUNTER.fetch_add(1, Ordering::Relaxed);
        let job_dir = temp_root.join(format!("job-{}-{}", std::process::id(), n));
        let mut keep_job_dir = false;
        let ev = run(
            &req,
            &tools,
            &job_dir,
            sink,
            cancel,
            opts,
            &mut keep_job_dir,
        );
        if !keep_job_dir
            && let Err(e) = std::fs::remove_dir_all(&job_dir)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!("remove job dir {}: {e}", job_dir.display());
        }
        sink.send(ev);
    })
}

/// Writes the yt-dlp plugin below `job_dir` and returns the `PYTHONPATH` that makes yt-dlp load it.
/// A variable and not `--plugin-dirs`: a yt-dlp without that option still works, and the plugin
/// folders of the user stay in use.
fn unpack_plugin(job_dir: &Path) -> std::io::Result<OsString> {
    let root = job_dir.join("plugin");
    let package = root.join("yt_dlp_plugins/extractor");
    std::fs::create_dir_all(&package)?;
    for (module, _, source) in PLUGINS {
        std::fs::write(package.join(format!("{module}.py")), source)?;
    }
    let mut path = std::env::var_os("PYTHONPATH").unwrap_or_default();
    if !path.is_empty() {
        path.push(":");
    }
    path.push(root);
    Ok(path)
}

/// The file and target of a delivery that failed without a stop.
struct MoveFailure {
    target: PathBuf,
    error: String,
}

/// A delivered file's folder and stems, so extra files follow its final name.
struct Delivered {
    parent: PathBuf,
    old_stem: OsString,
    new_stem: OsString,
}

/// Moves finished files from yt-dlp's `home` into the download folder.
struct Delivery<'a> {
    dest: PathBuf,
    home: PathBuf,
    cancel: &'a Cancel,
    /// Tests: every move goes through the copy path, as to another file system.
    copy: bool,
    copy_gate: Option<CopyGate>,
    next_copy: u64,
    failure: Option<MoveFailure>,
    delivered: Vec<Delivered>,
    /// Every file this job moved, from the path in `home` to its final path.
    moved: HashMap<PathBuf, PathBuf>,
}

impl Delivery<'_> {
    /// One `KHZ|F|` path; `None` when the path is ignored or the move fails.
    fn file(&mut self, src: &Path) -> Option<PathBuf> {
        let meta = match std::fs::symlink_metadata(src) {
            Ok(m) => m,
            Err(e) => {
                if e.kind() == std::io::ErrorKind::NotFound
                    && crate::paths::is_below(src, &self.home)
                    && let Some(target) = self.moved.get(src)
                {
                    return Some(target.clone());
                }
                tracing::warn!("ignoring reported file {}: {e}", src.display());
                return None;
            }
        };
        if !meta.file_type().is_file()
            || src
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
            || !crate::paths::is_below(src, &self.home)
        {
            tracing::warn!(
                "ignoring reported file {}: not a plain file below {}",
                src.display(),
                self.home.display()
            );
            return None;
        }
        let rel = src.strip_prefix(&self.home).ok()?;
        let wanted = self.dest.join(rel);
        if let Some(parent) = wanted.parent()
            && let Err(e) = std::fs::create_dir_all(parent)
        {
            tracing::warn!("cannot create {}: {e}", parent.display());
            self.fail(&wanted, e.to_string());
            return None;
        }
        let target = match self.choose_target(src, &wanted) {
            Ok(t) => t,
            Err((p, e)) => {
                tracing::warn!("cannot use {}: {e}", p.display());
                self.fail(&p, e.to_string());
                return None;
            }
        };
        let target = match self.move_file(src, &target, Some(&wanted)) {
            Ok(Some(t)) => t,
            Ok(None) => return None,
            Err(e) => {
                tracing::warn!("cannot move {} to {}: {e}", src.display(), target.display());
                self.fail(&target, e.to_string());
                return None;
            }
        };
        self.moved.insert(src.to_path_buf(), target.clone());
        let parent_rel = rel.parent().unwrap_or_else(|| Path::new("")).to_path_buf();
        let old_stem = src.file_stem().unwrap_or_default().to_os_string();
        let new_stem = target.file_stem().unwrap_or_default().to_os_string();
        self.delivered.push(Delivered {
            parent: parent_rel.clone(),
            old_stem: old_stem.clone(),
            new_stem: new_stem.clone(),
        });
        let src_dir = src.parent().unwrap_or_else(|| Path::new(""));
        let dest_dir = self.dest.join(&parent_rel);
        self.move_extras(src_dir, &dest_dir, &old_stem, &new_stem);
        Some(target)
    }

    /// Moves regular files beside a delivered file named `<old stem>.*` under the delivered stem.
    /// A taken name is skipped.
    fn move_extras(&mut self, src_dir: &Path, dest_dir: &Path, old_stem: &OsStr, new_stem: &OsStr) {
        let Ok(entries) = std::fs::read_dir(src_dir) else {
            return;
        };
        let mut names: Vec<OsString> = entries.flatten().map(|e| e.file_name()).collect();
        names.sort();
        for name in names {
            let Some(suffix) = extra_suffix(old_stem, &name) else {
                continue;
            };
            let src = src_dir.join(&name);
            let Ok(meta) = std::fs::symlink_metadata(&src) else {
                continue;
            };
            if !meta.file_type().is_file() {
                continue;
            }
            let mut target_name = new_stem.to_os_string();
            target_name.push(".");
            target_name.push(&suffix);
            let target = dest_dir.join(target_name);
            if std::fs::symlink_metadata(&target).is_ok() {
                tracing::debug!("keeping existing {}: extra file skipped", target.display());
                continue;
            }
            match self.move_file(&src, &target, None) {
                Ok(Some(actual)) => {
                    self.moved.insert(src, actual);
                }
                Ok(None) => {
                    tracing::debug!("keeping existing {}: extra file skipped", target.display());
                }
                Err(e) => {
                    tracing::warn!("cannot move {} to {}: {e}", src.display(), target.display());
                    self.fail(&target, e.to_string());
                    return;
                }
            }
        }
    }

    /// Moves what is left in `home` after yt-dlp ended by itself. A taken name is skipped.
    fn rest(&mut self) {
        let mut entries: Vec<PathBuf> = WalkDir::new(&self.home)
            .min_depth(1)
            .into_iter()
            .filter_map(Result::ok)
            .filter(|e| e.file_type().is_file())
            .map(|e| e.into_path())
            .collect();
        entries.sort();
        for src in entries {
            if self.cancel.is_set() {
                return;
            }
            let Ok(rel) = src.strip_prefix(&self.home) else {
                continue;
            };
            let parent = rel.parent().unwrap_or_else(|| Path::new(""));
            let name = rel.file_name().unwrap_or_default();
            let mut target_name = name.to_os_string();
            for d in &self.delivered {
                if d.parent.as_path() != parent {
                    continue;
                }
                if let Some(suffix) = extra_suffix(&d.old_stem, name) {
                    target_name = d.new_stem.clone();
                    target_name.push(".");
                    target_name.push(&suffix);
                    break;
                }
            }
            let target = self.dest.join(parent).join(&target_name);
            if std::fs::symlink_metadata(&target).is_ok() {
                tracing::debug!("keeping existing {}: leftover skipped", target.display());
                continue;
            }
            if let Some(p) = target.parent()
                && let Err(e) = std::fs::create_dir_all(p)
            {
                tracing::warn!("cannot create {}: {e}", p.display());
                self.fail(&target, e.to_string());
                return;
            }
            match self.move_file(&src, &target, None) {
                Ok(Some(_)) => {}
                Ok(None) => {
                    tracing::debug!("keeping existing {}: leftover skipped", target.display());
                }
                Err(e) => {
                    tracing::warn!("cannot move {} to {}: {e}", src.display(), target.display());
                    self.fail(&target, e.to_string());
                    return;
                }
            }
        }
    }

    /// Records a delivery error; an error while stopping is a stop, not a failure.
    fn fail(&mut self, target: &Path, error: impl Into<String>) {
        if self.cancel.is_set() {
            return;
        }
        if self.failure.is_none() {
            self.failure = Some(MoveFailure {
                target: target.to_path_buf(),
                error: error.into(),
            });
        }
    }

    fn take_failure(&mut self) -> Option<MoveFailure> {
        self.failure.take()
    }

    fn move_file(
        &mut self,
        src: &Path,
        target: &Path,
        wanted: Option<&Path>,
    ) -> std::io::Result<Option<PathBuf>> {
        if self.copy {
            return self.copy_into(src, target, wanted);
        }
        match std::fs::rename(src, target) {
            Err(e) if e.kind() == std::io::ErrorKind::CrossesDevices => {
                self.copy_into(src, target, wanted)
            }
            other => other.map(|()| Some(target.to_path_buf())),
        }
    }

    /// Copies `src` to `target` through `<target folder>/.khz-player-<pid>-<n>/file.part`.
    /// The copy folder is the job's only after `create_dir` returned `Ok`. For a main file
    /// `wanted` is the name asked for; an extra or leftover copy is skipped when its name is
    /// taken by the time the copy ends.
    fn copy_into(
        &mut self,
        src: &Path,
        target: &Path,
        wanted: Option<&Path>,
    ) -> std::io::Result<Option<PathBuf>> {
        let parent = target.parent().unwrap_or_else(|| Path::new(""));
        let folder = loop {
            let n = self.next_copy;
            let candidate = parent.join(format!(".khz-player-{}-{n}", std::process::id()));
            self.next_copy = n + 1;
            match std::fs::create_dir(&candidate) {
                Ok(()) => break candidate,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        };
        let part = folder.join("file.part");
        let result = self.copy_part(src, target, &part, wanted);
        if !matches!(result, Ok(Some(_))) {
            let _ = std::fs::remove_file(&part);
        }
        if let Err(e) = std::fs::remove_dir(&folder) {
            tracing::warn!("cannot remove copy folder {}: {e}", folder.display());
        }
        result
    }

    fn copy_part(
        &mut self,
        src: &Path,
        target: &Path,
        part: &Path,
        wanted: Option<&Path>,
    ) -> std::io::Result<Option<PathBuf>> {
        let mut input = std::fs::File::open(src)?;
        let mut output = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(part)?;
        let mut buf = vec![0u8; 1 << 20];
        loop {
            if self.cancel.is_set() {
                return Err(std::io::Error::other("stopped"));
            }
            let n = input.read(&mut buf)?;
            if n == 0 {
                break;
            }
            output.write_all(&buf[..n])?;
            if let Some(gate) = &mut self.copy_gate {
                gate(part);
            }
        }
        output.sync_all()?;
        if self.cancel.is_set() {
            return Err(std::io::Error::other("stopped"));
        }
        let target = match wanted {
            Some(wanted) => match self.choose_target(src, wanted) {
                Ok(t) => t,
                Err((p, e)) => {
                    tracing::warn!("cannot use {}: {e}", p.display());
                    return Err(e);
                }
            },
            None => {
                if std::fs::symlink_metadata(target).is_ok() {
                    tracing::debug!("keeping existing {}: copy skipped", target.display());
                    return Ok(None);
                }
                target.to_path_buf()
            }
        };
        std::fs::rename(part, &target)?;
        if let Err(e) = std::fs::remove_file(src) {
            tracing::warn!("cannot remove {}: {e}", src.display());
        }
        Ok(Some(target))
    }

    /// The existing target is replaced only for a regular file of the same source; otherwise the
    /// new file gets the first free name.
    fn choose_target(
        &self,
        src: &Path,
        target: &Path,
    ) -> Result<PathBuf, (PathBuf, std::io::Error)> {
        match std::fs::symlink_metadata(target) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(target.to_path_buf()),
            Err(e) => Err((target.to_path_buf(), e)),
            Ok(meta) => {
                if meta.file_type().is_file()
                    && let (Some(old), Some(new)) =
                        (tags::source_url(target), tags::source_url(src))
                    && old == new
                {
                    return Ok(target.to_path_buf());
                }
                Ok(free_name(target, src))
            }
        }
    }
}

/// The bytes after `<stem>.` in `name`, when `name` is an extra file of `stem`.
fn extra_suffix(stem: &OsStr, name: &OsStr) -> Option<OsString> {
    let rest = name.as_bytes().strip_prefix(stem.as_bytes())?;
    let suffix = rest.strip_prefix(b".")?;
    Some(OsStr::from_bytes(suffix).to_os_string())
}

/// Renames `home` to a new `kept-<pid>-<n>` under `temp_root`, so a failed file stays in the cache.
/// Sets `*keep_job_dir` when `home` could not be moved out of the job folder.
fn keep_home(
    temp_root: &Path,
    home: &Path,
    failure: MoveFailure,
    keep_job_dir: &mut bool,
) -> DownloadEvent {
    let mut n = 0u64;
    loop {
        let kept = temp_root.join(format!("kept-{}-{n}", std::process::id()));
        match std::fs::symlink_metadata(&kept) {
            Ok(_) => {
                n += 1;
                continue;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                tracing::warn!("cannot keep {} in {}: {e}", home.display(), kept.display());
                *keep_job_dir = true;
                return DownloadEvent::Failed(format!(
                    "the file is in '{}' until the next start of the player: cannot move it to '{}': {}",
                    home.display(),
                    failure.target.display(),
                    failure.error
                ));
            }
        }
        match std::fs::rename(home, &kept) {
            Ok(()) => {
                return DownloadEvent::Failed(format!(
                    "the file is kept in '{}': cannot move it to '{}': {}",
                    kept.display(),
                    failure.target.display(),
                    failure.error
                ));
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => n += 1,
            Err(e) => {
                tracing::warn!("cannot keep {} in {}: {e}", home.display(), kept.display());
                *keep_job_dir = true;
                return DownloadEvent::Failed(format!(
                    "the file is in '{}' until the next start of the player: cannot move it to '{}': {}",
                    home.display(),
                    failure.target.display(),
                    failure.error
                ));
            }
        }
    }
}

/// First free name of `<stem> (2).<ext>`, `<stem> (3).<ext>`, ..., or a regular file of the same
/// source already there, which is the target to replace.
fn free_name(target: &Path, src: &Path) -> PathBuf {
    let parent = target.parent().unwrap_or_else(|| Path::new(""));
    let stem = target.file_stem().unwrap_or_default();
    let ext = target.extension();
    let mut n = 2u64;
    loop {
        let mut name = OsString::from(stem);
        name.push(format!(" ({n})"));
        if let Some(e) = ext {
            name.push(".");
            name.push(e);
        }
        let candidate = parent.join(name);
        match std::fs::symlink_metadata(&candidate) {
            Err(_) => return candidate,
            Ok(meta) => {
                let same = meta.file_type().is_file()
                    && matches!(
                        (tags::source_url(&candidate), tags::source_url(src)),
                        (Some(old), Some(new)) if old == new
                    );
                if same {
                    return candidate;
                }
            }
        }
        n += 1;
    }
}

/// Name for the user of the plugin module whose import failed on this yt-dlp stderr line.
fn broken_plugin_name(line: &str) -> Option<&'static str> {
    let module = line
        .strip_prefix("Error while importing module 'yt_dlp_plugins.extractor.")?
        .strip_suffix('\'')?;
    PLUGINS
        .iter()
        .find(|(m, _, _)| *m == module)
        .map(|(_, name, _)| *name)
}

#[allow(clippy::too_many_arguments)]
fn handle_line(
    from_stderr: bool,
    raw: String,
    sink: &Sink<DownloadEvent>,
    delivery: &mut Delivery,
    files: &mut Vec<PathBuf>,
    last_error: &mut Option<String>,
    last_stderr: &mut Option<String>,
    broken_plugin: &mut Option<&'static str>,
) -> bool {
    let line = raw.trim_end_matches(['\r', '\n']);
    let trimmed = line.trim();
    if from_stderr && !trimmed.is_empty() && !trimmed.starts_with("KHZ|") {
        *last_stderr = Some(trimmed.to_string());
        if let Some(name) = broken_plugin_name(trimmed) {
            tracing::warn!("the yt-dlp plugin for {name} did not load");
            *broken_plugin = Some(name);
        }
    }
    if let Some(ev) = parse_line(line) {
        match ev {
            DownloadEvent::File { path: src, .. } => {
                let Some(path) = delivery.file(&src) else {
                    return false;
                };
                files.push(path.clone());
                let track = Some(tags::read(&path));
                sink.send(DownloadEvent::File { path, track });
                true
            }
            other => {
                sink.send(other);
                false
            }
        }
    } else if let Some(t) = retry_text(line) {
        sink.send(DownloadEvent::Retrying(t));
        false
    } else if let Some(msg) = trimmed.strip_prefix("ERROR:") {
        *last_error = Some(msg.trim().to_string());
        false
    } else {
        tracing::debug!("yt-dlp: {line}");
        false
    }
}

/// Reads lines left in the channel after a stop, for at most `STOP_DRAIN`.
fn drain_stop(
    rx: &crossbeam_channel::Receiver<(bool, String)>,
    sink: &Sink<DownloadEvent>,
    delivery: &mut Delivery,
    files: &mut Vec<PathBuf>,
    last_error: &mut Option<String>,
    last_stderr: &mut Option<String>,
    broken_plugin: &mut Option<&'static str>,
) {
    let deadline = Instant::now() + STOP_DRAIN;
    while Instant::now() < deadline {
        match rx.recv_deadline(deadline) {
            Ok((from_stderr, raw)) => {
                handle_line(
                    from_stderr,
                    raw,
                    sink,
                    delivery,
                    files,
                    last_error,
                    last_stderr,
                    broken_plugin,
                );
            }
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => break,
        }
    }
}

/// The job body; returns the terminal event. The caller removes `job_dir` unless
/// `*keep_job_dir` is set, which happens when `home` could not be moved out of it.
fn run(
    req: &Request,
    tools: &Tools,
    job_dir: &Path,
    sink: &Sink<DownloadEvent>,
    cancel: &Cancel,
    mut opts: RunOpts,
    keep_job_dir: &mut bool,
) -> DownloadEvent {
    let temp_root = job_dir.parent().unwrap_or_else(|| Path::new(""));
    let home = job_dir.join("home");
    if job_dir.as_os_str().as_bytes().contains(&b'$') {
        return DownloadEvent::Failed(format!(
            "cannot use the cache folder {}: yt-dlp would read the $ in its name as a variable",
            job_dir.display()
        ));
    }
    if let Err(e) = std::fs::create_dir_all(job_dir) {
        return DownloadEvent::Failed(format!("cannot create {}: {e}", job_dir.display()));
    }
    if let Err(e) = std::fs::create_dir_all(&home) {
        return DownloadEvent::Failed(format!("cannot create {}: {e}", home.display()));
    }
    if let Err(e) = std::fs::create_dir_all(&req.dest) {
        return DownloadEvent::Failed(format!("cannot create {}: {e}", req.dest.display()));
    }
    // Variables and not `--proxy`: a proxy in the user's yt-dlp config wins over them.
    let mut env: Vec<(&str, OsString)> = crate::proxy::child_env()
        .into_iter()
        .map(|(k, v)| (k, v.into()))
        .collect();
    match unpack_plugin(job_dir) {
        Ok(path) => env.push(("PYTHONPATH", path)),
        Err(e) => tracing::warn!("cannot unpack the yt-dlp plugin: {e}"),
    }
    let mut child = match spawn_child(tools, &build_args(req, job_dir), &env) {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return DownloadEvent::Failed(format!("yt-dlp not found: {}", tools.ytdlp.display()));
        }
        Err(e) => return DownloadEvent::Failed(format!("cannot run yt-dlp: {e}")),
    };
    let pid = child.id();
    let (tx, rx) = crossbeam_channel::unbounded::<(bool, String)>();
    if let Some(o) = child.stdout.take() {
        pump(o, tx.clone(), false);
    }
    if let Some(e) = child.stderr.take() {
        pump(e, tx.clone(), true);
    }
    drop(tx);

    let mut delivery = Delivery {
        dest: req.dest.clone(),
        home: home.clone(),
        cancel,
        copy: opts.copy,
        copy_gate: opts.copy_gate.take(),
        next_copy: 0,
        failure: None,
        delivered: Vec::new(),
        moved: HashMap::new(),
    };
    let mut files: Vec<PathBuf> = Vec::new();
    let mut last_error: Option<String> = None;
    let mut last_stderr: Option<String> = None;
    let mut broken_plugin: Option<&'static str> = None;
    let mut clock = StallClock::new(opts.now());
    let mut open = true;
    let mut exited: Option<Instant> = None;
    loop {
        if cancel.is_set() {
            stop_group(&mut child, pid);
            drain_stop(
                &rx,
                sink,
                &mut delivery,
                &mut files,
                &mut last_error,
                &mut last_stderr,
                &mut broken_plugin,
            );
            return DownloadEvent::Cancelled;
        }
        if exited.is_none() {
            match child_exited(pid) {
                Ok(true) => exited = Some(Instant::now() + opts.exit_drain),
                Ok(false) => {}
                Err(e) => {
                    stop_group(&mut child, pid);
                    drain_stop(
                        &rx,
                        sink,
                        &mut delivery,
                        &mut files,
                        &mut last_error,
                        &mut last_stderr,
                        &mut broken_plugin,
                    );
                    if let Some(failure) = delivery.take_failure() {
                        return keep_home(temp_root, &home, failure, keep_job_dir);
                    }
                    return DownloadEvent::Failed(format!("cannot wait for yt-dlp: {e}"));
                }
            }
        }
        if let Some(deadline) = exited {
            if !open || Instant::now() >= deadline {
                if let Some(gate) = opts.cutoff_gate.take() {
                    gate(&rx);
                }
                break;
            }
        } else {
            let now = opts.now();
            if now.duration_since(clock.scanned) >= opts.stall / 10 {
                clock.disk(bytes_on_disk(job_dir, &home), now);
            }
            if clock.stalled(opts.stall, now) {
                stop_group(&mut child, pid);
                drain_stop(
                    &rx,
                    sink,
                    &mut delivery,
                    &mut files,
                    &mut last_error,
                    &mut last_stderr,
                    &mut broken_plugin,
                );
                if let Some(failure) = delivery.take_failure() {
                    return keep_home(temp_root, &home, failure, keep_job_dir);
                }
                let mut text = format!("no progress from yt-dlp for {:?}", opts.stall);
                if let Some(reason) = &clock.reason {
                    text = format!("{text}: {reason}");
                }
                return DownloadEvent::Failed(cap_cause(&text));
            }
        }
        if open {
            match rx.recv_timeout(TICK) {
                Ok((from_stderr, raw)) => {
                    clock.line(&raw, opts.now());
                    let delivered = handle_line(
                        from_stderr,
                        raw,
                        sink,
                        &mut delivery,
                        &mut files,
                        &mut last_error,
                        &mut last_stderr,
                        &mut broken_plugin,
                    );
                    if delivered {
                        clock.moved(opts.now());
                    }
                    if let Some(failure) = delivery.take_failure() {
                        stop_group(&mut child, pid);
                        return keep_home(temp_root, &home, failure, keep_job_dir);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => open = false,
            }
        } else {
            std::thread::sleep(TICK);
        }
    }
    // The leader was never reaped (waitid with WNOWAIT), so it is still a zombie and its pgid is
    // reserved: SIGKILL sweeps the group safely, then reaping the leader yields the exit status.
    // Kill before draining so no surviving descendant can keep writing and extend the drain;
    // once every writer is dead the reader threads hit EOF. The drain is also bounded to the
    // lines already queued at the cutoff, so even an escaped writer cannot extend it.
    let pending = rx.len();
    kill_group(pid, libc::SIGKILL);
    for _ in 0..pending {
        match rx.try_recv() {
            Ok((from_stderr, raw)) => {
                handle_line(
                    from_stderr,
                    raw,
                    sink,
                    &mut delivery,
                    &mut files,
                    &mut last_error,
                    &mut last_stderr,
                    &mut broken_plugin,
                );
            }
            Err(_) => break,
        }
    }
    if let Some(failure) = delivery.take_failure() {
        let _ = child.wait();
        return keep_home(temp_root, &home, failure, keep_job_dir);
    }
    let st = match child.wait() {
        Ok(st) => st,
        Err(e) => return DownloadEvent::Failed(format!("cannot wait for yt-dlp: {e}")),
    };
    delivery.rest();
    if let Some(failure) = delivery.take_failure() {
        return keep_home(temp_root, &home, failure, keep_job_dir);
    }
    if cancel.is_set() {
        return DownloadEvent::Cancelled;
    }
    if st.success() {
        DownloadEvent::Done { files }
    } else {
        let cause = failure_cause(
            last_error.as_deref(),
            last_stderr.as_deref(),
            &format!("yt-dlp exited with {st}"),
        );
        match broken_plugin {
            Some(name) => DownloadEvent::Failed(format!(
                "{cause} (the yt-dlp plugin for {name} did not load)"
            )),
            None => DownloadEvent::Failed(cause),
        }
    }
}

/// Fails when the process named in `pid_file` outlives a short wait, and kills it then.
#[cfg(test)]
pub(crate) fn assert_dies(pid_file: &Path) {
    let pid: libc::pid_t = std::fs::read_to_string(pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    // A zombie that waits for its new parent to reap it is dead already.
    while std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| !s.contains(") Z ")) {
        if Instant::now() >= deadline {
            // SAFETY: plain syscall; no memory is touched.
            unsafe { libc::kill(pid, libc::SIGKILL) };
            panic!("process {pid} of {pid_file:?} is still alive");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::job::Poll;
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;

    fn tdir(name: &str) -> PathBuf {
        crate::config::test_dir(&format!("dl-{name}"))
    }

    fn fake(dir: &Path, name: &str, body: &str) -> PathBuf {
        let p = dir.join(name);
        let mut f = std::fs::File::create(&p).unwrap();
        write!(f, "#!/bin/sh\n{body}\n").unwrap();
        drop(f);
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    const FIND: &str = r#"for a in "$@"; do case "$a" in home:*) H="${a#home:}";; temp:*) T="${a#temp:}";; esac; done"#;

    fn req(dest: &Path) -> Request {
        Request {
            url: "https://example.com/v".into(),
            dest: dest.to_path_buf(),
            keep_video: false,
            playlist: false,
            max_height: 1080,
        }
    }

    fn tools(ytdlp: PathBuf) -> Tools {
        Tools {
            ytdlp,
            ffmpeg: PathBuf::from("ffmpeg"),
        }
    }

    /// Longest wait for an event of a test: only a hang reaches it.
    const WAIT: Duration = Duration::from_secs(30);

    fn await_path(path: &Path) {
        let t0 = Instant::now();
        while !path.exists() {
            assert!(t0.elapsed() < WAIT, "no file {}", path.display());
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Waits for the whole line of a pid file.
    fn await_pid(path: &Path) {
        let t0 = Instant::now();
        while !std::fs::read_to_string(path).is_ok_and(|s| s.ends_with('\n')) {
            assert!(t0.elapsed() < WAIT, "the tool wrote no pid");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The shell function `hold N`: the fake goes on only when the test has made `go-N`.
    fn hold(base: &Path) -> String {
        format!(
            r#"hold() {{ while [ ! -e "{}/go-$1" ]; do sleep 0.01; done; }}"#,
            base.display()
        )
    }

    fn is_progress(e: &DownloadEvent) -> bool {
        matches!(e, DownloadEvent::Progress { .. })
    }

    fn is_title(e: &DownloadEvent) -> bool {
        matches!(e, DownloadEvent::Title(_))
    }

    fn is_retrying(e: &DownloadEvent) -> bool {
        matches!(e, DownloadEvent::Retrying(_))
    }

    /// A job with the real stall limit, whose clock the test moves between two events.
    struct StallJob {
        job: Job<DownloadEvent>,
        skew: Arc<AtomicU64>,
        base: PathBuf,
        evs: Vec<DownloadEvent>,
    }

    impl StallJob {
        /// A job for the fake `body` under `base`.
        fn start(base: &Path, body: &str) -> Self {
            let skew = Arc::new(AtomicU64::new(0));
            let script = fake(base, "yt-dlp", body);
            let job = start_with_timing(
                req(&base.join("dest")),
                tools(script),
                base.join("root"),
                egui::Context::default(),
                RunOpts {
                    stall: STALL_LIMIT,
                    // Ends with the last writer; no pause after the exit loses a line.
                    exit_drain: WAIT,
                    cutoff_gate: None,
                    copy: false,
                    copy_gate: None,
                    skew: skew.clone(),
                },
            );
            Self {
                job,
                skew,
                base: base.to_path_buf(),
                evs: Vec::new(),
            }
        }

        /// Moves the clock by `tenths` tenths of the stall limit.
        fn pass(&self, tenths: u32) {
            let passed = STALL_LIMIT * tenths / 10;
            self.skew.fetch_add(passed.as_secs(), Ordering::SeqCst);
        }

        fn go(&self, n: usize) {
            std::fs::write(self.base.join(format!("go-{n}")), b"").unwrap();
        }

        fn poll(&mut self) {
            for p in self.job.poll() {
                match p {
                    Poll::Event(e) => self.evs.push(e),
                    Poll::Lost => panic!("job lost"),
                }
            }
        }

        fn count(&self, want: fn(&DownloadEvent) -> bool) -> usize {
            self.evs.iter().filter(|e| want(e)).count()
        }

        /// Waits for the `n`th event that `want` accepts.
        fn until(&mut self, n: usize, want: fn(&DownloadEvent) -> bool) {
            let t0 = Instant::now();
            loop {
                self.poll();
                if self.count(want) >= n {
                    return;
                }
                assert!(
                    !self.job.is_finished() && t0.elapsed() < WAIT,
                    "no event {n}: {:?}",
                    self.evs
                );
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        /// Waits for `more` events of lines that the job read after this call: those sent
        /// before it are taken first.
        fn until_more(&mut self, more: usize, want: fn(&DownloadEvent) -> bool) {
            self.poll();
            self.until(self.count(want) + more, want);
        }

        /// All events, up to the end of the job.
        fn finish(mut self) -> Vec<DownloadEvent> {
            self.evs.extend(drain(&mut self.job));
            std::mem::take(&mut self.evs)
        }
    }

    impl Drop for StallJob {
        /// A test that fails in the middle leaves no fake behind.
        fn drop(&mut self) {
            self.job.cancel();
            self.job.wait_finished(WAIT);
        }
    }

    fn drain(job: &mut Job<DownloadEvent>) -> Vec<DownloadEvent> {
        let start = Instant::now();
        let mut out = Vec::new();
        while !job.is_finished() {
            assert!(start.elapsed() < WAIT, "job did not finish");
            for p in job.poll() {
                match p {
                    Poll::Event(e) => out.push(e),
                    Poll::Lost => panic!("job lost"),
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        out
    }

    fn run_fake(name: &str, body: &str) -> (Vec<DownloadEvent>, PathBuf, PathBuf) {
        let base = tdir(name);
        let script = fake(&base, "yt-dlp", body);
        let root = base.join("root");
        let dest = base.join("dest");
        let mut job = start(
            req(&dest),
            tools(script),
            root.clone(),
            egui::Context::default(),
        );
        (drain(&mut job), base, root)
    }

    fn gone(pid: i32) -> bool {
        let deadline = Instant::now() + WAIT;
        while Instant::now() < deadline {
            match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
                Err(_) => return true,
                Ok(s) if s.rsplit(") ").next().is_some_and(|r| r.starts_with('Z')) => return true,
                Ok(_) => std::thread::sleep(Duration::from_millis(20)),
            }
        }
        // SAFETY: plain syscall; no memory is touched.
        unsafe { libc::kill(pid, libc::SIGKILL) };
        false
    }

    #[test]
    fn validate_url_accepts_and_trims() {
        assert_eq!(
            validate_url("  https://a.b/c?d=1 \n").unwrap(),
            "https://a.b/c?d=1"
        );
        assert_eq!(validate_url("HTTP://a.b").unwrap(), "HTTP://a.b");
    }

    #[test]
    fn validate_url_rejects() {
        assert_eq!(validate_url("  ").unwrap_err(), "empty URL");
        assert_eq!(
            validate_url("https://a\nhttps://b").unwrap_err(),
            "URL must be one line"
        );
        assert_eq!(
            validate_url("https://a b").unwrap_err(),
            "URL must be one line"
        );
        let scheme = "URL must start with http:// or https://";
        assert_eq!(validate_url("-o /x").unwrap_err(), "URL must be one line");
        assert_eq!(validate_url("--version").unwrap_err(), scheme);
        assert_eq!(validate_url("ftp://a").unwrap_err(), scheme);
        assert_eq!(validate_url("https://").unwrap_err(), scheme);
    }

    /// True when `evs` holds the `File` event of `p` with its tags read.
    fn has_file(evs: &[DownloadEvent], p: &Path) -> bool {
        evs.iter().any(|e| {
            matches!(e, DownloadEvent::File { path, track: Some(t) } if path == p && t.path == p)
        })
    }

    #[test]
    fn parse_line_title_and_file() {
        assert_eq!(
            parse_line("KHZ|T|Me at the zoo"),
            Some(DownloadEvent::Title("Me at the zoo".into()))
        );
        assert_eq!(
            parse_line("KHZ|T|a|b|c\r\n"),
            Some(DownloadEvent::Title("a|b|c".into()))
        );
        assert_eq!(
            parse_line("KHZ|F|/tmp/khz-dl-run/a/home/Me at the zoo [jNQXAC9IVRw].opus"),
            Some(DownloadEvent::File {
                path: PathBuf::from("/tmp/khz-dl-run/a/home/Me at the zoo [jNQXAC9IVRw].opus"),
                track: None,
            })
        );
    }

    fn progress(
        percent: Option<f32>,
        downloaded: Option<u64>,
        total: Option<u64>,
        speed: Option<f64>,
        eta_secs: Option<u64>,
    ) -> Option<DownloadEvent> {
        Some(DownloadEvent::Progress {
            percent,
            downloaded,
            total,
            speed,
            eta_secs,
        })
    }

    #[test]
    fn parse_line_progress() {
        assert_eq!(
            parse_line("KHZ|P|1024|252182|NA|NA"),
            progress(
                Some(1024.0 / 252182.0 * 100.0),
                Some(1024),
                Some(252182),
                None,
                None
            )
        );
        assert_eq!(
            parse_line("KHZ|P|3072|252182|NA|0"),
            progress(
                Some(3072.0 / 252182.0 * 100.0),
                Some(3072),
                Some(252182),
                None,
                Some(0)
            )
        );
        assert_eq!(
            parse_line("KHZ|P|3072|252182|NA|0|51234.5"),
            progress(
                Some(3072.0 / 252182.0 * 100.0),
                Some(3072),
                Some(252182),
                Some(51234.5),
                Some(0)
            )
        );
        assert_eq!(
            parse_line("KHZ|P|50|NA|100|3.4|NA"),
            progress(Some(50.0), Some(50), Some(100), None, Some(3))
        );
        assert_eq!(
            parse_line("KHZ|P|50|NA|NA|3"),
            progress(None, Some(50), None, None, Some(3))
        );
        assert_eq!(
            parse_line("KHZ|P|NA|NA|NA|NA|NA"),
            progress(None, None, None, None, None)
        );
        assert_eq!(
            parse_line("KHZ|P|NA|NA|NA|3|-1"),
            progress(None, None, None, None, Some(3))
        );
        assert_eq!(
            parse_line("KHZ|P|150|100|NA|None"),
            progress(Some(100.0), Some(150), Some(100), None, None)
        );
        assert_eq!(
            parse_line("KHZ|P|5|0|NA|"),
            progress(None, Some(5), None, None, None)
        );
        assert_eq!(parse_line("KHZ|P|1|2|3"), None);
        assert_eq!(parse_line("KHZ|P|1|2|3|4|5|6"), None);
    }

    #[test]
    fn retry_text_rules() {
        assert_eq!(
            retry_text(
                "WARNING: [youtube] jNQXAC9IVRw: Read timed out. (read timeout=20.0). Retrying (1/3)..."
            )
            .as_deref(),
            Some("[youtube] jNQXAC9IVRw: Read timed out. (read timeout=20.0). Retrying (1/3)...")
        );
        let got = "[download] Got error: HTTP Error 503. Retrying fragment 2 (1/10)...";
        assert_eq!(retry_text(got).as_deref(), Some(got));
        for line in [
            "WARNING: Replacing existing file x.opus",
            "WARNING: [youtube] TypeError: a.addOnDisposeCallback is not a function",
            "KHZ|T|Retrying",
            "ERROR: Retrying failed",
        ] {
            assert_eq!(retry_text(line), None, "{line}");
        }
    }

    #[test]
    fn announced_pause_rules() {
        let secs = |s: f64| Some(Duration::from_secs_f64(s));
        for (line, want) in [
            ("[download] Sleeping 12.50 seconds ...", secs(12.5)),
            ("[youtube] Sleeping 0.75 seconds ...", secs(0.75)),
            (
                "[wait] Waiting for 01:00:05 - Press Ctrl+C to try now",
                secs(3605.0),
            ),
            ("[download] Sleeping 1e18 seconds ...", Some(PAUSE_MAX)),
            ("[wait] Waiting for 999999:00:00 - x", Some(PAUSE_MAX)),
            ("Sleeping 5.00 seconds ...", None),
            (
                "[download] Destination: /m/Sleeping 36000 seconds.webm",
                None,
            ),
            ("[download] Sleeping nan seconds ...", None),
            ("[download] Sleeping -1 seconds ...", None),
            ("[download] Sleeping 1e300 seconds ...", None),
            ("[download] Waiting for 01:00:05 - x", None),
        ] {
            assert_eq!(announced_pause(line), want, "{line}");
        }
    }

    #[test]
    fn stall_clock_rules() {
        const LIMIT: Duration = Duration::from_secs(300);
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let p = |n: u64| format!("KHZ|P|{n}|100|NA|3|1000\n");
        let retry = "[download] Got error: Read timed out. Retrying (1/10)...";
        let ordinary = "[download] Destination: x";
        // Seconds after `t0` from which the limit runs, once `lines` arrived at their times.
        let since = |lines: &[(u64, &str)]| {
            let mut c = StallClock::new(t0);
            for &(s, l) in lines {
                c.line(l, at(s));
            }
            (c.since.duration_since(t0).as_secs(), c)
        };

        // Bytes: more restarts, equal does not, a missing count changes nothing.
        assert_eq!(since(&[(1, &p(50))]).0, 1);
        assert_eq!(since(&[(1, &p(50)), (2, &p(50))]).0, 1);
        let na = "KHZ|P|NA|100|NA|3|1000";
        assert_eq!(since(&[(1, &p(50)), (2, na), (3, &p(50))]).0, 1);
        // A smaller file that follows counts from its second line.
        assert_eq!(since(&[(1, &p(90)), (2, &p(10))]).0, 1);
        assert_eq!(since(&[(1, &p(90)), (2, &p(10)), (3, &p(20))]).0, 3);

        // Stage, finished stage, title and file restart.
        for l in [
            "KHZ|S|Merger|started",
            "KHZ|S|Merger|finished",
            "KHZ|T|x",
            "KHZ|F|/d/a.opus",
        ] {
            let (s, c) = since(&[(1, retry), (2, l)]);
            assert_eq!((s, c.retrying, c.reason), (2, false, None));
        }

        // Retry and error lines do not restart, and give the reason.
        let (s, c) = since(&[(1, retry)]);
        assert_eq!((s, c.retrying, c.reason.as_deref()), (0, true, Some(retry)));
        let (s, c) = since(&[(1, "ERROR:  [x] boom \n")]);
        assert_eq!(
            (s, c.retrying, c.reason.as_deref()),
            (0, false, Some("[x] boom"))
        );
        assert!(since(&[(1, retry), (2, "ERROR: x")]).1.retrying);

        // Empty and warning lines do nothing.
        for l in ["", "  \n", "WARNING: [youtube] x: slow"] {
            let (s, c) = since(&[(1, l)]);
            assert_eq!((s, c.reason), (0, None), "{l:?}");
        }

        // Ordinary lines restart only while yt-dlp is not retrying.
        assert_eq!(since(&[(1, ordinary)]).0, 1);
        assert_eq!(since(&[(1, retry), (2, ordinary)]).0, 0);
        assert_eq!(since(&[(1, retry), (2, &p(1)), (3, ordinary)]).0, 3);
        assert_eq!(since(&[(1, retry), (2, "[x] Sleeping 9 seconds")]).0, 0);
        // A `[wait]` line counts even while retrying.
        let wait = "[wait] Waiting for 00:01:00 - Press Ctrl+C to try now";
        assert_eq!(since(&[(1, retry), (2, wait)]).0, 62);

        // A pause longer than the limit survives it, then gets the full limit.
        let (s, c) = since(&[(1, "[youtube] Sleeping 400.00 seconds ...")]);
        assert_eq!(s, 401);
        assert!(!c.stalled(LIMIT, at(302)));
        assert!(!c.stalled(LIMIT, at(700)));
        assert!(c.stalled(LIMIT, at(701)));
        // Growth seen by a scan during the pause does not end the pause.
        let mut c = since(&[(1, "[youtube] Sleeping 400.00 seconds ...")]).1;
        c.disk(100, at(20));
        assert_eq!(c.since, at(401));
        let c = StallClock::new(t0);
        assert!(!c.stalled(LIMIT, at(299)));
        assert!(c.stalled(LIMIT, at(300)));

        // Disk: growth restarts, also after the size shrank.
        let mut c = StallClock::new(t0);
        c.line(retry, at(1));
        c.disk(100, at(2));
        assert_eq!((c.since, c.scanned, c.retrying), (at(2), at(2), false));
        c.disk(100, at(3));
        c.disk(10, at(4));
        assert_eq!((c.since, c.scanned), (at(2), at(4)));
        c.disk(11, at(5));
        assert_eq!(c.since, at(5));
    }

    #[test]
    fn parse_line_stage_and_noise() {
        assert_eq!(
            parse_line("KHZ|S|ExtractAudio|started"),
            Some(DownloadEvent::Stage("ExtractAudio".into()))
        );
        assert_eq!(parse_line("KHZ|S|ExtractAudio|finished"), None);
        assert_eq!(parse_line("KHZ|S|MetadataParser|started"), None);
        assert_eq!(parse_line("KHZ|X|1"), None);
        assert_eq!(parse_line("KHZ|S|nostatus"), None);
        assert_eq!(parse_line("WARNING: KHZ|T|x"), None);
        assert_eq!(parse_line(""), None);
    }

    fn strs(a: &[OsString]) -> Vec<String> {
        a.iter().map(|s| s.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn build_args_audio() {
        let r = req(Path::new("/d/out"));
        let a = strs(&build_args(&r, Path::new("/t/job-1")));
        assert_eq!(&a[a.len() - 2..], ["--", "https://example.com/v"]);
        assert!(a.windows(2).any(|w| w == ["-P", "temp:/t/job-1"]));
        assert!(a.windows(2).any(|w| w == ["-P", "home:/t/job-1/home"]));
        assert!(a.windows(3).any(|w| w == ["-f", "bestaudio/best", "-x"]));
        assert!(
            a.windows(2)
                .any(|w| w == ["--recode-video", "wav>flac/aiff>flac/aif>flac"])
        );
        for f in [
            "--no-playlist",
            "--embed-metadata",
            "--embed-thumbnail",
            "--no-simulate",
            "--no-quiet",
            "--no-exec",
        ] {
            assert!(a.iter().any(|x| x == f), "{f}");
        }
        for f in [
            "--ignore-config",
            "--no-config",
            "--audio-format",
            "--yes-playlist",
            "--merge-output-format",
        ] {
            assert!(!a.iter().any(|x| x == f), "{f}");
        }
        assert_eq!(a.iter().filter(|x| *x == "--progress-template").count(), 2);
        assert!(a.iter().any(|x| x
            == "download:KHZ|P|%(progress.downloaded_bytes)s|%(progress.total_bytes)s|%(progress.total_bytes_estimate)s|%(progress.eta)s|%(progress.speed)s"));
    }

    #[test]
    fn build_args_title_is_one_line() {
        let r = req(Path::new("/d/out"));
        let a = strs(&build_args(&r, Path::new("/t/job-1")));
        let dash = a.iter().position(|x| x == "--").unwrap();
        let at = a
            .windows(4)
            .position(|w| w == ["--replace-in-metadata", "title", "[\\r\\n]+", " "])
            .unwrap();
        assert!(at + 4 <= dash, "{a:?}");
    }

    #[test]
    fn build_args_video() {
        let mut r = req(Path::new("/d"));
        r.keep_video = true;
        r.playlist = true;
        r.max_height = 720;
        let a = strs(&build_args(&r, Path::new("/t/j")));
        assert!(a.windows(2).any(|w| w == ["-f", "bv*+ba/b"]));
        assert!(
            a.windows(2)
                .any(|w| w == ["-S", "res:720,vcodec:h264,acodec:aac"])
        );
        assert!(a.windows(2).any(|w| w == ["--merge-output-format", "mp4"]));
        assert!(a.iter().any(|x| x == "--yes-playlist"));
        assert!(a.iter().any(|x| x == "--embed-thumbnail"));
        assert!(!a.iter().any(|x| x == "--recode-video"));
        assert!(
            !a.iter()
                .any(|x| x == "-x" || x == "--no-playlist" || x == "--ignore-config")
        );
        assert_eq!(a.last().unwrap(), "https://example.com/v");
    }

    #[test]
    fn probe_tools_reports_both() {
        let base = tdir("probe");
        let st = Tools {
            ytdlp: fake(&base, "yt-dlp", "echo 2026.10.26"),
            ffmpeg: PathBuf::from("/nonexistent/ffmpeg"),
        };
        assert_eq!(
            probe(Tool::Ytdlp, &st, PROBE_LIMIT, &ProbeGroups::default()),
            Ok("2026.10.26".into())
        );
        assert_eq!(
            probe(Tool::Ffmpeg, &st, PROBE_LIMIT, &ProbeGroups::default()),
            Err("not found".into())
        );
        let bad = tools(fake(&base, "bad", "echo oops >&2; exit 2"));
        let e = probe(Tool::Ytdlp, &bad, PROBE_LIMIT, &ProbeGroups::default()).unwrap_err();
        assert!(e.starts_with("exit ") && e.ends_with("oops"), "{e}");
    }

    #[test]
    fn probe_gives_up_on_a_hung_tool() {
        let base = tdir("probe-hung");
        let soon = WAIT;

        let pid_file = base.join("hung.pid");
        let body = format!("sleep 60 & echo $! > {}; wait", pid_file.display());
        let hung = tools(fake(&base, "hung", &body));
        let t = Instant::now();
        // The limit starts after the hook, so the script has written the pid by then.
        let written = pid_file.clone();
        AFTER_SPAWN.set(Some(Box::new(move |_| await_pid(&written))));
        assert_eq!(
            probe(
                Tool::Ytdlp,
                &hung,
                Duration::from_secs(1),
                &ProbeGroups::default()
            ),
            Err("no answer after 1s".into())
        );
        assert!(t.elapsed() < soon, "{:?}", t.elapsed());
        assert_dies(&pid_file);

        // The child it leaves behind holds the pipes open.
        let pid_file = base.join("left.pid");
        let body = format!("echo 1.2.3; sleep 60 & echo $! > {}", pid_file.display());
        let left = tools(fake(&base, "left", &body));
        let t = Instant::now();
        assert_eq!(
            probe(Tool::Ytdlp, &left, PROBE_LIMIT, &ProbeGroups::default()),
            Ok("1.2.3".into())
        );
        assert!(t.elapsed() < soon, "{:?}", t.elapsed());
        assert_dies(&pid_file);

        let silent = tools(fake(&base, "silent", "exit 0"));
        assert_eq!(
            probe(Tool::Ytdlp, &silent, PROBE_LIMIT, &ProbeGroups::default()),
            Err("no version".into())
        );
    }

    #[test]
    fn no_probe_starts_after_close() {
        let base = tdir("probe-closed");
        let ran = base.join("ran");
        let tool = tools(fake(&base, "yt-dlp", &format!(": > {}", ran.display())));
        let groups = ProbeGroups::default();
        groups.close();
        assert_eq!(
            probe(Tool::Ytdlp, &tool, PROBE_LIMIT, &groups),
            Err("quitting".into())
        );
        assert!(!ran.exists());
    }

    #[test]
    fn a_stuck_spawn_holds_up_nothing_else() {
        let base = tdir("probe-stuck");
        let st = Tools {
            ytdlp: fake(&base, "yt-dlp", "echo 1"),
            ffmpeg: fake(&base, "ffmpeg", "echo 2"),
        };
        let groups = ProbeGroups::default();
        let soon = WAIT;
        let probing = |tool| {
            let (st, groups) = (st.clone(), groups.clone());
            move || probe(tool, &st, PROBE_LIMIT, &groups)
        };

        let (stuck_tx, stuck_rx) = crossbeam_channel::bounded(1);
        let (release_tx, release_rx) = crossbeam_channel::bounded::<()>(0);
        let first = probing(Tool::Ytdlp);
        let stuck = std::thread::spawn(move || {
            AFTER_SPAWN.set(Some(Box::new(move |_| {
                stuck_tx.send(()).unwrap();
                // Until the test drops the sender.
                let _ = release_rx.recv();
            })));
            first()
        });
        stuck_rx.recv_timeout(soon).expect("no spawn");

        let (tx, rx) = crossbeam_channel::bounded(1);
        let second = probing(Tool::Ffmpeg);
        std::thread::spawn(move || tx.send(second()));
        assert_eq!(rx.recv_timeout(soon), Ok(Ok("2".into())), "second probe");

        let (tx, rx) = crossbeam_channel::bounded(1);
        let closing = groups.clone();
        std::thread::spawn(move || {
            closing.close();
            tx.send(())
        });
        assert_eq!(rx.recv_timeout(soon), Ok(()), "close");

        drop(release_tx);
        assert_eq!(stuck.join().unwrap(), Err("quitting".into()));
    }

    #[test]
    fn close_right_after_a_spawn_leaves_no_process() {
        let base = tdir("probe-late");
        let pid_file = base.join("sleep.pid");
        let body = format!("sleep 60 & echo $! > {}; wait", pid_file.display());
        let tool = tools(fake(&base, "yt-dlp", &body));
        let groups = ProbeGroups::default();

        let (tx, rx) = crossbeam_channel::bounded(1);
        let (closing, written) = (groups.clone(), pid_file.clone());
        std::thread::spawn(move || {
            let probing = closing.clone();
            AFTER_SPAWN.set(Some(Box::new(move |_| {
                await_pid(&written);
                closing.close();
            })));
            tx.send(probe(Tool::Ytdlp, &tool, PROBE_LIMIT, &probing))
        });
        assert_eq!(rx.recv_timeout(WAIT * 2), Ok(Err("quitting".into())));
        assert_dies(&pid_file);
    }

    #[test]
    fn fake_success() {
        let base = tdir("success");
        let body = format!(
            r#"{FIND}
printf '%s\n' "$@" > {b}/argv
echo 'KHZ|T|Song'
echo 'KHZ|P|50|100|NA|3|1000' >&2
echo 'KHZ|S|ExtractAudio|started'
test -d "$T" || exit 4
: > "$H/a.opus"
echo "KHZ|F|$H/a.opus"
echo garbage
exit 0"#,
            b = base.display()
        );
        let script = fake(&base, "yt-dlp", &body);
        let root = base.join("root");
        let dest = base.join("dest");
        let mut job = start(
            req(&dest),
            tools(script),
            root.clone(),
            egui::Context::default(),
        );
        let evs = drain(&mut job);
        let file = dest.join("a.opus");
        // Title (stdout) and Progress (stderr) come from two pump threads: no cross-stream order.
        assert!(evs.contains(&DownloadEvent::Title("Song".into())));
        assert!(evs.contains(&DownloadEvent::Progress {
            percent: Some(50.0),
            downloaded: Some(50),
            total: Some(100),
            speed: Some(1000.0),
            eta_secs: Some(3)
        }));
        assert!(evs.contains(&DownloadEvent::Stage("ExtractAudio".into())));
        assert!(has_file(&evs, &file), "{evs:?}");
        assert_eq!(evs.last(), Some(&DownloadEvent::Done { files: vec![file] }));
        let argv: Vec<String> = std::fs::read_to_string(base.join("argv"))
            .unwrap()
            .lines()
            .map(String::from)
            .collect();
        assert_eq!(&argv[argv.len() - 2..], ["--", "https://example.com/v"]);
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
    }

    #[test]
    fn a_folder_with_a_dollar_gets_the_file() {
        let base = tdir("dollar-folder");
        let dest = base.join("a $HOME mix");
        let body = format!(
            r#"{FIND}
H=$(eval "printf %s \"$H\"")
: > "$H/a.opus"
echo "KHZ|F|$H/a.opus""#
        );
        let script = fake(&base, "yt-dlp", &body);
        let root = base.join("root");
        let mut job = start(
            req(&dest),
            tools(script),
            root.clone(),
            egui::Context::default(),
        );
        let evs = drain(&mut job);
        let file = dest.join("a.opus");
        assert!(has_file(&evs, &file), "{evs:?}");
        assert_eq!(
            evs.last(),
            Some(&DownloadEvent::Done {
                files: vec![file.clone()]
            })
        );
        assert_eq!(std::fs::read(&file).unwrap(), b"");
    }

    #[test]
    fn a_cache_folder_with_a_dollar_is_refused() {
        let base = tdir("cache-dollar");
        let marker = base.join("ran");
        let script = fake(
            &base,
            "yt-dlp",
            &format!("echo ran > '{}'", marker.display()),
        );
        let root = base.join("r$X");
        let dest = base.join("dest");
        let mut job = start(
            req(&dest),
            tools(script),
            root.clone(),
            egui::Context::default(),
        );
        let evs = drain(&mut job);
        let Some(DownloadEvent::Failed(msg)) = evs.last() else {
            panic!("{evs:?}");
        };
        let rest = msg
            .strip_prefix("cannot use the cache folder ")
            .unwrap_or_else(|| panic!("{msg}"));
        let dir = rest
            .strip_suffix(": yt-dlp would read the $ in its name as a variable")
            .unwrap_or_else(|| panic!("{msg}"));
        assert!(
            dir.starts_with(&format!("{}/job-", root.display())),
            "{dir}"
        );
        assert!(!marker.exists(), "the fake ran");
        assert!(!root.exists(), "the cache folder was made");
    }

    #[test]
    fn fake_failure() {
        let (evs, _b, root) = run_fake("failure", "echo 'ERROR: [x] boom' >&2; exit 1");
        assert_eq!(evs.last(), Some(&DownloadEvent::Failed("[x] boom".into())));
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
    }

    #[test]
    fn exit_without_error_line() {
        let (evs, _b, _r) = run_fake("noerr", "exit 3");
        match evs.last() {
            Some(DownloadEvent::Failed(m)) => assert!(m.contains("exit"), "{m}"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn fake_failure_empty_stderr() {
        let (evs, _b, _r) = run_fake("emptyerr", "echo garbage; exit 3");
        match evs.last() {
            Some(DownloadEvent::Failed(m)) => assert!(m.starts_with("yt-dlp exited with"), "{m}"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn fake_failure_mise_line() {
        let body = "echo 'KHZ|S|Merger|started' >&2\n\
                    echo 'mise ERROR Config files in /home/u/.config/mise/config.toml are not trusted.' >&2\n\
                    sleep 0.2\n\
                    echo garbage\n\
                    exit 1";
        let (evs, _b, _r) = run_fake("mise", body);
        assert_eq!(
            evs.last(),
            Some(&DownloadEvent::Failed(
                "mise ERROR Config files in /home/u/.config/mise/config.toml are not trusted."
                    .into()
            ))
        );
    }

    #[test]
    fn a_broken_plugin_is_named() {
        let line = "Error while importing module 'yt_dlp_plugins.extractor.khz_mailru'";
        let body = format!(
            r#"echo "{line}" >&2
echo 'ImportError: x' >&2
echo 'ERROR: no songs' >&2
exit 1"#
        );
        let (evs, _b, _r) = run_fake("broken-plugin", &body);
        assert_eq!(
            evs.last(),
            Some(&DownloadEvent::Failed(
                "no songs (the yt-dlp plugin for Mail.ru Music did not load)".into()
            ))
        );

        let body = format!(r#"echo "{line}"; echo 'ERROR: no songs' >&2; exit 1"#);
        let (evs, _b, _r) = run_fake("broken-plugin-stdout", &body);
        assert_eq!(evs.last(), Some(&DownloadEvent::Failed("no songs".into())));

        let long = "e".repeat(400);
        let body = format!(
            r#"echo "{line}" >&2
echo 'ERROR: {long}' >&2
exit 1"#
        );
        let (evs, _b, _r) = run_fake("broken-plugin-long", &body);
        let mut want = "e".repeat(CAUSE_MAX - 1);
        want.push('…');
        want.push_str(" (the yt-dlp plugin for Mail.ru Music did not load)");
        assert_eq!(evs.last(), Some(&DownloadEvent::Failed(want)));
    }

    #[test]
    fn fake_retry_then_error() {
        let body = "echo 'WARNING: [youtube] jNQXAC9IVRw: Read timed out. (read timeout=20.0). Retrying (1/3)...' >&2\n\
                    echo 'ERROR: first' >&2\n\
                    echo 'ERROR: [youtube] x: Read timed out' >&2\n\
                    exit 1";
        let (evs, _b, _r) = run_fake("fake-retry", body);
        assert!(evs.contains(&DownloadEvent::Retrying(
            "[youtube] jNQXAC9IVRw: Read timed out. (read timeout=20.0). Retrying (1/3)...".into()
        )));
        assert_eq!(
            evs.last(),
            Some(&DownloadEvent::Failed("[youtube] x: Read timed out".into()))
        );
    }

    #[test]
    fn failure_cause_order_and_cap() {
        assert_eq!(failure_cause(Some("e"), Some("s"), "x"), "e");
        assert_eq!(failure_cause(None, Some("s"), "x"), "s");
        assert_eq!(failure_cause(None, None, "x"), "x");
        let long = "Ж".repeat(400);
        let capped = failure_cause(None, Some(&long), "x");
        assert_eq!(capped.chars().count(), CAUSE_MAX);
        assert!(capped.ends_with('…'));
        let exact = "ж".repeat(CAUSE_MAX);
        assert_eq!(failure_cause(None, Some(&exact), "x"), exact);
    }

    #[test]
    fn plain_cause_table() {
        const GENERAL: &str = "something went wrong, see Details";
        const SIGN_IN: &str = "the page is private or needs a sign-in";
        const COUNTRY: &str = "not available in your country";
        const NOT_FOUND: &str = "the page or video was not found";
        const REFUSED: &str = "the site refused, try again later";
        const NO_ANSWER: &str = "the server did not answer";
        const STOPPED: &str = "yt-dlp stopped unexpectedly";
        let http = |status: &str| {
            format!(
                "[generic] {code}: Unable to download webpage: HTTP Error {status} \
                 (caused by <HTTPError {status}>)",
                code = &status[..3]
            )
        };
        let mut cases: Vec<(String, &str)> = Vec::new();
        for (status, sentence) in [
            ("502: Bad Gateway", NO_ANSWER),
            ("401: Unauthorized", SIGN_IN),
            ("403: Forbidden", REFUSED),
            ("404: Not Found", NOT_FOUND),
            ("410: Gone", NOT_FOUND),
            ("429: Too Many Requests", REFUSED),
            ("451: Unavailable For Legal Reasons", COUNTRY),
        ] {
            cases.push((http(status), sentence));
        }
        for (raw, sentence) in [
            (
                "[generic] e: Unable to download webpage: Failed to establish a new connection: \
                 [Errno 111] Connection refused",
                NO_ANSWER,
            ),
            (
                "Unsupported URL: http://e/200",
                "this address is not supported",
            ),
            (
                "Invalid URL 'https://': No host supplied",
                "this address is not supported",
            ),
            (
                "unable to write data: [Errno 28] No space left on device",
                "the disk is full",
            ),
            ("ffprobe and ffmpeg not found", "ffmpeg is missing"),
            ("This video is only available for registered users", SIGN_IN),
            (
                "yt-dlp not found: yt-dlp",
                "yt-dlp is missing or cannot be started",
            ),
            (
                "cannot run yt-dlp: Permission denied (os error 13)",
                "yt-dlp is missing or cannot be started",
            ),
            ("no progress from yt-dlp for 120s", NO_ANSWER),
            ("yt-dlp exited with exit status: 1", STOPPED),
            ("cannot wait for yt-dlp: No child processes", STOPPED),
            ("stopped unexpectedly", STOPPED),
            // A cause that names the video unavailable and says why.
            (
                "[youtube] x: Video unavailable. The uploader has not made this video available \
                 in your country",
                COUNTRY,
            ),
            (
                "[youtube] x: Video unavailable. This video is private",
                SIGN_IN,
            ),
            // A number in the address is not a status.
            (
                "[generic] 404: Unable to download webpage: HTTP Error 502: Bad Gateway",
                NO_ANSWER,
            ),
            ("", GENERAL),
            ("Requested format is not available", GENERAL),
            // YouTube's rate limit starts like a video that is gone.
            (
                "[youtube] x: Video unavailable. This content isn't available, try again later. \
                 The current session has been rate-limited by YouTube for up to an hour. It is \
                 recommended to use `-t sleep` to add a delay between video requests to avoid \
                 exceeding the rate limit. For more information, refer to  \
                 https://github.com/yt-dlp/yt-dlp/wiki/Extractors#this-content-isnt-available-try-again-later",
                REFUSED,
            ),
            // Titles and addresses name no cause: in a quoted path,
            (
                "unable to open for writing: [Errno 13] Permission denied: \
                 '/m/Private Video [x].webm.part'",
                GENERAL,
            ),
            // with an apostrophe inside, as Python quotes it,
            (
                "unable to open for writing: [Errno 13] Permission denied: \
                 \"/m/Don't Open: Private Video [x].webm.part\"",
                GENERAL,
            ),
            (
                r#"Unable to rename file: [Errno 13] Permission denied: '/m/Don\'t "Sign in to" [x].part' -> '/m/Private Video [x].webm'"#,
                GENERAL,
            ),
            // cut off with the cause at its longest,
            (
                "unable to open for writing: [Errno 13] Permission denied: '/m/Private Video…",
                GENERAL,
            ),
            // in the extractor's prefix,
            (
                "[generic] private video: Unable to download webpage: HTTP Error 502: Bad Gateway",
                NO_ANSWER,
            ),
            // and in an address.
            (
                "Unsupported URL: https://e/a--cookies",
                "this address is not supported",
            ),
            // in the failure text of keep_home, which quotes its paths.
            (
                "the file is kept in '/c/kept-1-0': cannot move it to \
                 '/m/Private Video [x].opus': Permission denied (os error 13)",
                GENERAL,
            ),
            // What stands around them still counts.
            ("[youtube:tab] x: This playlist does not exist", NOT_FOUND),
            ("'x' is not a valid URL", "this address is not supported"),
            (
                "[Errno 28] No space left on device: '/m/x.part'",
                "the disk is full",
            ),
            (
                "unable to write data: [Errno 28] No space left on device: \"/m/Don't.part\"",
                "the disk is full",
            ),
        ] {
            cases.push((raw.to_string(), sentence));
        }
        let wrong: Vec<_> = cases
            .iter()
            .filter_map(|(raw, sentence)| {
                let got = plain_cause(raw);
                (got != *sentence).then(|| format!("{raw:?}: {got:?}, not {sentence:?}"))
            })
            .collect();
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    #[test]
    fn missing_tool() {
        let base = tdir("missing");
        let mut job = start(
            req(&base.join("dest")),
            tools(PathBuf::from("/nonexistent/yt-dlp")),
            base.join("root"),
            egui::Context::default(),
        );
        let evs = drain(&mut job);
        match evs.last() {
            Some(DownloadEvent::Failed(m)) => assert!(m.contains("not found"), "{m}"),
            other => panic!("{other:?}"),
        }
    }

    fn started_job(
        name: &str,
        prefix: &str,
    ) -> (Job<DownloadEvent>, Vec<DownloadEvent>, PathBuf, PathBuf) {
        let base = tdir(name);
        let body = format!(
            "{prefix}\nsleep 60 &\necho $! > {b}/pid\necho 'KHZ|T|x'\nwait",
            b = base.display()
        );
        let script = fake(&base, "yt-dlp", &body);
        let root = base.join("root");
        let mut job = start(
            req(&base.join("dest")),
            tools(script),
            root.clone(),
            egui::Context::default(),
        );
        let mut evs = Vec::new();
        let t0 = Instant::now();
        while !evs.iter().any(|e| *e == DownloadEvent::Title("x".into())) {
            assert!(t0.elapsed() < WAIT);
            for p in job.poll() {
                if let Poll::Event(e) = p {
                    evs.push(e);
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        (job, evs, base, root)
    }

    fn cancel_run(name: &str, prefix: &str) -> (Vec<DownloadEvent>, Duration, PathBuf, PathBuf) {
        let (mut job, mut evs, base, root) = started_job(name, prefix);
        let t = Instant::now();
        job.cancel();
        evs.extend(drain(&mut job));
        (evs, t.elapsed(), base, root)
    }

    #[test]
    fn a_stop_in_the_move_leaves_no_partial_file() {
        let prefix = format!("{FIND}\necho 'KHZ|S|MoveFiles|started'\nprintf part > \"$H/a.opus\"");
        let (evs, _took, base, _root) = cancel_run("stop-move", &prefix);
        assert_eq!(evs.last(), Some(&DownloadEvent::Cancelled));
        let dest = base.join("dest");
        assert_eq!(
            std::fs::read_dir(&dest)
                .map(|d| d.flatten().count())
                .unwrap_or(0),
            0,
            "{evs:?}"
        );
    }

    #[test]
    fn a_file_finished_at_the_stop_is_reported() {
        let prefix = format!(
            "{FIND}\ntrap 'echo whole > \"$H/a.opus\"; echo \"KHZ|F|$H/a.opus\"; exit 0' TERM"
        );
        let (evs, _took, base, _root) = cancel_run("stop-file", &prefix);
        let p = base.join("dest").join("a.opus");
        assert!(has_file(&evs, &p), "{evs:?}");
        assert_eq!(evs.last(), Some(&DownloadEvent::Cancelled));
        assert_eq!(std::fs::read(&p).unwrap(), b"whole\n");
    }

    fn opus_fixture(name: &str, url: &str, secs: &str) -> Option<PathBuf> {
        let input = format!("sine=frequency=440:sample_rate=48000:duration={secs}");
        let purl = format!("purl={url}");
        let comment = format!("comment={url}");
        let args = [
            "-f",
            "lavfi",
            "-i",
            &input,
            "-c:a",
            "libopus",
            "-metadata",
            &purl,
            "-metadata",
            &comment,
        ];
        crate::audio::decoder::fixtures::ffmpeg_fixture(&args, name)
    }

    /// An opus file with no URL tag, so `tags::source_url` gives `None`.
    fn opus_fixture_without_url(name: &str, secs: &str) -> Option<PathBuf> {
        let input = format!("sine=frequency=440:sample_rate=48000:duration={secs}");
        let args: [&str; 6] = ["-f", "lavfi", "-i", input.as_str(), "-c:a", "libopus"];
        crate::audio::decoder::fixtures::ffmpeg_fixture(&args, name)
    }

    #[test]
    fn a_file_of_another_source_is_kept() {
        let Some(first) = opus_fixture("dl-src1.opus", "https://e/1", "0.5") else {
            return;
        };
        let Some(second) = opus_fixture("dl-src2.opus", "https://e/2", "0.5") else {
            return;
        };
        let Some(same) = opus_fixture("dl-src3.opus", "https://e/1", "0.8") else {
            return;
        };
        let first_bytes = std::fs::read(&first).unwrap();
        let second_bytes = std::fs::read(&second).unwrap();
        let same_bytes = std::fs::read(&same).unwrap();
        let run =
            |name: &str, old: Option<(&Path, &str)>, new: &Path| -> (Vec<DownloadEvent>, PathBuf) {
                let base = tdir(name);
                let dest = base.join("dest");
                std::fs::create_dir_all(&dest).unwrap();
                if let Some((old, old_name)) = old {
                    std::fs::copy(old, dest.join(old_name)).unwrap();
                }
                let body = format!(
                    "{FIND}\ncp '{}' \"$H/a.opus\"\necho \"KHZ|F|$H/a.opus\"\nexit 0",
                    new.display()
                );
                let script = fake(&base, "yt-dlp", &body);
                let mut job = start(
                    req(&dest),
                    tools(script),
                    base.join("root"),
                    egui::Context::default(),
                );
                (drain(&mut job), dest)
            };

        let (evs, dest) = run("src-other", Some((&first, "a.opus")), &second);
        assert_eq!(
            std::fs::read(dest.join("a.opus")).unwrap(),
            first_bytes,
            "{evs:?}"
        );
        assert_eq!(
            std::fs::read(dest.join("a (2).opus")).unwrap(),
            second_bytes,
            "{evs:?}"
        );
        assert!(has_file(&evs, &dest.join("a (2).opus")), "{evs:?}");

        let (evs, dest) = run("src-same", Some((&first, "a.opus")), &same);
        assert_eq!(
            std::fs::read(dest.join("a.opus")).unwrap(),
            same_bytes,
            "{evs:?}"
        );
        assert!(!dest.join("a (2).opus").exists(), "{evs:?}");
        assert!(has_file(&evs, &dest.join("a.opus")), "{evs:?}");

        let base = tdir("src-text");
        let dest = base.join("dest");
        std::fs::create_dir_all(&dest).unwrap();
        std::fs::write(dest.join("a.opus"), b"mine").unwrap();
        let body = format!(
            "{FIND}\ncp '{}' \"$H/a.opus\"\necho \"KHZ|F|$H/a.opus\"\nexit 0",
            second.display()
        );
        let script = fake(&base, "yt-dlp", &body);
        let mut job = start(
            req(&dest),
            tools(script),
            base.join("root"),
            egui::Context::default(),
        );
        let evs = drain(&mut job);
        assert_eq!(
            std::fs::read(dest.join("a.opus")).unwrap(),
            b"mine",
            "{evs:?}"
        );
        assert_eq!(
            std::fs::read(dest.join("a (2).opus")).unwrap(),
            second_bytes,
            "{evs:?}"
        );
        assert!(has_file(&evs, &dest.join("a (2).opus")), "{evs:?}");

        // A link to a file of the same source is kept, and so is its target.
        let base = tdir("src-link");
        let dest = base.join("dest");
        let target = base.join("link-target.opus");
        std::fs::create_dir_all(&dest).unwrap();
        std::fs::copy(&first, &target).unwrap();
        std::os::unix::fs::symlink(&target, dest.join("a.opus")).unwrap();
        let body = format!(
            "{FIND}\ncp '{}' \"$H/a.opus\"\necho \"KHZ|F|$H/a.opus\"\nexit 0",
            same.display()
        );
        let script = fake(&base, "yt-dlp", &body);
        let mut job = start(
            req(&dest),
            tools(script),
            base.join("root"),
            egui::Context::default(),
        );
        let evs = drain(&mut job);
        assert_eq!(
            std::fs::read_link(dest.join("a.opus")).unwrap(),
            target,
            "{evs:?}"
        );
        assert_eq!(std::fs::read(&target).unwrap(), first_bytes, "{evs:?}");
        assert_eq!(
            std::fs::read(dest.join("a (2).opus")).unwrap(),
            same_bytes,
            "{evs:?}"
        );
        assert!(has_file(&evs, &dest.join("a (2).opus")), "{evs:?}");

        // A folder named like the file stays, and the new file gets a free name.
        let base = tdir("src-folder");
        let dest = base.join("dest");
        std::fs::create_dir_all(dest.join("a.opus")).unwrap();
        std::fs::write(dest.join("a.opus/keep"), b"keep").unwrap();
        let body = format!(
            "{FIND}\ncp '{}' \"$H/a.opus\"\necho \"KHZ|F|$H/a.opus\"\nexit 0",
            second.display()
        );
        let script = fake(&base, "yt-dlp", &body);
        let mut job = start(
            req(&dest),
            tools(script),
            base.join("root"),
            egui::Context::default(),
        );
        let evs = drain(&mut job);
        assert_eq!(
            std::fs::read(dest.join("a.opus/keep")).unwrap(),
            b"keep",
            "{evs:?}"
        );
        assert_eq!(
            std::fs::read(dest.join("a (2).opus")).unwrap(),
            second_bytes,
            "{evs:?}"
        );
        assert!(has_file(&evs, &dest.join("a (2).opus")), "{evs:?}");
    }

    #[test]
    fn a_taken_number_of_the_same_source_is_replaced() {
        let Some(first) = opus_fixture("dl-f7-1.opus", "https://e/1", "0.3") else {
            return;
        };
        let Some(second) = opus_fixture("dl-f7-2.opus", "https://e/2", "0.4") else {
            return;
        };
        let Some(third) = opus_fixture("dl-f7-3.opus", "https://e/3", "0.5") else {
            return;
        };
        let Some(new) = opus_fixture("dl-f7-new.opus", "https://e/3", "0.8") else {
            return;
        };
        let first_bytes = std::fs::read(&first).unwrap();
        let second_bytes = std::fs::read(&second).unwrap();
        let new_bytes = std::fs::read(&new).unwrap();
        let base = tdir("numbered-source");
        let dest = base.join("dest");
        std::fs::create_dir_all(&dest).unwrap();
        std::fs::copy(&first, dest.join("a.opus")).unwrap();
        std::fs::copy(&second, dest.join("a (2).opus")).unwrap();
        std::fs::copy(&third, dest.join("a (3).opus")).unwrap();
        let body = format!(
            "{FIND}\ncp '{}' \"$H/a.opus\"\necho \"KHZ|F|$H/a.opus\"\nexit 0",
            new.display()
        );
        let script = fake(&base, "yt-dlp", &body);
        let mut job = start(
            req(&dest),
            tools(script),
            base.join("root"),
            egui::Context::default(),
        );
        let evs = drain(&mut job);
        assert_eq!(
            std::fs::read(dest.join("a.opus")).unwrap(),
            first_bytes,
            "{evs:?}"
        );
        assert_eq!(
            std::fs::read(dest.join("a (2).opus")).unwrap(),
            second_bytes,
            "{evs:?}"
        );
        assert_eq!(
            std::fs::read(dest.join("a (3).opus")).unwrap(),
            new_bytes,
            "{evs:?}"
        );
        assert!(!dest.join("a (4).opus").exists(), "{evs:?}");
        assert!(has_file(&evs, &dest.join("a (3).opus")), "{evs:?}");
        assert_eq!(
            evs.last(),
            Some(&DownloadEvent::Done {
                files: vec![dest.join("a (3).opus")]
            }),
            "{evs:?}"
        );
    }

    #[test]
    fn a_stop_in_the_copy_keeps_the_older_file() {
        let base = tdir("copy-stop");
        let dest = base.join("dest");
        std::fs::create_dir_all(&dest).unwrap();
        std::fs::write(dest.join("a.opus"), b"older bytes").unwrap();
        let script = fake(
            &base,
            "yt-dlp",
            &format!(
                "{FIND}\nhead -c 3145728 /dev/zero > \"$H/a.opus\"\necho \"KHZ|F|$H/a.opus\"\nexit 0"
            ),
        );
        let (gate_tx, gate_rx) = crossbeam_channel::unbounded::<()>();
        let (go_tx, go_rx) = crossbeam_channel::unbounded::<()>();
        let gate: CopyGate = Box::new(move |_part: &Path| {
            gate_tx.send(()).unwrap();
            go_rx.recv().unwrap();
        });
        let mut job = start_with_timing(
            req(&dest),
            tools(script),
            base.join("root"),
            egui::Context::default(),
            RunOpts {
                stall: STALL_LIMIT,
                exit_drain: EXIT_DRAIN,
                cutoff_gate: None,
                copy: true,
                copy_gate: Some(gate),
                skew: Default::default(),
            },
        );
        gate_rx.recv_timeout(WAIT).expect("the copy never started");
        job.cancel();
        go_tx.send(()).unwrap();
        let evs = drain(&mut job);
        assert_eq!(evs.last(), Some(&DownloadEvent::Cancelled), "{evs:?}");
        assert_eq!(
            std::fs::read(dest.join("a.opus")).unwrap(),
            b"older bytes".as_slice()
        );
        assert_eq!(
            std::fs::read_dir(&dest).unwrap().flatten().count(),
            1,
            "{evs:?}"
        );
    }

    #[test]
    fn a_slow_copy_is_no_stall() {
        let base = tdir("copy-slow");
        let dest = base.join("dest");
        let script = fake(
            &base,
            "yt-dlp",
            &format!(
                "{FIND}\n{hold}\necho whole > \"$H/a.opus\"\necho \"KHZ|F|$H/a.opus\"\necho 'KHZ|P|50|100|NA|3|1000'\nhold 0\nexit 0",
                hold = hold(&base)
            ),
        );
        // The copy takes two stall limits.
        let skew = Arc::new(AtomicU64::new(0));
        let copying = skew.clone();
        let gate: CopyGate = Box::new(move |_part: &Path| {
            copying.store(2 * STALL_LIMIT.as_secs(), Ordering::SeqCst);
        });
        let job = start_with_timing(
            req(&dest),
            tools(script),
            base.join("root"),
            egui::Context::default(),
            RunOpts {
                stall: STALL_LIMIT,
                exit_drain: WAIT,
                cutoff_gate: None,
                copy: true,
                copy_gate: Some(gate),
                skew: skew.clone(),
            },
        );
        let mut job = StallJob {
            job,
            skew,
            base: base.clone(),
            evs: Vec::new(),
        };
        job.until(1, is_progress);
        job.go(0);
        let evs = job.finish();
        assert_eq!(
            evs.last(),
            Some(&DownloadEvent::Done {
                files: vec![dest.join("a.opus")]
            }),
            "{evs:?}"
        );
        assert_eq!(std::fs::read(dest.join("a.opus")).unwrap(), b"whole\n");
    }

    #[test]
    fn a_file_taken_during_the_copy_gets_a_free_name() {
        let Some(old) = opus_fixture("dl-race-old.opus", "https://e/1", "0.3") else {
            return;
        };
        let Some(new) = opus_fixture("dl-race-new.opus", "https://e/2", "0.8") else {
            return;
        };
        let old_bytes = std::fs::read(&old).unwrap();
        let new_bytes = std::fs::read(&new).unwrap();
        let base = tdir("copy-race");
        let dest = base.join("dest");
        let script = fake(
            &base,
            "yt-dlp",
            &format!(
                "{FIND}\ncp '{}' \"$H/a.opus\"\necho \"KHZ|F|$H/a.opus\"\nexit 0",
                new.display()
            ),
        );
        let race_dest = dest.clone();
        let race_bytes = old_bytes.clone();
        let mut once = true;
        let gate: CopyGate = Box::new(move |_part: &Path| {
            if once {
                once = false;
                std::fs::create_dir_all(&race_dest).unwrap();
                std::fs::write(race_dest.join("a.opus"), &race_bytes).unwrap();
            }
        });
        let mut job = start_with_timing(
            req(&dest),
            tools(script),
            base.join("root"),
            egui::Context::default(),
            RunOpts {
                stall: STALL_LIMIT,
                exit_drain: EXIT_DRAIN,
                cutoff_gate: None,
                copy: true,
                copy_gate: Some(gate),
                skew: Default::default(),
            },
        );
        let evs = drain(&mut job);
        let file = dest.join("a (2).opus");
        assert_eq!(
            std::fs::read(dest.join("a.opus")).unwrap(),
            old_bytes,
            "{evs:?}"
        );
        assert_eq!(std::fs::read(&file).unwrap(), new_bytes, "{evs:?}");
        assert!(has_file(&evs, &file), "{evs:?}");
        assert_eq!(
            evs.last(),
            Some(&DownloadEvent::Done { files: vec![file] }),
            "{evs:?}"
        );
        assert!(!dest.join("a (3).opus").exists(), "{evs:?}");
    }

    #[test]
    fn a_cleanup_error_after_the_copy_still_delivers() {
        let base = tdir("copy-cleanup");
        let dest = base.join("dest");
        let root = base.join("root");
        let script = fake(
            &base,
            "yt-dlp",
            &format!("{FIND}\necho whole > \"$H/a.opus\"\necho \"KHZ|F|$H/a.opus\"\nexit 0"),
        );
        let find_root = root.clone();
        let mut once = true;
        let gate: CopyGate = Box::new(move |_part: &Path| {
            if once {
                once = false;
                let src = WalkDir::new(&find_root)
                    .min_depth(1)
                    .into_iter()
                    .filter_map(Result::ok)
                    .find(|e| e.file_type().is_file() && e.file_name() == "a.opus")
                    .map(|e| e.into_path())
                    .expect("the source file");
                std::fs::remove_file(&src).unwrap();
            }
        });
        let mut job = start_with_timing(
            req(&dest),
            tools(script),
            root,
            egui::Context::default(),
            RunOpts {
                stall: STALL_LIMIT,
                exit_drain: EXIT_DRAIN,
                cutoff_gate: None,
                copy: true,
                copy_gate: Some(gate),
                skew: Default::default(),
            },
        );
        let evs = drain(&mut job);
        let file = dest.join("a.opus");
        assert!(has_file(&evs, &file), "{evs:?}");
        assert_eq!(
            evs.last(),
            Some(&DownloadEvent::Done {
                files: vec![file.clone()]
            }),
            "{evs:?}"
        );
        assert_eq!(std::fs::read(&file).unwrap(), b"whole\n");
    }

    #[test]
    fn a_stop_in_the_last_copies_ends_cancelled() {
        let base = tdir("stop-drain-copy");
        let dest = base.join("dest");
        let queued = base.join("queued");
        let started = base.join("first-copy");
        let body = format!(
            "{FIND}\necho $$ > {b}/pid\necho a > \"$H/a.opus\"\necho \"KHZ|F|$H/a.opus\"\nwhile [ ! -e '{s}' ]; do sleep 0.01; done\necho b > \"$H/b.opus\"\necho \"KHZ|F|$H/b.opus\"\n: > '{q}'\nexit 0",
            b = base.display(),
            s = started.display(),
            q = queued.display()
        );
        let script = fake(&base, "yt-dlp", &body);
        let (gate_tx, gate_rx) = crossbeam_channel::unbounded::<u8>();
        let (go_tx, go_rx) = crossbeam_channel::unbounded::<()>();
        let marker = started.clone();
        let gate: CopyGate = Box::new(move |_part: &Path| {
            std::fs::write(&marker, b"x").unwrap();
            gate_tx.send(1).unwrap();
            go_rx.recv().unwrap();
        });
        let cutoff: CutoffGate = Box::new(|rx: &crossbeam_channel::Receiver<(bool, String)>| {
            let t0 = Instant::now();
            while rx.is_empty() {
                assert!(t0.elapsed() < WAIT, "the second File line was not queued");
                std::thread::sleep(Duration::from_millis(1));
            }
        });
        let mut job = start_with_timing(
            req(&dest),
            tools(script),
            base.join("root"),
            egui::Context::default(),
            RunOpts {
                stall: STALL_LIMIT,
                exit_drain: Duration::ZERO,
                cutoff_gate: Some(cutoff),
                copy: true,
                copy_gate: Some(gate),
                skew: Default::default(),
            },
        );
        assert_eq!(
            gate_rx.recv_timeout(WAIT),
            Ok(1),
            "the first copy never started"
        );
        let t0 = Instant::now();
        while !queued.exists() {
            assert!(t0.elapsed() < WAIT, "the fake did not finish");
            std::thread::sleep(Duration::from_millis(5));
        }
        let pid: i32 = std::fs::read_to_string(base.join("pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(gone(pid), "the fake did not exit");
        go_tx.send(()).unwrap();
        assert_eq!(
            gate_rx.recv_timeout(WAIT),
            Ok(1),
            "the second copy never started"
        );
        job.cancel();
        go_tx.send(()).unwrap();
        let evs = drain(&mut job);
        let file_events: Vec<&Path> = evs
            .iter()
            .filter_map(|e| match e {
                DownloadEvent::File { path, .. } => Some(path.as_path()),
                _ => None,
            })
            .collect();
        assert_eq!(file_events, [dest.join("a.opus").as_path()], "{evs:?}");
        assert_eq!(evs.last(), Some(&DownloadEvent::Cancelled), "{evs:?}");
    }

    #[test]
    fn a_file_that_cannot_be_moved_is_kept() {
        let base = tdir("kept");
        let dest = base.join("dest");
        let root = base.join("root");
        std::fs::create_dir_all(&dest).unwrap();
        let body = format!(
            "{FIND}\necho whole > \"$H/a.opus\"\nchmod 555 {d}\necho \"KHZ|F|$H/a.opus\"\nexit 0",
            d = dest.display()
        );
        let script = fake(&base, "yt-dlp", &body);
        let mut job = start(
            req(&dest),
            tools(script),
            root.clone(),
            egui::Context::default(),
        );
        let evs = drain(&mut job);
        std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o755)).unwrap();
        let msg = match evs.last() {
            Some(DownloadEvent::Failed(m)) => m.clone(),
            other => panic!("expected Failed, got {other:?}"),
        };
        let kept_line = msg
            .strip_prefix("the file is kept in '")
            .unwrap_or_else(|| panic!("no kept path in {msg}"));
        let (kept_path, rest) = kept_line
            .split_once("': cannot move it to '")
            .unwrap_or_else(|| panic!("no message after kept path in {msg}"));
        assert!(
            rest.starts_with(&format!("{}': ", dest.join("a.opus").display())),
            "{msg}"
        );
        let kept = PathBuf::from(kept_path);
        assert!(kept.starts_with(&root), "{msg}");
        assert_eq!(std::fs::read(kept.join("a.opus")).unwrap(), b"whole\n");
        sweep_stale_jobs(&root);
        assert_eq!(std::fs::read(kept.join("a.opus")).unwrap(), b"whole\n");
    }

    #[test]
    fn an_unmovable_home_is_not_deleted() {
        let base = tdir("home-kept");
        let dest = base.join("dest");
        let root = base.join("root");
        std::fs::create_dir_all(&dest).unwrap();
        let body = format!(
            "{FIND}\necho whole > \"$H/a.opus\"\nchmod 555 {d}\nchmod 555 \"$(dirname \"$T\")\"\necho \"KHZ|F|$H/a.opus\"\nexit 0",
            d = dest.display()
        );
        let script = fake(&base, "yt-dlp", &body);
        let mut job = start(
            req(&dest),
            tools(script),
            root.clone(),
            egui::Context::default(),
        );
        let evs = drain(&mut job);
        std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
        let msg = match evs.last() {
            Some(DownloadEvent::Failed(m)) => m.clone(),
            other => panic!("expected Failed, got {other:?}"),
        };
        let file = WalkDir::new(&root)
            .min_depth(1)
            .into_iter()
            .filter_map(Result::ok)
            .find(|e| e.file_type().is_file() && e.file_name() == "a.opus")
            .map(|e| e.into_path())
            .unwrap_or_else(|| panic!("the finished file was deleted: {msg}"));
        let home = file.parent().unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"whole\n", "{msg}");
        let want = format!(
            "the file is in '{}' until the next start of the player: cannot move it to '{}': ",
            home.display(),
            dest.join("a.opus").display()
        );
        assert!(msg.starts_with(&want), "{msg}");
    }

    #[test]
    fn extra_files_arrive_with_the_download() {
        let base = tdir("extras");
        let dest = base.join("dest");
        std::fs::create_dir_all(&dest).unwrap();
        std::fs::write(dest.join("a.info.json"), b"mine").unwrap();
        let body = format!(
            "{FIND}\n: > \"$H/a.opus\"\necho '{{}}' > \"$H/a.info.json\"\necho '{{\"list\":1}}' > \"$H/List.info.json\"\nmkdir -p \"$H/sub\"\n: > \"$H/sub/a.srt\"\necho \"KHZ|F|$H/a.opus\"\nexit 0"
        );
        let script = fake(&base, "yt-dlp", &body);
        let mut job = start(
            req(&dest),
            tools(script),
            base.join("root"),
            egui::Context::default(),
        );
        let evs = drain(&mut job);
        assert_eq!(
            evs.last(),
            Some(&DownloadEvent::Done {
                files: vec![dest.join("a.opus")]
            }),
            "{evs:?}"
        );
        assert_eq!(std::fs::read(dest.join("a.info.json")).unwrap(), b"mine");
        assert!(dest.join("List.info.json").is_file());
        assert!(dest.join("sub/a.srt").is_file());
        assert!(!dest.join("a (2).info.json").exists());
    }

    #[test]
    fn a_moved_file_is_found_by_a_later_line() {
        let base = tdir("moved-extra-line");
        let dest = base.join("dest");
        let body = format!(
            "{FIND}\necho a > \"$H/a.opus\"\necho extra > \"$H/a.mp3\"\necho \"KHZ|F|$H/a.opus\"\necho \"KHZ|F|$H/a.mp3\"\nexit 0"
        );
        let script = fake(&base, "yt-dlp", &body);
        let mut job = start(
            req(&dest),
            tools(script),
            base.join("root"),
            egui::Context::default(),
        );
        let evs = drain(&mut job);
        let a = dest.join("a.opus");
        let mp3 = dest.join("a.mp3");
        assert!(has_file(&evs, &a), "{evs:?}");
        assert!(has_file(&evs, &mp3), "{evs:?}");
        assert_eq!(
            evs.iter()
                .filter(|e| matches!(e, DownloadEvent::File { .. }))
                .count(),
            2,
            "{evs:?}"
        );
        assert_eq!(
            evs.last(),
            Some(&DownloadEvent::Done {
                files: vec![a.clone(), mp3.clone()]
            }),
            "{evs:?}"
        );
        assert_eq!(std::fs::read(&a).unwrap(), b"a\n");
        assert_eq!(std::fs::read(&mp3).unwrap(), b"extra\n");
    }

    #[test]
    fn the_same_file_line_twice_ends_done() {
        let base = tdir("same-line-twice");
        let dest = base.join("dest");
        let body = format!(
            "{FIND}\necho whole > \"$H/a.opus\"\necho \"KHZ|F|$H/a.opus\"\necho \"KHZ|F|$H/a.opus\"\nexit 0"
        );
        let script = fake(&base, "yt-dlp", &body);
        let mut job = start(
            req(&dest),
            tools(script),
            base.join("root"),
            egui::Context::default(),
        );
        let evs = drain(&mut job);
        assert!(
            matches!(evs.last(), Some(DownloadEvent::Done { .. })),
            "{evs:?}"
        );
        assert_eq!(std::fs::read(dest.join("a.opus")).unwrap(), b"whole\n");
        assert_eq!(
            std::fs::read_dir(&dest).unwrap().flatten().count(),
            1,
            "{evs:?}"
        );
    }

    #[test]
    fn a_reported_path_outside_the_job_is_ignored() {
        let base = tdir("outside");
        let dest = base.join("dest");
        let mine = base.join("mine.opus");
        std::fs::write(&mine, b"mine").unwrap();
        let body = format!(
            "{FIND}\necho \"KHZ|F|{}\"\necho \"KHZ|F|$H/missing.opus\"\nmkdir \"$H/folder.opus\"\necho \"KHZ|F|$H/folder.opus\"\nexit 0",
            mine.display()
        );
        let script = fake(&base, "yt-dlp", &body);
        let mut job = start(
            req(&dest),
            tools(script),
            base.join("root"),
            egui::Context::default(),
        );
        let evs = drain(&mut job);
        assert_eq!(
            evs.last(),
            Some(&DownloadEvent::Done { files: vec![] }),
            "{evs:?}"
        );
        assert!(!evs.iter().any(|e| matches!(e, DownloadEvent::File { .. })));
        assert_eq!(std::fs::read(&mine).unwrap(), b"mine");
        assert!(!dest.join("missing.opus").exists());
        assert!(!dest.join("folder.opus").exists());
    }

    #[test]
    fn cancel_then_wait_kills_group_within_bound() {
        // The bound itself, from the constants of the stop: no test of it depends on the load.
        const {
            let stop = TICK.as_millis() + KILL_AFTER.as_millis() + 4 * STOP_DRAIN.as_millis();
            assert!(stop <= QUIT_WAIT.as_millis())
        }
        let (mut job, _evs, base, root) = started_job("quitwait", "trap '' TERM");
        let t = Instant::now();
        job.cancel();
        assert!(job.wait_finished(WAIT), "job did not stop within {WAIT:?}");
        let took = t.elapsed();
        assert!(took >= KILL_AFTER, "{took:?}");
        let pid: i32 = std::fs::read_to_string(base.join("pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(gone(pid), "sleep {pid} still alive");
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
    }

    #[test]
    fn sweep_removes_stale_job_dirs() {
        let base = tdir("sweep");
        let root = base.join("root");
        std::fs::create_dir_all(root.join("job-1-0")).unwrap();
        std::fs::write(root.join("job-1-0/x"), b"x").unwrap();
        std::fs::create_dir_all(root.join("job-2-1")).unwrap();
        std::fs::create_dir_all(root.join("other")).unwrap();
        std::fs::write(root.join("job-file"), b"f").unwrap();
        std::os::unix::fs::symlink(root.join("other"), root.join("job-link")).unwrap();
        sweep_stale_jobs(&root);
        assert!(!root.join("job-1-0").exists());
        assert!(!root.join("job-2-1").exists());
        assert!(root.join("other").is_dir());
        assert!(root.join("job-file").is_file());
        assert!(
            root.join("job-link")
                .symlink_metadata()
                .unwrap()
                .file_type()
                .is_symlink()
        );
        let absent = base.join("absent");
        sweep_stale_jobs(&absent);
        assert!(!absent.exists());
    }

    #[test]
    fn done_on_child_exit_with_descendant_holding_stderr() {
        let base = tdir("descendant");
        let body = format!(
            "{FIND}\nsleep 60 >&2 &\necho $! > {b}/pid\n: > \"$H/a.opus\"\necho \"KHZ|F|$H/a.opus\"\nexit 0",
            b = base.display()
        );
        let t0 = Instant::now();
        let (evs, base, root) = run_fake("descendant", &body);
        let took = t0.elapsed();
        assert_eq!(
            evs.last(),
            Some(&DownloadEvent::Done {
                files: vec![base.join("dest").join("a.opus")]
            })
        );
        assert!(took < WAIT, "{took:?}");
        let pid: i32 = std::fs::read_to_string(base.join("pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(gone(pid), "sleep {pid} still alive");
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
    }

    #[test]
    fn a_file_finished_at_the_stall_is_reported() {
        let base = tdir("stall-file");
        let body = format!(
            "{FIND}\ntrap 'echo whole > \"$H/a.opus\"; echo \"KHZ|F|$H/a.opus\"; exit 0' TERM\necho 'KHZ|T|x'\nsleep 60 &\nwait"
        );
        let mut job = StallJob::start(&base, &body);
        // An event of the job: its stall clock runs by now.
        job.until(1, is_title);
        job.pass(10);
        let evs = job.finish();
        let p = base.join("dest").join("a.opus");
        assert!(has_file(&evs, &p), "{evs:?}");
        match evs.last() {
            Some(DownloadEvent::Failed(m)) => {
                assert!(m.contains("no progress from yt-dlp for 300s"), "{m}")
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(std::fs::read(&p).unwrap(), b"whole\n");
    }

    #[test]
    fn stall_limit_fails_silent_child() {
        let base = tdir("stall");
        let body = format!(
            "sleep 60 &\necho $! > {b}/pid\necho 'KHZ|T|x'\nwait",
            b = base.display()
        );
        let mut job = StallJob::start(&base, &body);
        job.until(1, is_title);
        job.pass(10);
        let evs = job.finish();
        match evs.last() {
            Some(DownloadEvent::Failed(m)) => {
                assert!(m.contains("no progress from yt-dlp for 300s"), "{m}")
            }
            other => panic!("{other:?}"),
        }
        let pid: i32 = std::fs::read_to_string(base.join("pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(gone(pid), "sleep {pid} still alive");
        assert_eq!(std::fs::read_dir(base.join("root")).unwrap().count(), 0);
    }

    #[test]
    fn key_check_done_keeps_every_file() {
        // The production drain, which the long one below does not try.
        const { assert!(EXIT_DRAIN.as_millis() >= 200 && EXIT_DRAIN.as_millis() <= 1000) }
        let body = format!(
            r#"{FIND}
: > "$H/a.opus"
echo "KHZ|F|$H/a.opus"
: > "$H/b.opus"
echo "KHZ|F|$H/b.opus"
(until grep -q ") Z" /proc/$$/stat; do sleep 0.01; done; sleep 0.5; : > "$H/c.opus"; echo "KHZ|F|$H/c.opus") &
exit 0"#
        );
        let base = tdir("keycheck-files");
        let script = fake(&base, "yt-dlp", &body);
        let root = base.join("root");
        // The drain ends with the last writer, so a long one costs nothing.
        let mut job = start_with_timing(
            req(&base.join("dest")),
            tools(script),
            root.clone(),
            egui::Context::default(),
            RunOpts {
                stall: STALL_LIMIT,
                exit_drain: WAIT,
                cutoff_gate: None,
                copy: false,
                copy_gate: None,
                skew: Default::default(),
            },
        );
        let evs = drain(&mut job);
        let dest = base.join("dest");
        let a = dest.join("a.opus");
        let b = dest.join("b.opus");
        let c = dest.join("c.opus");
        assert_eq!(
            evs.last(),
            Some(&DownloadEvent::Done {
                files: vec![a.clone(), b.clone(), c.clone()]
            }),
            "{evs:?}"
        );
        for p in [&a, &b, &c] {
            assert!(has_file(&evs, p), "{p:?} missing from {evs:?}");
        }
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
    }

    #[test]
    fn key_check_chatty_download_outlives_stall_limit() {
        let base = tdir("keycheck-chatty");
        let body = format!(
            r#"{FIND}
{hold}
i=0
while [ $i -lt 4 ]; do
echo "KHZ|P|$((50+i))|100|NA|3|1000" >&2
hold $i
i=$((i+1))
done
: > "$H/a.opus"
echo "KHZ|F|$H/a.opus"
exit 0"#,
            hold = hold(&base)
        );
        let mut job = StallJob::start(&base, &body);
        // Each round is within the limit, all of them are far beyond it.
        for i in 0..4 {
            job.until(i + 1, is_progress);
            job.pass(6);
            job.go(i);
        }
        let evs = job.finish();
        assert_eq!(
            evs.last(),
            Some(&DownloadEvent::Done {
                files: vec![base.join("dest").join("a.opus")]
            }),
            "{evs:?}"
        );
        assert!(
            !evs.iter().any(|e| matches!(e, DownloadEvent::Failed(_))),
            "{evs:?}"
        );
    }

    #[test]
    fn steady_retry_lines_do_not_hide_a_stall() {
        let base = tdir("steady-retries");
        // A line every 20 ms: the pipe is never quiet for a whole `TICK`.
        let body = "while :; do
echo '[download] Got error: Read timed out. Retrying (1/10)...'
sleep 0.02
done";
        let mut job = StallJob::start(&base, body);
        job.until(1, is_retrying);
        job.pass(6);
        job.until_more(3, is_retrying);
        job.pass(6);
        let evs = job.finish();
        assert_eq!(
            evs.last(),
            Some(&DownloadEvent::Failed(
                "no progress from yt-dlp for 300s: \
                 [download] Got error: Read timed out. Retrying (1/10)..."
                    .into()
            ))
        );
    }

    #[test]
    fn key_check_a_stalled_download_ends_at_the_limit_not_before() {
        let base = tdir("keycheck-limit");
        let body = format!(
            r#"echo $$ > {b}/pid
echo 'KHZ|T|x'
while :; do
echo '[download] Got error: Read timed out. Retrying (1/10)...'
sleep 0.02
done"#,
            b = base.display()
        );
        let mut job = StallJob::start(&base, &body);
        job.until(1, is_retrying);
        job.pass(9);
        // Lines that the job read at 90 % of the limit: it is still alive.
        job.until_more(3, is_retrying);
        job.pass(1);
        let evs = job.finish();
        assert_eq!(
            evs.last(),
            Some(&DownloadEvent::Failed(
                "no progress from yt-dlp for 300s: \
                 [download] Got error: Read timed out. Retrying (1/10)..."
                    .into()
            ))
        );
        assert_dies(&base.join("pid"));
    }

    #[test]
    fn key_check_endless_retries_end_with_reason() {
        let base = tdir("keycheck-retries");
        let body = format!(
            r#"echo $$ > {b}/pid
echo 'KHZ|T|x'
echo 'KHZ|P|50|100|NA|3|1000'
while :; do
sleep 0.05
echo '[download] Got error: Read timed out. Retrying (1/10)...'
echo 'Sleeping 5.00 seconds ...'
echo '[download] Destination: a'
echo 'KHZ|P|50|100|NA|3|1000'
echo 'WARNING: [youtube] x: Read timed out. Retrying (1/3)...' >&2
done"#,
            b = base.display()
        );
        let mut job = StallJob::start(&base, &body);
        job.until(1, is_retrying);
        job.pass(6);
        job.until_more(5, is_retrying);
        job.pass(6);
        let evs = job.finish();
        match evs.last() {
            Some(DownloadEvent::Failed(m)) => {
                assert!(m.contains("no progress from yt-dlp for 300s"), "{m}");
                assert!(m.contains("Read timed out"), "{m}");
            }
            other => panic!("{other:?}"),
        }
        assert!(
            evs.iter().any(|e| matches!(e, DownloadEvent::Retrying(_))),
            "{evs:?}"
        );
        let pid: i32 = std::fs::read_to_string(base.join("pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(gone(pid), "yt-dlp {pid} still alive");
        assert_eq!(std::fs::read_dir(base.join("root")).unwrap().count(), 0);
    }

    #[test]
    fn key_check_slow_growth_is_never_killed() {
        let base = tdir("keycheck-growth");
        let body = format!(
            r#"{FIND}
{hold}
i=0
while [ $i -lt 4 ]; do
echo "KHZ|P|$((50+i))|100|NA|3|1000"
echo '[download] Got error: Read timed out. Retrying (1/10)...'
hold $i
i=$((i+1))
done
: > "$H/a.opus"
echo "KHZ|F|$H/a.opus"
exit 0"#,
            hold = hold(&base)
        );
        let mut job = StallJob::start(&base, &body);
        for i in 0..4 {
            job.until(i + 1, is_retrying);
            job.pass(6);
            job.go(i);
        }
        let evs = job.finish();
        assert_eq!(
            evs.last(),
            Some(&DownloadEvent::Done {
                files: vec![base.join("dest").join("a.opus")]
            }),
            "{evs:?}"
        );
    }

    #[test]
    fn key_check_silent_work_on_disk_is_never_killed() {
        let base = tdir("keycheck-disk");
        // The retry line ends a round: it restarts no clock and shows that the loop went round.
        let body = format!(
            r#"{FIND}
{hold}
grow() {{
printf x >> "$1"
: > "{b}/grown-$2"
hold $2
echo '[download] Got error: Read timed out. Retrying (1/10)...'
}}
for i in 1 2 3 4; do grow "$T/a.opus" $i; done
echo 'KHZ|S|MoveFiles|started'
for i in 5 6 7 8; do grow "$H/a.opus" $i; done
echo "KHZ|F|$H/a.opus"
exit 0"#,
            b = base.display(),
            hold = hold(&base)
        );
        let mut job = StallJob::start(&base, &body);
        for i in 1..=8 {
            await_path(&base.join(format!("grown-{i}")));
            job.pass(6);
            job.go(i);
            job.until(i, is_retrying);
        }
        let evs = job.finish();
        assert_eq!(
            evs.last(),
            Some(&DownloadEvent::Done {
                files: vec![base.join("dest").join("a.opus")]
            }),
            "{evs:?}"
        );
    }

    #[test]
    fn key_check_no_good_file_is_deleted() {
        use std::collections::BTreeMap;
        use std::os::unix::fs::MetadataExt;

        fn tree(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
            let mut out = BTreeMap::new();
            for e in WalkDir::new(dir)
                .min_depth(1)
                .into_iter()
                .filter_map(Result::ok)
                .filter(|e| e.file_type().is_file())
            {
                let rel = e.path().strip_prefix(dir).unwrap().to_path_buf();
                out.insert(rel, std::fs::read(e.path()).unwrap());
            }
            out
        }

        fn assert_tree(dest: &Path, want: &BTreeMap<PathBuf, Vec<u8>>, row: &str, when: &str) {
            let got = tree(dest);
            let mut wrong: Vec<String> = Vec::new();
            for (p, b) in want {
                match got.get(p) {
                    None => wrong.push(format!("{} missing", p.display())),
                    Some(g) if g != b => wrong.push(format!(
                        "{} has {} bytes, not {}",
                        p.display(),
                        g.len(),
                        b.len()
                    )),
                    Some(_) => {}
                }
            }
            for (p, g) in &got {
                if !want.contains_key(p) {
                    wrong.push(format!("{} unexpected ({} bytes)", p.display(), g.len()));
                }
            }
            assert!(wrong.is_empty(), "row {row} {when}: {}", wrong.join("; "));
        }

        #[derive(Clone, Copy, PartialEq)]
        enum Stop {
            Download,
            Move,
            Moved,
            FLine,
            Copy,
        }
        impl Stop {
            fn slug(self) -> &'static str {
                match self {
                    Stop::Download => "in-download",
                    Stop::Move => "in-move",
                    Stop::Moved => "moved-no-f",
                    Stop::FLine => "f-line-at-stop",
                    Stop::Copy => "in-copy",
                }
            }
        }
        #[derive(Clone, Copy)]
        enum Old {
            None,
            Same,
            Other,
            NoSource,
        }
        impl Old {
            fn slug(self) -> &'static str {
                match self {
                    Old::None => "none",
                    Old::Same => "same-source",
                    Old::Other => "other-source",
                    Old::NoSource => "no-source",
                }
            }
        }

        let Some(old_same) = opus_fixture("dl-key-same.opus", "https://e/1", "0.3") else {
            return;
        };
        let Some(old_other) = opus_fixture("dl-key-other.opus", "https://e/2", "0.3") else {
            return;
        };
        let Some(old_none) = opus_fixture_without_url("dl-key-none.opus", "0.3") else {
            return;
        };
        let Some(new) = opus_fixture("dl-key-new.opus", "https://e/1", "0.8") else {
            return;
        };
        let old_same_bytes = std::fs::read(&old_same).unwrap();
        let old_other_bytes = std::fs::read(&old_other).unwrap();
        let old_none_bytes = std::fs::read(&old_none).unwrap();
        let new_bytes = std::fs::read(&new).unwrap();
        let old_bytes = |old: Old| -> Option<&[u8]> {
            match old {
                Old::None => None,
                Old::Same => Some(&old_same_bytes),
                Old::Other => Some(&old_other_bytes),
                Old::NoSource => Some(&old_none_bytes),
            }
        };

        let disk = std::env::var_os("KHZ_TEST_DISK").map(PathBuf::from);
        let disk_root = disk.as_ref().map(|d| {
            let root = d.join(format!("khz-keycheck-{}", std::process::id()));
            std::fs::create_dir_all(&root).unwrap();
            root
        });
        let variants: &[bool] = if disk_root.is_some() {
            &[false]
        } else {
            &[false, true]
        };
        let base = tdir("keycheck-delete");
        let stops = [
            Stop::Download,
            Stop::Move,
            Stop::Moved,
            Stop::FLine,
            Stop::Copy,
        ];
        let olds = [Old::None, Old::Same, Old::Other, Old::NoSource];

        for &copy in variants {
            for stop in stops {
                if stop == Stop::Copy && !copy && disk_root.is_none() {
                    continue;
                }
                for old in olds {
                    let variant = if copy {
                        "copy"
                    } else if disk_root.is_some() {
                        "disk"
                    } else {
                        "move"
                    };
                    let row_name = format!("{} / {} / {variant}", stop.slug(), old.slug());
                    let row_dir = base.join(format!("{}-{}-{variant}", stop.slug(), old.slug()));
                    let dest = row_dir.join("dest");
                    let root = disk_root.clone().unwrap_or_else(|| row_dir.join("root"));
                    std::fs::create_dir_all(&dest).unwrap();
                    if let Some(r) = &disk_root {
                        assert_ne!(
                            std::fs::metadata(r).unwrap().dev(),
                            std::fs::metadata(&dest).unwrap().dev(),
                            "row {row_name}: root and dest are on one disk"
                        );
                    }
                    let mut initial: BTreeMap<PathBuf, Vec<u8>> = BTreeMap::new();
                    if let Some(b) = old_bytes(old) {
                        initial.insert(PathBuf::from("a.opus"), b.to_vec());
                    }
                    initial.insert(PathBuf::from("b.opus"), b"b.opus bytes".to_vec());
                    initial.insert(PathBuf::from("a.opus.part"), b"a.part decoy".to_vec());
                    initial.insert(
                        PathBuf::from(".khz-player-1-0/file.part"),
                        b"copy decoy".to_vec(),
                    );
                    for (rel, bytes) in &initial {
                        let p = dest.join(rel);
                        if let Some(parent) = p.parent() {
                            std::fs::create_dir_all(parent).unwrap();
                        }
                        std::fs::write(&p, bytes).unwrap();
                    }

                    let renames = !copy && disk_root.is_none();
                    let delivered = stop == Stop::FLine && renames;
                    let evs = if stop == Stop::Copy {
                        let body = format!(
                            "{FIND}\ncp '{}' \"$H/a.opus\"\necho \"KHZ|F|$H/a.opus\"\nexit 0",
                            new.display()
                        );
                        let script = fake(&row_dir, "yt-dlp", &body);
                        let (gate_tx, gate_rx) = crossbeam_channel::unbounded::<()>();
                        let (go_tx, go_rx) = crossbeam_channel::unbounded::<()>();
                        let gate: CopyGate = Box::new(move |_part: &Path| {
                            gate_tx.send(()).unwrap();
                            go_rx.recv().unwrap();
                        });
                        let mut job = start_with_timing(
                            req(&dest),
                            tools(script),
                            root.clone(),
                            egui::Context::default(),
                            RunOpts {
                                stall: STALL_LIMIT,
                                exit_drain: EXIT_DRAIN,
                                cutoff_gate: None,
                                copy,
                                copy_gate: Some(gate),
                                skew: Default::default(),
                            },
                        );
                        gate_rx
                            .recv_timeout(WAIT)
                            .unwrap_or_else(|_| panic!("row {row_name}: the copy never started"));
                        job.cancel();
                        go_tx.send(()).unwrap();
                        drain(&mut job)
                    } else {
                        let action = match stop {
                            Stop::Download => "printf part > \"$T/a.opus.part\"".to_string(),
                            Stop::Move => "printf part > \"$H/a.opus\"".to_string(),
                            Stop::Moved => format!("cp '{}' \"$H/a.opus\"", new.display()),
                            Stop::FLine => format!(
                                "trap 'cp \"{}\" \"$H/a.opus\"; echo \"KHZ|F|$H/a.opus\"; exit 0' TERM",
                                new.display()
                            ),
                            Stop::Copy => unreachable!(),
                        };
                        let marker = row_dir.join("ready");
                        let body = format!(
                            "{FIND}\n{action}\n: > '{}'\nsleep 60 &\nwait",
                            marker.display()
                        );
                        let script = fake(&row_dir, "yt-dlp", &body);
                        let mut job = start_with_timing(
                            req(&dest),
                            tools(script),
                            root.clone(),
                            egui::Context::default(),
                            RunOpts {
                                stall: STALL_LIMIT,
                                exit_drain: EXIT_DRAIN,
                                cutoff_gate: None,
                                copy,
                                copy_gate: None,
                                skew: Default::default(),
                            },
                        );
                        let t0 = Instant::now();
                        while !marker.exists() {
                            assert!(
                                t0.elapsed() < WAIT,
                                "row {row_name}: the fake did not reach the stop point"
                            );
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        job.cancel();
                        drain(&mut job)
                    };
                    assert_eq!(
                        evs.last(),
                        Some(&DownloadEvent::Cancelled),
                        "row {row_name}: {evs:?}"
                    );
                    let delivered_rel = match old {
                        Old::None | Old::Same => "a.opus",
                        Old::Other | Old::NoSource => "a (2).opus",
                    };
                    if delivered {
                        let p = dest.join(delivered_rel);
                        assert!(
                            has_file(&evs, &p),
                            "row {row_name}: expected a File of {p:?} in {evs:?}"
                        );
                        assert_eq!(
                            evs.iter()
                                .filter(|e| matches!(e, DownloadEvent::File { .. }))
                                .count(),
                            1,
                            "row {row_name}: {evs:?}"
                        );
                    } else {
                        assert!(
                            !evs.iter().any(|e| matches!(e, DownloadEvent::File { .. })),
                            "row {row_name}: unexpected File in {evs:?}"
                        );
                    }
                    let mut expected_stop = initial.clone();
                    if delivered {
                        expected_stop.insert(PathBuf::from(delivered_rel), new_bytes.clone());
                    }
                    assert_tree(&dest, &expected_stop, &row_name, "after the stop");

                    let expected_rel = match old {
                        Old::None | Old::Same => "a.opus",
                        Old::Other | Old::NoSource => "a (2).opus",
                    };
                    let expected_file = dest.join(expected_rel);
                    let repeat_body = format!(
                        "{FIND}\ncp '{}' \"$H/a.opus\"\necho \"KHZ|F|$H/a.opus\"\nexit 0",
                        new.display()
                    );
                    let repeat_script = fake(&row_dir, "yt-dlp-repeat", &repeat_body);
                    let mut job = start_with_timing(
                        req(&dest),
                        tools(repeat_script),
                        root.clone(),
                        egui::Context::default(),
                        RunOpts {
                            stall: STALL_LIMIT,
                            exit_drain: EXIT_DRAIN,
                            cutoff_gate: None,
                            copy,
                            copy_gate: None,
                            skew: Default::default(),
                        },
                    );
                    let evs = drain(&mut job);
                    assert_eq!(
                        evs.last(),
                        Some(&DownloadEvent::Done {
                            files: vec![expected_file]
                        }),
                        "row {row_name}: repeat to the end"
                    );
                    let mut expected_final = expected_stop;
                    expected_final.insert(PathBuf::from(expected_rel), new_bytes.clone());
                    assert_tree(
                        &dest,
                        &expected_final,
                        &row_name,
                        "after the repeat to the end",
                    );
                }
            }
        }
        if let Some(root) = &disk_root {
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn exit_status_reported_and_leader_reaped() {
        let base = tdir("reap");
        let body = format!(
            r#"{FIND}
echo $$ > {b}/pid
sleep 60 >&2 &
echo $! > {b}/child
exit 7"#,
            b = base.display()
        );
        let script = fake(&base, "yt-dlp", &body);
        let root = base.join("root");
        let mut job = start(
            req(&base.join("dest")),
            tools(script),
            root.clone(),
            egui::Context::default(),
        );
        let evs = drain(&mut job);
        match evs.last() {
            Some(DownloadEvent::Failed(m)) => assert!(m.contains("exit status: 7"), "{m}"),
            other => panic!("{other:?}"),
        }
        let read_pid = |name: &str| -> i32 {
            std::fs::read_to_string(base.join(name))
                .unwrap()
                .trim()
                .parse()
                .unwrap()
        };
        let leader = read_pid("pid");
        let child = read_pid("child");
        assert!(
            !Path::new(&format!("/proc/{leader}")).exists(),
            "leader {leader} was not reaped"
        );
        assert!(gone(child), "sleep {child} still alive");
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
    }

    #[test]
    fn drain_deadline_keeps_queued_files() {
        let base = tdir("queued");
        let n = 3;
        let go = base.join("go");
        let body = format!(
            r#"{FIND}
( while [ ! -e "{go}" ]; do sleep 0.01; done
i=0
while [ $i -lt {n} ]; do
  : > "$H/f$i.opus"
  echo "KHZ|F|$H/f$i.opus"
  i=$((i+1))
done ) &
exit 0"#,
            go = go.display()
        );
        let script = fake(&base, "yt-dlp", &body);
        let root = base.join("root");
        let dest = base.join("dest");
        let gate: CutoffGate = {
            let go = go.clone();
            Box::new(move |rx: &crossbeam_channel::Receiver<(bool, String)>| {
                std::fs::write(&go, b"go").unwrap();
                let t0 = Instant::now();
                while rx.len() < n {
                    assert!(t0.elapsed() < WAIT, "descendant File lines were not queued");
                    std::thread::sleep(Duration::from_millis(1));
                }
            })
        };
        let mut job = start_with_timing(
            req(&dest),
            tools(script),
            root.clone(),
            egui::Context::default(),
            RunOpts {
                stall: STALL_LIMIT,
                exit_drain: Duration::from_millis(20),
                cutoff_gate: Some(gate),
                copy: false,
                copy_gate: None,
                skew: Default::default(),
            },
        );
        let evs = drain(&mut job);
        let files: Vec<PathBuf> = (0..n).map(|i| dest.join(format!("f{i}.opus"))).collect();
        match evs.last() {
            Some(DownloadEvent::Done { files: got }) => {
                assert_eq!(got, &files, "queued File events were dropped");
            }
            other => panic!("{other:?}"),
        }
        for p in &files {
            assert!(has_file(&evs, p), "{p:?} missing from {evs:?}");
        }
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
    }

    #[test]
    fn child_gets_the_proxy_variables() {
        let base = tdir("proxy-env");
        let script = fake(&base, "yt-dlp", r#"echo "$https_proxy $no_proxy""#);
        let env = [
            ("https_proxy", "http://h:1".into()),
            ("no_proxy", "localhost".into()),
        ];
        let child = spawn_child(&tools(script), &[], &env).unwrap();
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.stdout, b"http://h:1 localhost\n");
    }

    #[test]
    fn child_finds_the_plugin_on_the_python_path() {
        let base = tdir("plugin");
        let script = fake(
            &base,
            "yt-dlp",
            r#"cat "${PYTHONPATH##*:}/yt_dlp_plugins/extractor/khz_mailru.py" "${PYTHONPATH##*:}/yt_dlp_plugins/extractor/khz_bilibili.py" "${PYTHONPATH##*:}/yt_dlp_plugins/extractor/khz_links.py" > "$(dirname "$0")/seen""#,
        );
        let root = base.join("root");
        let mut job = start(
            req(&base.join("dest")),
            tools(script),
            root.clone(),
            egui::Context::default(),
        );
        drain(&mut job);
        let want: String = PLUGINS.iter().map(|(_, _, source)| *source).collect();
        assert_eq!(std::fs::read_to_string(base.join("seen")).unwrap(), want);
        assert_eq!(std::fs::read_dir(root).unwrap().count(), 0);
    }

    #[test]
    fn endless_descendant_does_not_block_drain() {
        let base = tdir("endless");
        let body = format!(
            r#"{FIND}
( trap '' PIPE; while :; do echo "noise"; done ) &
echo $! > {b}/pid
: > "$H/a.opus"
echo "KHZ|F|$H/a.opus"
exit 0"#,
            b = base.display()
        );
        let script = fake(&base, "yt-dlp", &body);
        let root = base.join("root");
        let dest = base.join("dest");
        let mut job = start(
            req(&dest),
            tools(script),
            root.clone(),
            egui::Context::default(),
        );
        let t0 = Instant::now();
        let evs = drain(&mut job);
        let took = t0.elapsed();
        assert_eq!(
            evs.last(),
            Some(&DownloadEvent::Done {
                files: vec![dest.join("a.opus")]
            }),
            "{evs:?}"
        );
        assert!(took < WAIT, "{took:?}");
        let pid: i32 = std::fs::read_to_string(base.join("pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(gone(pid), "writer {pid} still alive");
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
    }

    #[test]
    fn cancel_kills_group() {
        let (evs, took, base, root) = cancel_run("cancel", "");
        assert_eq!(evs.last(), Some(&DownloadEvent::Cancelled));
        assert!(took < WAIT, "{took:?}");
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
        let pid: i32 = std::fs::read_to_string(base.join("pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(gone(pid), "sleep {pid} still alive");
    }

    #[test]
    fn cancel_escalates_to_kill() {
        let (evs, took, base, root) = cancel_run("escalate", "trap '' TERM");
        assert_eq!(evs.last(), Some(&DownloadEvent::Cancelled));
        assert!(took >= KILL_AFTER, "{took:?}");
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
        let pid: i32 = std::fs::read_to_string(base.join("pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(gone(pid), "sleep {pid} still alive");
    }

    #[test]
    #[ignore = "network: needs KHZ_DL_URL and a real yt-dlp"]
    fn real_ytdlp_audio() {
        let Ok(url) = std::env::var("KHZ_DL_URL") else {
            return;
        };
        let base = tdir("real");
        let mut r = req(&base.join("dest"));
        r.url = url;
        let mut job = start(
            r,
            Tools::default(),
            base.join("root"),
            egui::Context::default(),
        );
        let evs = drain(&mut job);
        match evs.last() {
            Some(DownloadEvent::Done { files }) => {
                assert_eq!(files.len(), 1, "{evs:?}");
                assert!(files[0].exists());
            }
            other => panic!("{other:?}"),
        }
    }
}
