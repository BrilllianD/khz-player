//! yt-dlp download job. Verified 2026-11-27 with yt-dlp 2026.10.26 (notes in ~/mem khz-player
//! `notes/yt-dlp-output-contract.md`): with `--no-quiet` the `KHZ|T`, `KHZ|P`, `KHZ|S` and
//! `KHZ|F` lines arrive on stdout and only `WARNING:`/`ERROR:` on stderr (both pipes are read).
//! Missing numbers render as `NA`. The streams were rechecked with yt-dlp 2026.12.12.
//! `KHZ|P` carries downloaded, total, estimate, eta and speed; a `WARNING:` or
//! `[download] Got error:` line that mentions `Retrying` becomes `Retrying(text)`.
//! R1 `--no-quiet` is passed because `--print` implies quiet, which hides the retry lines of the
//! media download. R2 `NA` is the only token: nothing added. R3 `--embed-thumbnail` works for
//! Opus with mutagen installed (cover in the `.opus`). R4 a repeated download still prints
//! `KHZ|F`: no `--force-overwrites`. Audio `.opus`, AAC only `.m4a`, video `.mp4`.
//! Postprocessors: ExtractAudio, VideoConvertor (the WAV to FLAC step, reported for every audio
//! download), FixupM4a, Merger, Metadata, EmbedThumbnail, MoveFiles.
//! Sites that yt-dlp lacks come from the yt-dlp plugin `ytdlp_plugin.py`, see `unpack_plugin`.
//!
//! Event order: stdout and stderr are read by two threads, so order holds only within one
//! stream; consumers must tolerate any order between the two.

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crossbeam_channel::RecvTimeoutError;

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

/// The yt-dlp plugin with the extractors of khz-player.
const PLUGIN: &str = include_str!("ytdlp_plugin.py");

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
            (status == "started").then(|| DownloadEvent::Stage(name.to_string()))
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

/// Bytes of the files in `job_dir`, plus their copies in `dest` while yt-dlp moves them there.
fn bytes_on_disk(job_dir: &Path, dest: Option<&Path>) -> u64 {
    let Ok(entries) = std::fs::read_dir(job_dir) else {
        return 0;
    };
    let len = |m: std::io::Result<std::fs::Metadata>| m.map_or(0, |m| m.len());
    entries
        .flatten()
        .map(|e| {
            let copy = dest.map_or(0, |d| len(std::fs::metadata(d.join(e.file_name()))));
            len(e.metadata()) + copy
        })
        .sum()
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
    /// `MoveFiles` is running.
    moving: bool,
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
            moving: false,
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
            Some(DownloadEvent::Stage(name)) => {
                self.moving = name == "MoveFiles";
                self.moved(now);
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
pub fn build_args(req: &Request, job_temp: &Path) -> Vec<OsString> {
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
        "-o",
        "%(title).180B [%(id)s].%(ext)s",
    ].map(OsString::from));
    a.push("-P".into());
    a.push(prefixed("home:", &req.dest));
    a.push("-P".into());
    a.push(prefixed("temp:", job_temp));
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
    start_with_timing(req, tools, temp_root, repaint, stall, EXIT_DRAIN, None)
}

/// Test hook run at the exit-drain cutoff, before draining: lets a test queue lines
/// deterministically at the cutoff.
type CutoffGate = Box<dyn FnOnce(&crossbeam_channel::Receiver<(bool, String)>) + Send>;

struct RunOpts {
    stall: Duration,
    exit_drain: Duration,
    cutoff_gate: Option<CutoffGate>,
}

