//! Follows the system default sink. A background `sink-watch` thread polls the
//! pulse server for its default sink name; `Follow` decides when the app must
//! reopen the output on it. Only "System default" (`cfg.output_device` None)
//! follows: a named device, video playback and an in-flight reopen never do.
//! The first observation is compared with the sink the output opened, so a
//! default that changed in between reopens once; with that sink unknown it is
//! only recorded.

use std::ffi::CStr;
use std::future::Future;
use std::io;
use std::net::Shutdown;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::Receiver;
use pulseaudio::protocol::ServerInfo;
use pulseaudio::{Client, ClientError, cookie_path_from_env, socket_path_from_env};

/// How often the watcher asks the server for the default sink.
pub const POLL_INTERVAL: Duration = Duration::from_secs(1);

/// How long a failed connect or `server_info` call stops the watcher from
/// trying again.
const RETRY_DELAY: Duration = Duration::from_secs(30);

/// How long the whole connect handshake may take.
pub(super) const CONNECT_TIMEOUT: Duration = Duration::from_secs(1);

/// How long a `server_info` call may take.
pub(super) const INFO_TIMEOUT: Duration = Duration::from_secs(1);

/// Why following is off this frame; every field except `system_default` names
/// something that owns the output.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Gate {
    /// `cfg.output_device` is None.
    pub system_default: bool,
    /// `Backend::Video`: mpv owns playback.
    pub video_owns: bool,
    /// Filled by `AudioHandle::follow_sink`: the output is lost or reopening.
    pub reopening: bool,
}

/// The follow decision: which default sink name a reopen was last acted on.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Follow {
    acted: Option<String>,
}

impl Follow {
    /// True when the app must reopen the output now.
    pub fn step(&mut self, seen: Option<&str>, opened: Option<&str>, gate: Gate) -> bool {
        let Some(seen) = seen else {
            return false;
        };
        // The first observation counts as a change from the sink the output
        // opened: the default may have changed since the output opened.
        self.acted
            .get_or_insert_with(|| opened.unwrap_or(seen).to_owned());
        if opened == Some(seen) {
            // The stream is already there, whatever reopened it.
            self.acted = Some(seen.to_owned());
            return false;
        }
        if self.acted.as_deref() == Some(seen) {
            return false;
        }
        if !gate.system_default || gate.video_owns || gate.reopening {
            // Keep `acted` as it is: the change fires once the gate opens.
            return false;
        }
        self.acted = Some(seen.to_owned());
        true
    }
}

/// Polls the default sink name on a `sink-watch` thread while active.
pub struct SinkWatch {
    active: Arc<AtomicBool>,
    rx: Receiver<Option<String>>,
    latest: Option<String>,
    /// Watcher loop iterations started, so tests can wait them out.
    #[cfg(test)]
    turns: Arc<std::sync::atomic::AtomicUsize>,
}

impl SinkWatch {
    /// Starts the real pulse poller; the thread idles until `set_active(true)`.
    pub fn spawn(repaint: egui::Context) -> SinkWatch {
        Self::spawn_with(repaint, POLL_INTERVAL, pulse_query())
    }

    /// A watcher with no thread; `latest()` always answers None.
    #[cfg(test)]
    pub(crate) fn inert() -> SinkWatch {
        let (tx, rx) = crossbeam_channel::unbounded();
        drop(tx);
        Self {
            active: Arc::new(AtomicBool::new(false)),
            rx,
            latest: None,
            turns: Arc::default(),
        }
    }

    fn spawn_with<Q>(repaint: egui::Context, interval: Duration, mut query: Q) -> SinkWatch
    where
        Q: FnMut() -> Option<String> + Send + 'static,
    {
        let active = Arc::new(AtomicBool::new(false));
        let (tx, rx) = crossbeam_channel::unbounded();
        let thread_active = Arc::clone(&active);
        #[cfg(test)]
        let turns = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        #[cfg(test)]
        let thread_turns = Arc::clone(&turns);
        let spawned = thread::Builder::new()
            .name("sink-watch".into())
            .spawn(move || {
                let mut last: Option<String> = None;
                while Arc::strong_count(&thread_active) > 1 {
                    #[cfg(test)]
                    thread_turns.fetch_add(1, Ordering::AcqRel);
                    if !thread_active.load(Ordering::Acquire) {
                        // Forget the last answer so reactivation reports it again.
                        last = None;
                        thread::sleep(interval);
                        continue;
                    }
                    let seen = query();
                    if last != seen {
                        last = seen.clone();
                        if tx.send(seen).is_err() {
                            return;
                        }
                        repaint.request_repaint();
                    }
                    thread::sleep(interval);
                }
            });
        if let Err(e) = spawned {
            tracing::warn!("sink-watch thread did not start, default sink is not followed: {e}");
        }
        Self {
            active,
            rx,
            latest: None,
            #[cfg(test)]
            turns,
        }
    }

    pub fn set_active(&self, on: bool) {
        self.active.store(on, Ordering::Release);
    }

    /// Drains the channel, keeps the last value; the latest default sink name.
    pub fn latest(&mut self) -> Option<&str> {
        for value in self.rx.try_iter() {
            self.latest = value;
        }
        self.latest.as_deref()
    }
}

/// Shuts its socket when dropped. The pulseaudio crate's reactor thread exits
/// only on socket EOF, not when its `Client` is dropped.
pub(super) struct Closer(pub(super) UnixStream);

impl Drop for Closer {
    fn drop(&mut self) {
        let _ = self.0.shutdown(Shutdown::Both);
    }
}

/// A pulse client that ends its reactor thread when dropped: `_closer` shuts
/// the socket, the reactor reads EOF and exits.
struct PulseConn {
    client: Client,
    _closer: Closer,
}