fn start_with_timing(
    req: Request,
    tools: Tools,
    temp_root: PathBuf,
    repaint: egui::Context,
    stall: Duration,
    exit_drain: Duration,
    cutoff_gate: Option<CutoffGate>,
) -> Job<DownloadEvent> {
    job::spawn("download", repaint, move |sink, cancel| {
        let n = JOB_COUNTER.fetch_add(1, Ordering::Relaxed);
        let job_dir = temp_root.join(format!("job-{}-{}", std::process::id(), n));
        let opts = RunOpts {
            stall,
            exit_drain,
            cutoff_gate,
        };
        let ev = run(&req, &tools, &job_dir, sink, cancel, opts);
        if let Err(e) = std::fs::remove_dir_all(&job_dir)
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
    std::fs::write(package.join("khz_player.py"), PLUGIN)?;
    let mut path = std::env::var_os("PYTHONPATH").unwrap_or_default();
    if !path.is_empty() {
        path.push(":");
    }
    path.push(root);
    Ok(path)
}

/// The job body; returns the terminal event. The caller removes `job_dir`.
fn run(
    req: &Request,
    tools: &Tools,
    job_dir: &Path,
    sink: &Sink<DownloadEvent>,
    cancel: &Cancel,
    mut opts: RunOpts,
) -> DownloadEvent {
    if let Err(e) = std::fs::create_dir_all(job_dir) {
        return DownloadEvent::Failed(format!("cannot create {}: {e}", job_dir.display()));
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

    let mut files: Vec<PathBuf> = Vec::new();
    let mut last_error: Option<String> = None;
    let mut last_stderr: Option<String> = None;
    let mut clock = StallClock::new(Instant::now());
    let mut open = true;
    let mut exited: Option<Instant> = None;
    let mut handle = |from_stderr: bool, raw: String| {
        let line = raw.trim_end_matches(['\r', '\n']);
        let trimmed = line.trim();
        if from_stderr && !trimmed.is_empty() && !trimmed.starts_with("KHZ|") {
            last_stderr = Some(trimmed.to_string());
        }
        if let Some(mut ev) = parse_line(line) {
            if let DownloadEvent::File { path, track } = &mut ev {
                files.push(path.clone());
                *track = Some(tags::read(path));
            }
            sink.send(ev);
        } else if let Some(t) = retry_text(line) {
            sink.send(DownloadEvent::Retrying(t));
        } else if let Some(msg) = trimmed.strip_prefix("ERROR:") {
            last_error = Some(msg.trim().to_string());
        } else {
            tracing::debug!("yt-dlp: {line}");
        }
    };
    loop {
        if cancel.is_set() {
            stop_group(&mut child, pid);
            return DownloadEvent::Cancelled;
        }
        if exited.is_none() {
            match child_exited(pid) {
                Ok(true) => exited = Some(Instant::now() + opts.exit_drain),
                Ok(false) => {}
                Err(e) => {
                    stop_group(&mut child, pid);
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
            let now = Instant::now();
            if now.duration_since(clock.scanned) >= opts.stall / 10 {
                let dest = clock.moving.then_some(req.dest.as_path());
                clock.disk(bytes_on_disk(job_dir, dest), now);
            }
            if clock.stalled(opts.stall, now) {
                stop_group(&mut child, pid);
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
                    clock.line(&raw, Instant::now());
                    handle(from_stderr, raw);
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
            Ok((from_stderr, raw)) => handle(from_stderr, raw),
            Err(_) => break,
        }
    }
    let st = match child.wait() {
        Ok(st) => st,
        Err(e) => return DownloadEvent::Failed(format!("cannot wait for yt-dlp: {e}")),
    };
    if st.success() {
        DownloadEvent::Done { files }
    } else {
        DownloadEvent::Failed(failure_cause(
            last_error.as_deref(),
            last_stderr.as_deref(),
            &format!("yt-dlp exited with {st}"),
        ))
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
    let deadline = Instant::now() + Duration::from_secs(2);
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

    fn drain(job: &mut Job<DownloadEvent>) -> Vec<DownloadEvent> {
        let start = Instant::now();
        let mut out = Vec::new();
        while !job.is_finished() {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "job did not finish"
            );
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
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
                Err(_) => return true,
                Ok(s) if s.rsplit(") ").next().is_some_and(|r| r.starts_with('Z')) => return true,
                Ok(_) => std::thread::sleep(Duration::from_millis(20)),
            }
        }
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

        // Stage, finished stage, title and file restart; `MoveFiles` is remembered.
        for l in [
            "KHZ|S|Merger|started",
            "KHZ|S|Merger|finished",
            "KHZ|T|x",
            "KHZ|F|/d/a.opus",
        ] {
            let (s, c) = since(&[(1, retry), (2, l)]);
            assert_eq!((s, c.retrying, c.reason, c.moving), (2, false, None, false));
        }
        let moving = (1, "KHZ|S|MoveFiles|started");
        assert!(since(&[moving]).1.moving);
        assert!(!since(&[moving, (2, "KHZ|S|Metadata|started")]).1.moving);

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
        assert!(a.windows(2).any(|w| w == ["-P", "home:/d/out"]));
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
        let soon = Duration::from_secs(2);

        let pid_file = base.join("hung.pid");
        let body = format!("sleep 30 & echo $! > {}; wait", pid_file.display());
        let hung = tools(fake(&base, "hung", &body));
        let t = Instant::now();
        // Long enough for the script to write the pid on a loaded machine.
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
        let body = format!("echo 1.2.3; sleep 30 & echo $! > {}", pid_file.display());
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
        let soon = Duration::from_secs(2);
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
        let body = format!("sleep 30 & echo $! > {}; wait", pid_file.display());
        let tool = tools(fake(&base, "yt-dlp", &body));
        let groups = ProbeGroups::default();

        let (tx, rx) = crossbeam_channel::bounded(1);
        let (closing, written) = (groups.clone(), pid_file.clone());
        std::thread::spawn(move || {
            let probing = closing.clone();
            AFTER_SPAWN.set(Some(Box::new(move |_| {
                let deadline = Instant::now() + Duration::from_secs(2);
                while !std::fs::read_to_string(&written).is_ok_and(|s| s.ends_with('\n')) {
                    assert!(Instant::now() < deadline, "the tool wrote no pid");
                    std::thread::sleep(Duration::from_millis(10));
                }
                closing.close();
            })));
            tx.send(probe(Tool::Ytdlp, &tool, PROBE_LIMIT, &probing))
        });
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(4)),
            Ok(Err("quitting".into()))
        );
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
        while evs.is_empty() {
            assert!(t0.elapsed() < Duration::from_secs(10));
            for p in job.poll() {
                if let Poll::Event(e) = p {
                    evs.push(e);
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(evs[0], DownloadEvent::Title("x".into()));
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
    fn cancel_then_wait_kills_group_within_bound() {
        let (mut job, _evs, base, root) = started_job("quitwait", "trap '' TERM");
        let t = Instant::now();
        job.cancel();
        assert!(
            job.wait_finished(QUIT_WAIT),
            "job did not stop within {QUIT_WAIT:?}"
        );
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
            "{FIND}\nsleep 30 >&2 &\necho $! > {b}/pid\necho \"KHZ|F|$H/a.opus\"\nexit 0",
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
        assert!(took < Duration::from_secs(2), "{took:?}");
        let pid: i32 = std::fs::read_to_string(base.join("pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(gone(pid), "sleep {pid} still alive");
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
    }

    #[test]
    fn stall_limit_fails_silent_child() {
        let base = tdir("stall");
        let body = format!("sleep 60 &\necho $! > {b}/pid\nwait", b = base.display());
        let script = fake(&base, "yt-dlp", &body);
        let root = base.join("root");
        let mut job = start_with(
            req(&base.join("dest")),
            tools(script),
            root.clone(),
            egui::Context::default(),
            Duration::from_millis(300),
        );
        let t0 = Instant::now();
        let evs = drain(&mut job);
        let took = t0.elapsed();
        match evs.last() {
            Some(DownloadEvent::Failed(m)) => assert!(m.contains("no progress"), "{m}"),
            other => panic!("{other:?}"),
        }
        assert!(
            took < Duration::from_millis(300) + KILL_AFTER + Duration::from_secs(1),
            "{took:?}"
        );
        let pid: i32 = std::fs::read_to_string(base.join("pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(gone(pid), "sleep {pid} still alive");
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
    }

    #[test]
    fn key_check_done_keeps_every_file() {
        let body = format!(
            r#"{FIND}
: > "$H/a.opus"
echo "KHZ|F|$H/a.opus"
: > "$H/b.opus"
echo "KHZ|F|$H/b.opus"
(sleep 0.1; echo "KHZ|F|$H/c.opus") &
exit 0"#
        );
        let (evs, base, root) = run_fake("keycheck-files", &body);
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
i=0
while [ $i -lt 8 ]; do
echo "KHZ|P|$((50+i))|100|NA|3|1000" >&2
sleep 0.1
i=$((i+1))
done
echo "KHZ|F|$H/a.opus"
exit 0"#
        );
        let script = fake(&base, "yt-dlp", &body);
        let root = base.join("root");
        let mut job = start_with(
            req(&base.join("dest")),
            tools(script),
            root,
            egui::Context::default(),
            Duration::from_millis(300),
        );
        let evs = drain(&mut job);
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
        let body = "i=0
while [ $i -lt 150 ]; do
echo '[download] Got error: Read timed out. Retrying (1/10)...'
sleep 0.02
i=$((i+1))
done";
        let script = fake(&base, "yt-dlp", body);
        let mut job = start_with(
            req(&base.join("dest")),
            tools(script),
            base.join("root"),
            egui::Context::default(),
            Duration::from_millis(500),
        );
        let evs = drain(&mut job);
        assert_eq!(
            evs.last(),
            Some(&DownloadEvent::Failed(
                "no progress from yt-dlp for 500ms: \
                 [download] Got error: Read timed out. Retrying (1/10)..."
                    .into()
            ))
        );
    }

    /// A job for the fake `body` under `base`, with a short stall limit.
    fn stall_job(base: &Path, body: &str, limit: Duration) -> Job<DownloadEvent> {
        let script = fake(base, "yt-dlp", body);
        start_with(
            req(&base.join("dest")),
            tools(script),
            base.join("root"),
            egui::Context::default(),
            limit,
        )
    }

    #[test]
    fn key_check_endless_retries_end_with_reason() {
        const LIMIT: Duration = Duration::from_millis(500);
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
        let t0 = Instant::now();
        let mut job = stall_job(&base, &body, LIMIT);
        let evs = drain(&mut job);
        let took = t0.elapsed();
        match evs.last() {
            Some(DownloadEvent::Failed(m)) => {
                assert!(m.contains("no progress"), "{m}");
                assert!(m.contains("Read timed out"), "{m}");
            }
            other => panic!("{other:?}"),
        }
        assert!(
            evs.iter().any(|e| matches!(e, DownloadEvent::Retrying(_))),
            "{evs:?}"
        );
        assert!(
            took < LIMIT + KILL_AFTER + Duration::from_secs(2),
            "{took:?}"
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
        const LIMIT: Duration = Duration::from_millis(500);
        let base = tdir("keycheck-growth");
        let body = format!(
            r#"{FIND}
i=0
while [ $i -lt 15 ]; do
echo "KHZ|P|$((50+i))|100|NA|3|1000"
echo '[download] Got error: Read timed out. Retrying (1/10)...'
sleep 0.1
i=$((i+1))
done
echo "KHZ|F|$H/a.opus"
exit 0"#
        );
        let t0 = Instant::now();
        let mut job = stall_job(&base, &body, LIMIT);
        let evs = drain(&mut job);
        let took = t0.elapsed();
        assert_eq!(
            evs.last(),
            Some(&DownloadEvent::Done {
                files: vec![base.join("dest").join("a.opus")]
            }),
            "{evs:?}"
        );
        assert!(took >= LIMIT * 2, "{took:?}");
    }

    #[test]
    fn key_check_silent_work_on_disk_is_never_killed() {
        let base = tdir("keycheck-disk");
        let body = format!(
            r#"{FIND}
grow() {{
i=0
while [ $i -lt 12 ]; do
printf x >> "$1"
sleep 0.1
i=$((i+1))
done
}}
echo '[download] Got error: Read timed out. Retrying (1/10)...'
grow "$T/a.opus"
echo 'KHZ|S|MoveFiles|started'
grow "$H/a.opus"
echo "KHZ|F|$H/a.opus"
exit 0"#
        );
        let mut job = stall_job(&base, &body, Duration::from_millis(500));
        let evs = drain(&mut job);
        assert_eq!(
            evs.last(),
            Some(&DownloadEvent::Done {
                files: vec![base.join("dest").join("a.opus")]
            }),
            "{evs:?}"
        );
    }

    #[test]
    fn exit_status_reported_and_leader_reaped() {
        let base = tdir("reap");
        let body = format!(
            r#"{FIND}
echo $$ > {b}/pid
sleep 30 >&2 &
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
                    assert!(
                        t0.elapsed() < Duration::from_secs(5),
                        "descendant File lines were not queued"
                    );
                    std::thread::sleep(Duration::from_millis(1));
                }
            })
        };
        let mut job = start_with_timing(
            req(&dest),
            tools(script),
            root.clone(),
            egui::Context::default(),
            STALL_LIMIT,
            Duration::from_millis(20),
            Some(gate),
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
            r#"cat "${PYTHONPATH##*:}/yt_dlp_plugins/extractor/khz_player.py" > "$(dirname "$0")/seen""#,
        );
        let root = base.join("root");
        let mut job = start(
            req(&base.join("dest")),
            tools(script),
            root.clone(),
            egui::Context::default(),
        );
        drain(&mut job);
        assert_eq!(std::fs::read_to_string(base.join("seen")).unwrap(), PLUGIN);
        assert_eq!(std::fs::read_dir(root).unwrap().count(), 0);
    }

    #[test]
    fn endless_descendant_does_not_block_drain() {
        let base = tdir("endless");
        let body = format!(
            r#"{FIND}
( while :; do echo "noise"; done ) &
echo $! > {b}/pid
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
        assert!(took < Duration::from_secs(3), "{took:?}");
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
        assert!(took < Duration::from_secs(2), "{took:?}");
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