/// `UnixStream::connect` that never waits: a server whose accept queue is full
/// fails it at once (EAGAIN), where the blocking call would wait for room.
pub(super) fn connect_nonblocking(path: &Path) -> io::Result<UnixStream> {
    // SAFETY: all zeroes is a valid `sockaddr_un`.
    let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
    let bytes = path.as_os_str().as_bytes();
    // The last byte of `sun_path` stays zero and ends the path, so a NUL inside
    // it would cut it short and name another socket.
    if bytes.len() >= addr.sun_path.len() || bytes.contains(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    for (to, &from) in addr.sun_path.iter_mut().zip(bytes) {
        *to = from as libc::c_char;
    }
    let kind = libc::SOCK_STREAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC;
    // SAFETY: `socket` takes no pointers.
    let fd = unsafe { libc::socket(libc::AF_UNIX, kind, 0) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `fd` is a new descriptor that nothing else owns.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    // SAFETY: `addr` is initialised and the length passed is its own size.
    let connected = unsafe {
        libc::connect(
            fd.as_raw_fd(),
            (&raw const addr).cast(),
            size_of::<libc::sockaddr_un>() as libc::socklen_t,
        )
    };
    if connected < 0 {
        return Err(io::Error::last_os_error());
    }
    let socket = UnixStream::from(fd);
    socket.set_nonblocking(false)?;
    Ok(socket)
}

/// Runs the blocking `handshake` on `socket`, shutting the socket down if it is
/// still running after `limit`; the result is then `TimedOut`. A per-read
/// timeout would not do: a server that trickles its reply restarts it each time.
pub(super) fn with_deadline<T>(
    socket: &UnixStream,
    limit: Duration,
    handshake: impl FnOnce() -> Result<T, ClientError>,
) -> Result<T, ClientError> {
    let watched = socket.try_clone()?;
    let (done, wait) = crossbeam_channel::bounded::<()>(0);
    let watchdog = thread::Builder::new()
        .name("sink-watch-deadline".into())
        .spawn(move || {
            let expired = matches!(
                wait.recv_timeout(limit),
                Err(crossbeam_channel::RecvTimeoutError::Timeout)
            );
            if expired {
                let _ = watched.shutdown(Shutdown::Both);
            }
            expired
        })?;
    let result = handshake();
    drop(done);
    if watchdog.join().unwrap_or(true) {
        return Err(ClientError::Io(io::ErrorKind::TimedOut.into()));
    }
    result
}

/// `Client::from_env` on the socket at `path`, without waiting for a place in
/// the accept queue and with `limit` for the whole handshake.
fn connect_bounded(
    name: &CStr,
    path: &Path,
    cookie: Option<Vec<u8>>,
    limit: Duration,
) -> Result<PulseConn, ClientError> {
    let socket = connect_nonblocking(path)?;
    let closer = Closer(socket.try_clone()?);
    let client = with_deadline(&closer.0, limit, || Client::new_unix(name, socket, cookie))?;
    Ok(PulseConn {
        client,
        _closer: closer,
    })
}

/// `connect_bounded` to the server the environment names.
fn connect_from_env(name: &CStr) -> Result<PulseConn, ClientError> {
    let path = socket_path_from_env().ok_or(ClientError::ServerUnavailable)?;
    let cookie = cookie_path_from_env().and_then(|p| std::fs::read(p).ok());
    connect_bounded(name, &path, cookie, CONNECT_TIMEOUT)
}

/// Runs `fut` to completion, giving up with `TimedOut` after `limit`.
fn bounded<T>(
    fut: impl Future<Output = Result<T, ClientError>>,
    limit: Duration,
) -> Result<T, ClientError> {
    async_io::block_on(futures_lite::future::or(fut, async move {
        async_io::Timer::after(limit).await;
        Err(ClientError::Io(io::ErrorKind::TimedOut.into()))
    }))
}

/// Asks one owned pulse client for the server's default sink name. Without a
/// pulse socket, or for 30 s after a failed connect or `server_info` call, it
/// answers None.
fn pulse_query() -> impl FnMut() -> Option<String> + Send {
    pulse_query_with(
        || socket_path_from_env().is_some(),
        || connect_from_env(c"khz-player-sink-watch"),
        |conn: &PulseConn| bounded(conn.client.server_info(), INFO_TIMEOUT),
        RETRY_DELAY,
    )
}

/// `pulse_query` with its environment calls injected, so tests can drive a
/// server that accepts connections but fails `server_info`.
fn pulse_query_with<C, Socket, Connect, Info>(
    mut socket: Socket,
    mut connect: Connect,
    mut server_info: Info,
    retry: Duration,
) -> impl FnMut() -> Option<String> + Send
where
    C: Send,
    Socket: FnMut() -> bool + Send,
    Connect: FnMut() -> Result<C, ClientError> + Send,
    Info: FnMut(&C) -> Result<ServerInfo, ClientError> + Send,
{
    let mut client: Option<C> = None;
    let mut retry_at: Option<Instant> = None;
    move || {
        let now = Instant::now();
        if retry_at.is_some_and(|at| now < at) {
            return None;
        }
        if client.is_none() {
            if !socket() {
                return None;
            }
            match connect() {
                Ok(c) => client = Some(c),
                Err(e) => {
                    retry_at = Some(now + retry);
                    tracing::debug!("pulse client: {e}");
                    return None;
                }
            }
        }
        let c = client.as_ref()?;
        match server_info(c) {
            Ok(info) => info
                .default_sink_name
                .and_then(|name| name.to_str().ok().map(str::to_owned)),
            Err(e) => {
                // The connection is gone: reconnect after the backoff.
                client = None;
                retry_at = Some(now + retry);
                tracing::debug!("pulse server info: {e}");
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future;
    use std::io::{Read, Write};
    use std::os::unix::net::UnixListener;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn watch_sends_only_changes() {
        let script = ["A", "A", "A", "B"];
        let mut i = 0;
        let query = move || {
            let name = script.get(i).copied().unwrap_or("B");
            i += 1;
            Some(name.to_owned())
        };
        let watch =
            SinkWatch::spawn_with(egui::Context::default(), Duration::from_millis(5), query);
        watch.set_active(true);

        let mut got = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let value = watch.rx.recv_timeout(left).expect("no B within 5 s");
            got.push(value.clone());
            if value.as_deref() == Some("B") {
                break;
            }
        }
        thread::sleep(Duration::from_millis(50));
        got.extend(watch.rx.try_iter());

        assert_eq!(got, [Some("A".to_owned()), Some("B".to_owned())]);
    }

    #[test]
    fn watch_idle_while_inactive() {
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        let query = move || {
            counter.fetch_add(1, Ordering::Relaxed);
            Some("A".to_owned())
        };
        let mut watch =
            SinkWatch::spawn_with(egui::Context::default(), Duration::from_millis(5), query);

        // The thread starts inactive.
        thread::sleep(Duration::from_millis(20));
        assert_eq!(calls.load(Ordering::Relaxed), 0);
        assert!(watch.latest().is_none());

        watch.set_active(true);
        let deadline = Instant::now() + Duration::from_secs(1);
        while calls.load(Ordering::Relaxed) == 0 {
            assert!(Instant::now() < deadline, "the watcher never polled");
            thread::sleep(Duration::from_millis(1));
        }

        watch.set_active(false);
        let off = calls.load(Ordering::Relaxed);
        // Once a third iteration starts, two have run entirely while inactive.
        let turn = watch.turns.load(Ordering::Acquire);
        let deadline = Instant::now() + Duration::from_secs(5);
        while watch.turns.load(Ordering::Acquire) < turn + 3 {
            assert!(Instant::now() < deadline, "the watcher stopped looping");
            thread::sleep(Duration::from_millis(1));
        }
        // At most the query already started when the watcher was switched off.
        let after = calls.load(Ordering::Relaxed);
        assert!(
            after <= off + 1,
            "polled while inactive: {off} then {after}"
        );
    }

    #[test]
    fn server_info_error_backs_off() {
        let connects = Arc::new(AtomicUsize::new(0));
        let infos = Arc::new(AtomicUsize::new(0));
        let connect_count = Arc::clone(&connects);
        let info_count = Arc::clone(&infos);
        let mut query = pulse_query_with(
            || true,
            move || {
                connect_count.fetch_add(1, Ordering::Relaxed);
                Ok(())
            },
            move |_client: &()| {
                info_count.fetch_add(1, Ordering::Relaxed);
                Err(ClientError::Disconnected)
            },
            RETRY_DELAY,
        );

        assert_eq!(query(), None);
        assert_eq!(infos.load(Ordering::Relaxed), 1);
        // A server that accepts connections but fails GetServerInfo is not
        // handshaken again while the backoff runs.
        assert_eq!(query(), None);
        assert_eq!(query(), None);
        assert_eq!(infos.load(Ordering::Relaxed), 1);
        assert_eq!(connects.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn closer_shutdown_ends_the_peer_read() {
        let (a, mut b) = UnixStream::pair().expect("socket pair");
        // A second handle keeps the socket open, as the client's own does.
        let _keep = a.try_clone().expect("clone");
        drop(Closer(a));
        b.set_read_timeout(Some(Duration::from_secs(1)))
            .expect("read timeout");
        assert_eq!(b.read(&mut [0u8; 8]).expect("no EOF within 1 s"), 0);
    }

    /// A listening socket in its own temporary directory.
    fn listener(name: &str) -> (std::path::PathBuf, UnixListener) {
        let path = crate::config::test_dir(name).join("native");
        let listener = UnixListener::bind(&path).expect("bind");
        (path, listener)
    }

    /// The handshake limit `connect_within` passes.
    const TEST_LIMIT: Duration = Duration::from_millis(500);

    /// Connects on another thread; fails the test if that takes over `within`.
    fn connect_within(path: &Path, within: Duration) -> Result<PulseConn, ClientError> {
        connect_timed(path, within).0
    }

    /// Like `connect_within`, plus the time `connect_bounded` took, measured
    /// on the worker so thread start-up and delivery do not count.
    fn connect_timed(path: &Path, within: Duration) -> (Result<PulseConn, ClientError>, Duration) {
        let (tx, rx) = crossbeam_channel::bounded(1);
        let path = path.to_owned();
        thread::spawn(move || {
            let started = Instant::now();
            let got = connect_bounded(c"test", &path, None, TEST_LIMIT);
            let _ = tx.send((got, started.elapsed()));
        });
        rx.recv_timeout(within).expect("still connecting")
    }

    #[test]
    fn full_accept_queue_fails_the_connect_at_once() {
        let (path, listener) = listener("sink-full-queue");
        // A backlog of zero holds one connection that nobody accepts.
        // SAFETY: `listen` takes no pointers and the descriptor is open.
        assert_eq!(unsafe { libc::listen(listener.as_raw_fd(), 0) }, 0);
        let _queued = UnixStream::connect(&path).expect("first connect");

        let got = connect_within(&path, Duration::from_secs(2)).map(drop);
        assert!(
            matches!(&got, Err(ClientError::Io(e)) if e.kind() == io::ErrorKind::WouldBlock),
            "{got:?}"
        );
    }

    #[test]
    fn trickled_reply_ends_the_handshake_at_the_deadline() {
        let (path, listener) = listener("sink-trickle");
        thread::spawn(move || {
            let (mut peer, _) = listener.accept().expect("accept");
            // Each byte arrives well within the limit; the reply never does.
            while peer.write_all(&[0]).is_ok() {
                thread::sleep(Duration::from_millis(200));
            }
        });

        let (got, took) = connect_timed(&path, Duration::from_secs(2));
        let got = got.map(drop);
        assert!(
            matches!(&got, Err(ClientError::Io(e)) if e.kind() == io::ErrorKind::TimedOut),
            "{got:?}"
        );
        // The allowance is for scheduling only.
        let bound = TEST_LIMIT + Duration::from_millis(250);
        assert!(took <= bound, "timed out after {took:?}, bound {bound:?}");
    }

    #[test]
    fn nul_byte_in_the_socket_path_is_rejected() {
        let (path, _listener) = listener("sink-nul");
        // The kernel would stop at the NUL and reach the listener.
        let mut malformed = path.into_os_string();
        malformed.push("\0other");
        // Short enough that only the NUL check can refuse it.
        assert!(
            malformed.len() < 108,
            "fixture path too long: {malformed:?}"
        );

        let got = connect_nonblocking(Path::new(&malformed)).map(drop);
        assert!(
            matches!(&got, Err(e) if e.kind() == io::ErrorKind::InvalidInput),
            "{got:?}"
        );
    }

    #[test]
    fn bounded_returns_the_answer() {
        let got = bounded(future::ready(Ok(7)), Duration::from_secs(1));
        assert!(matches!(got, Ok(7)), "{got:?}");
    }

    #[test]
    fn info_that_never_answers_returns_within_bound() {
        let (tx, rx) = crossbeam_channel::bounded(1);
        thread::spawn(move || {
            let never = future::pending::<Result<(), ClientError>>();
            let _ = tx.send(bounded(never, Duration::from_millis(200)));
        });
        let got = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("still waiting after 2 s");
        assert!(
            matches!(&got, Err(ClientError::Io(e)) if e.kind() == io::ErrorKind::TimedOut),
            "{got:?}"
        );
    }

    /// A connection that counts its drops.
    struct Counted(Arc<AtomicUsize>);

    impl Drop for Counted {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[test]
    fn each_failed_cycle_drops_its_connection() {
        let connects = Arc::new(AtomicUsize::new(0));
        let drops = Arc::new(AtomicUsize::new(0));
        let connect_count = Arc::clone(&connects);
        let drop_count = Arc::clone(&drops);
        let mut query = pulse_query_with(
            || true,
            move || {
                connect_count.fetch_add(1, Ordering::Relaxed);
                Ok(Counted(Arc::clone(&drop_count)))
            },
            |_client: &Counted| Err(ClientError::Disconnected),
            Duration::ZERO,
        );

        for _ in 0..5 {
            assert_eq!(query(), None);
        }
        assert_eq!(connects.load(Ordering::Relaxed), 5);
        assert_eq!(drops.load(Ordering::Relaxed), 5);
    }

    #[test]
    fn info_timeout_backs_off() {
        let connects = Arc::new(AtomicUsize::new(0));
        let connect_count = Arc::clone(&connects);
        let mut query = pulse_query_with(
            || true,
            move || {
                connect_count.fetch_add(1, Ordering::Relaxed);
                Ok(())
            },
            |_client: &()| bounded(future::pending(), Duration::from_millis(50)),
            RETRY_DELAY,
        );

        assert_eq!(query(), None);
        assert_eq!(query(), None);
        assert_eq!(connects.load(Ordering::Relaxed), 1);
    }

    /// Following is allowed: System default, no video, nothing reopening.
    const OPEN: Gate = Gate {
        system_default: true,
        video_owns: false,
        reopening: false,
    };

    /// A `Follow` whose first observation was `acted`.
    fn primed(acted: Option<&str>) -> Follow {
        let mut follow = Follow::default();
        if let Some(acted) = acted {
            assert!(!follow.step(Some(acted), Some(acted), OPEN));
        }
        follow
    }

    #[test]
    fn follow_first_observation_is_compared_with_the_opened_sink() {
        let mut follow = Follow::default();
        assert!(!follow.step(Some("A"), None, OPEN), "no opened sink");
        assert!(!follow.step(Some("A"), None, OPEN), "no opened sink, again");

        let mut follow = Follow::default();
        assert!(follow.step(Some("A"), Some("B"), OPEN), "another sink");
        assert!(!follow.step(Some("A"), Some("B"), OPEN), "the same pair");

        let mut follow = Follow::default();
        let video = Gate {
            video_owns: true,
            ..OPEN
        };
        assert!(!follow.step(Some("A"), Some("B"), video), "video owns");
        assert!(follow.step(Some("A"), Some("B"), OPEN), "the gate opened");
    }

    #[test]
    fn follow_table() {
        #[allow(clippy::type_complexity)]
        let rows: Vec<(
            &str,
            Option<&str>,
            Option<&str>,
            Option<&str>,
            Gate,
            bool,
            Option<&str>,
        )> = vec![
            (
                "seen None keeps acted",
                Some("A"),
                None,
                Some("A"),
                OPEN,
                false,
                Some("A"),
            ),
            (
                "unchanged name",
                Some("A"),
                Some("A"),
                Some("B"),
                OPEN,
                false,
                Some("A"),
            ),
            (
                "changed name with open gate",
                Some("A"),
                Some("B"),
                Some("A"),
                OPEN,
                true,
                Some("B"),
            ),
            (
                "changed name with opened == seen",
                Some("A"),
                Some("B"),
                Some("B"),
                OPEN,
                false,
                Some("B"),
            ),
            (
                "changed name, not System default",
                Some("A"),
                Some("B"),
                Some("A"),
                Gate {
                    system_default: false,
                    ..OPEN
                },
                false,
                Some("A"),
            ),
            (
                "changed name, video owns",
                Some("A"),
                Some("B"),
                Some("A"),
                Gate {
                    video_owns: true,
                    ..OPEN
                },
                false,
                Some("A"),
            ),
            (
                "changed name, reopening",
                Some("A"),
                Some("B"),
                Some("A"),
                Gate {
                    reopening: true,
                    ..OPEN
                },
                false,
                Some("A"),
            ),
            (
                "changed name, no opened sink",
                Some("A"),
                Some("B"),
                None,
                OPEN,
                true,
                Some("B"),
            ),
        ];

        for (name, acted_before, seen, opened, gate, expect_reopen, acted_after) in rows {
            let mut follow = primed(acted_before);
            assert_eq!(
                follow.step(seen, opened, gate),
                expect_reopen,
                "{name}: first step"
            );
            assert!(!follow.step(seen, opened, gate), "{name}: second step");
            assert_eq!(follow.acted.as_deref(), acted_after, "{name}: acted");
        }
    }

    #[test]
    fn follow_fires_after_gate_opens() {
        let mut follow = primed(Some("A"));
        let video = Gate {
            video_owns: true,
            ..OPEN
        };
        assert!(!follow.step(Some("B"), Some("A"), video));
        assert!(follow.step(Some("B"), Some("A"), OPEN));
        assert!(!follow.step(Some("B"), Some("A"), OPEN));
    }
}
