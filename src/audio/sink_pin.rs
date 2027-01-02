//! Keeps the stream of a named output on its sink. When the default sink
//! changes, the sound server takes a stream opened on the default along with
//! it; a `sink-pin` thread watches the server's events and moves our stream
//! back until it stays. A stream the user moved in a mixer is left alone. Any
//! pulse error ends the thread, and playback is then as without it.

use std::ffi::{CStr, CString};
use std::io::{self, BufRead, BufReader};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use pulseaudio::protocol::{
    self, Command, CommandReply, Prop, Props, ProtocolError, SubscriptionMask,
};
use pulseaudio::{ClientError, cookie_path_from_env, socket_path_from_env};

use super::sink_watch::{
    CONNECT_TIMEOUT, Closer, INFO_TIMEOUT, connect_nonblocking, with_deadline,
};

/// How long our stream has to keep its sink, under the same default, before
/// that counts as settled. Events about anything else do not restart it.
const SETTLE: Duration = Duration::from_millis(500);

/// Moves per default change before the pin gives up.
const MAX_MOVES: u8 = 5;

/// What the thread knows about our stream.
struct Pin {
    /// The sink the output was opened on.
    want: String,
    /// The stream was seen on `want` and no mixer has taken it away since.
    home: bool,
    /// Moves sent since `want` was last the default.
    moves: u8,
}

/// What the thread does after a look.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Next {
    /// Wait for the next event.
    Wait,
    /// Wait for the next event or until settled.
    Settle,
    /// Move the stream to `want`.
    Move,
    /// The stream stays, or cannot be made to: end.
    Done,
}

impl Pin {
    fn new(want: String) -> Pin {
        Pin {
            want,
            home: false,
            moves: 0,
        }
    }

    /// `sink` carries our stream and `default` is the default sink, None when
    /// unknown. `settled`: neither changed for `SETTLE`.
    fn step(&mut self, sink: Option<&str>, default: Option<&str>, settled: bool) -> Next {
        let want = Some(self.want.as_str());
        let on_want = sink == want;
        if on_want {
            self.home = true;
        }
        if default == want || default.is_none() {
            self.moves = 0;
            if on_want || !self.home {
                return Next::Wait;
            }
            return self.gone(settled);
        }
        if on_want {
            // A move while another sink is the default is what pins the stream.
            return if self.moves == 0 {
                self.moves = 1;
                Next::Move
            } else if settled {
                Next::Done
            } else {
                Next::Settle
            };
        }
        if !self.home {
            return Next::Wait;
        }
        if sink == default {
            return if self.moves < MAX_MOVES {
                self.moves += 1;
                Next::Move
            } else {
                Next::Done
            };
        }
        self.gone(settled)
    }

    /// The stream is somewhere the default did not take it: it counts as moved
    /// by the user once that has lasted.
    fn gone(&mut self, settled: bool) -> Next {
        if settled {
            self.home = false;
            Next::Wait
        } else {
            Next::Settle
        }
    }

    fn move_failed(&mut self) {
        self.home = false;
        self.moves = 0;
    }
}

/// A blocking protocol connection. The protocol readers fail on a message they
/// did not ask for, so events need a connection of their own.
struct Raw {
    socket: BufReader<UnixStream>,
    version: u16,
    seq: u32,
}

impl Raw {
    /// Authenticates and names the client on `socket`.
    fn handshake(socket: UnixStream, cookie: Vec<u8>) -> Result<Raw, ClientError> {
        let mut raw = Raw {
            socket: BufReader::new(socket),
            version: protocol::MAX_VERSION,
            seq: 0,
        };
        let auth = protocol::AuthParams {
            version: protocol::MAX_VERSION,
            supports_shm: false,
            supports_memfd: false,
            cookie,
        };
        let reply: protocol::AuthReply = raw.reply(&Command::Auth(auth))?;
        raw.version = reply.version.min(protocol::MAX_VERSION);
        let mut props = Props::new();
        props.set(Prop::ApplicationName, c"khz-player-sink-pin");
        let _: protocol::SetClientNameReply = raw.reply(&Command::SetClientName(props))?;
        Ok(raw)
    }

    fn send(&mut self, command: &Command) -> Result<(), ProtocolError> {
        protocol::write_command_message(self.socket.get_mut(), self.seq, command, self.version)?;
        self.seq = self.seq.wrapping_add(1);
        Ok(())
    }

    fn reply<T: CommandReply>(&mut self, command: &Command) -> Result<T, ProtocolError> {
        self.send(command)?;
        protocol::read_reply_message(&mut self.socket, self.version).map(|(_, reply)| reply)
    }

    fn ack(&mut self, command: &Command) -> Result<(), ProtocolError> {
        self.send(command)?;
        protocol::read_ack_message(&mut self.socket).map(drop)
    }

    fn sink_inputs(&mut self) -> Result<protocol::SinkInputInfoList, ProtocolError> {
        self.reply(&Command::GetSinkInputInfoList)
    }

    /// The newest sink input of the client named `name`.
    fn find_stream(&mut self, name: &CStr) -> Result<Option<u32>, ProtocolError> {
        Ok(self
            .sink_inputs()?
            .iter()
            .filter(|i| i.props.get(Prop::ApplicationName) == Some(name.to_bytes_with_nul()))
            .map(|i| i.index)
            .max())
    }

    /// The name of the sink that carries stream `index`, if it has one.
    /// The outer None: the stream is gone.
    fn sink_of(&mut self, index: u32) -> Result<Option<Option<String>>, ProtocolError> {
        let inputs = self.sink_inputs()?;
        let Some(input) = inputs.iter().find(|i| i.index == index) else {
            return Ok(None);
        };
        let info: Result<protocol::SinkInfo, _> =
            self.reply(&Command::GetSinkInfo(protocol::GetSinkInfo {
                index: Some(input.sink_index),
                name: None,
            }));
        match info {
            Ok(info) => Ok(Some(info.name.into_string().ok())),
            // The sink may just have been unplugged.
            Err(ProtocolError::ServerError(_)) => Ok(Some(None)),
            Err(e) => Err(e),
        }
    }

    fn default_sink(&mut self) -> Result<Option<String>, ProtocolError> {
        let info: protocol::ServerInfo = self.reply(&Command::GetServerInfo)?;
        Ok(info
            .default_sink_name
            .and_then(|name| name.into_string().ok()))
    }

    /// Waits for an event, up to `limit`, and reads it.
    fn wait_event(&mut self, limit: Option<Duration>) -> anyhow::Result<()> {
        self.socket.get_ref().set_read_timeout(limit)?;
        loop {
            match self.socket.fill_buf() {
                Ok([]) => return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into()),
                Ok(_) => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    return Ok(());
                }
                Err(e) => return Err(e.into()),
            }
        }
        self.socket.get_ref().set_read_timeout(Some(INFO_TIMEOUT))?;
        protocol::read_command_message(&mut self.socket, self.version)?;
        Ok(())
    }
}

/// The `sink-pin` thread of one output; dropping it ends the thread.
pub(super) struct SinkPin {
    _closers: [Closer; 2],
}

impl SinkPin {
    /// Pins our cpal stream to `sink`. Never waits for the server.
    pub(super) fn spawn(sink: String) -> Option<SinkPin> {
        let path = socket_path_from_env()?;
        let cookie = cookie_path_from_env().and_then(|p| std::fs::read(p).ok());
        match Self::start(sink, &path, cookie.unwrap_or_default(), CONNECT_TIMEOUT) {
            Ok((pin, _)) => Some(pin),
            Err(e) => {
                tracing::debug!("sink pin: {e}");
                None
            }
        }
    }

    /// `spawn` on the server at `path`, with `limit` for each handshake.
    fn start(
        sink: String,
        path: &Path,
        cookie: Vec<u8>,
        limit: Duration,
    ) -> io::Result<(SinkPin, JoinHandle<()>)> {
        let events = connect_nonblocking(path)?;
        let ask = connect_nonblocking(path)?;
        let closers = [Closer(events.try_clone()?), Closer(ask.try_clone()?)];
        // The thread's own pair: its end, for any reason, closes both
        // connections while the output still holds the other pair.
        let own = [Closer(events.try_clone()?), Closer(ask.try_clone()?)];
        let thread = thread::Builder::new()
            .name("sink-pin".into())
            .spawn(move || {
                let _own = own;
                if let Err(e) = run(sink, events, ask, cookie, limit) {
                    tracing::debug!("sink pin ended: {e:#}");
                }
            })?;
        Ok((SinkPin { _closers: closers }, thread))
    }
}

/// `Raw::handshake` with `limit` for the whole exchange, then `after`.
fn open_raw(
    socket: UnixStream,
    cookie: Vec<u8>,
    limit: Duration,
    after: impl FnOnce(&mut Raw) -> Result<(), ProtocolError>,
) -> Result<Raw, ClientError> {
    let watched = socket.try_clone()?;
    with_deadline(&watched, limit, || {
        let mut raw = Raw::handshake(socket, cookie)?;
        after(&mut raw)?;
        Ok(raw)
    })
}

/// The thread: returns when the stream stays or is gone.
fn run(
    want: String,
    events: UnixStream,
    ask: UnixStream,
    cookie: Vec<u8>,
    limit: Duration,
) -> anyhow::Result<()> {
    let device_name = CString::new(want.as_str())?;
    // Subscribed before the first look, so no change falls between them.
    let mut events = open_raw(events, cookie.clone(), limit, |raw| {
        raw.ack(&Command::Subscribe(
            SubscriptionMask::SERVER | SubscriptionMask::SINK_INPUT,
        ))
    })?;
    let mut ask = open_raw(ask, cookie, limit, |_| Ok(()))?;
    ask.socket.get_ref().set_read_timeout(Some(INFO_TIMEOUT))?;

    // cpal's client name.
    let name = CString::new(format!("cpal-pulseaudio-{}", std::process::id()))?;
    let Some(index) = ask.find_stream(&name)? else {
        // Not a normal end: the pin starts while the stream plays, and an
        // output that goes closes `ask` first, which is an error here.
        tracing::warn!("sink pin: no stream named {name:?}; {want:?} will follow the default sink");
        return Ok(());
    };
    let mut pin = Pin::new(want);
    // Sink and default of the last look, and since when they are those.
    let mut seen = (None, None);
    let mut since = Instant::now();
    loop {
        let Some(sink) = ask.sink_of(index)? else {
            return Ok(());
        };
        let default = ask.default_sink()?;
        if (&sink, &default) != (&seen.0, &seen.1) {
            seen = (sink.clone(), default.clone());
            since = Instant::now();
        }
        let settled = since.elapsed() >= SETTLE;
        let limit = match pin.step(sink.as_deref(), default.as_deref(), settled) {
            Next::Wait => None,
            // What is left of it; a read timeout of zero is an error.
            Next::Settle => Some(
                SETTLE
                    .saturating_sub(since.elapsed())
                    .max(Duration::from_millis(1)),
            ),
            Next::Done => return Ok(()),
            Next::Move => {
                let moved = ask.ack(&Command::MoveSinkInput(protocol::MoveStreamParams {
                    index: Some(index),
                    device_index: None,
                    device_name: Some(device_name.clone()),
                }));
                match moved {
                    Ok(()) => {
                        // The answer can take longer than `SETTLE`.
                        since = Instant::now();
                        Some(SETTLE)
                    }
                    Err(ProtocolError::ServerError(e)) => {
                        tracing::debug!("sink pin: move: {e}");
                        pin.move_failed();
                        None
                    }
                    Err(e) => return Err(e.into()),
                }
            }
        };
        events.wait_event(limit)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;
    use std::process;
    use std::sync::{Arc, Mutex};

    use crate::audio::output::{self, OutputParts};
    use crate::audio::shared::Shared;
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

    /// One look: sink, default, settled, and the expected answer.
    type Look = (Option<&'static str>, Option<&'static str>, bool, Next);

    const A: Option<&str> = Some("A");
    const B: Option<&str> = Some("B");
    const C: Option<&str> = Some("C");

    #[test]
    fn pin_table() {
        use Next::{Done, Move, Settle, Wait};

        let run = |name: &str, pin: &mut Pin, looks: &[Look]| {
            for (i, &(sink, default, settled, want)) in looks.iter().enumerate() {
                assert_eq!(pin.step(sink, default, settled), want, "{name}, look {i}");
            }
        };
        // (row, home before, moves before, look, home after, moves after)
        #[rustfmt::skip]
        let rows: [(&str, bool, u8, Look, bool, u8); 16] = [
            ("at home", false, 0, (A, A, false, Wait), true, 0),
            ("default unknown", true, 3, (A, None, false, Wait), true, 0),
            ("never home", false, 2, (C, A, false, Wait), false, 0),
            ("away, not settled", true, 1, (C, A, false, Settle), true, 0),
            ("away, settled", true, 1, (C, A, true, Wait), false, 0),
            ("no sink, not settled", true, 1, (None, None, false, Settle), true, 0),
            ("first move", false, 0, (A, B, false, Move), true, 1),
            ("moved, not settled", true, 1, (A, B, false, Settle), true, 1),
            ("moved, settled", true, 1, (A, B, true, Done), true, 1),
            ("never on it", false, 0, (B, B, true, Wait), false, 0),
            ("taken along", true, 0, (B, B, false, Move), true, 1),
            ("fifth move", true, 4, (B, B, false, Move), true, 5),
            ("no sixth move", true, 5, (B, B, false, Done), true, 5),
            ("third sink, not settled", true, 1, (C, B, false, Settle), true, 1),
            ("third sink, settled", true, 1, (C, B, true, Wait), false, 1),
            ("unknown sink, settled", true, 1, (None, B, true, Wait), false, 1),
        ];
        for (name, home, moves, look, home_after, moves_after) in rows {
            let mut pin = Pin::new("A".into());
            (pin.home, pin.moves) = (home, moves);
            run(name, &mut pin, &[look]);
            assert_eq!((pin.home, pin.moves), (home_after, moves_after), "{name}");
        }

        run(
            "pinned at once",
            &mut Pin::new("A".into()),
            &[(A, A, false, Wait), (A, B, false, Move), (A, B, true, Done)],
        );
        run(
            "first move swallowed",
            &mut Pin::new("A".into()),
            &[
                (A, A, false, Wait),
                (A, B, false, Move),
                (B, B, false, Move),
                (A, B, false, Settle),
                (A, B, true, Done),
            ],
        );
        run(
            "mixer move, then the default follows onto that sink",
            &mut Pin::new("A".into()),
            &[
                (A, A, false, Wait),
                (C, A, false, Settle),
                (C, A, true, Wait),
                (C, C, false, Wait),
                (C, B, true, Wait),
            ],
        );
        let mut pin = Pin::new("A".into());
        run(
            "unplug",
            &mut pin,
            &[
                (A, A, false, Wait),
                (None, B, false, Settle),
                (B, B, false, Move),
            ],
        );
        pin.move_failed();
        run(
            "replug, default again",
            &mut pin,
            &[
                (B, B, true, Wait),
                (B, A, false, Wait),
                (A, A, false, Wait),
                (A, B, false, Move),
            ],
        );
    }

    /// A server that accepts and never answers.
    fn silent(name: &str) -> (std::path::PathBuf, UnixListener) {
        let path = crate::config::test_dir(name).join("native");
        let listener = UnixListener::bind(&path).expect("bind");
        (path, listener)
    }

    fn assert_ends(thread: &JoinHandle<()>, within: Duration) {
        let deadline = Instant::now() + within;
        while !thread.is_finished() {
            assert!(Instant::now() < deadline, "the sink-pin thread stayed");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn silent_server_ends_the_thread_at_the_deadline() {
        let (path, _listener) = silent("pin-silent");
        let started = Instant::now();
        let limit = Duration::from_millis(500);
        let (_pin, thread) = SinkPin::start("A".into(), &path, Vec::new(), limit).expect("start");
        assert!(
            started.elapsed() < Duration::from_millis(250),
            "start waited"
        );
        assert_ends(&thread, Duration::from_secs(5));
    }

    #[test]
    fn drop_ends_the_thread_of_a_silent_server() {
        let (path, _listener) = silent("pin-drop");
        let (pin, thread) =
            SinkPin::start("A".into(), &path, Vec::new(), Duration::from_secs(60)).expect("start");
        drop(pin);
        assert_ends(&thread, Duration::from_secs(5));
    }

    /// What the fake server says about our stream.
    struct World {
        /// 1 is sink A, 2 sink B, 3 sink C.
        sink: u32,
        default: u32,
        /// `GetServerInfo` requests answered: one per look of the pin.
        looks: usize,
        moves: usize,
        /// The client name of our stream, None for no stream.
        client: Option<String>,
        /// How long the answer to a move takes.
        move_delay: Duration,
    }

    fn sink_name(index: u32) -> CString {
        CString::new(["A", "B", "C"][index as usize - 1]).expect("name")
    }

    /// A pulse server with one stream, ours, on both connections of a pin.
    /// `closed` hears from each connection the client ends.
    struct Fake {
        path: std::path::PathBuf,
        world: Arc<Mutex<World>>,
        /// The first connection, which the pin subscribes on.
        events: crossbeam_channel::Receiver<UnixStream>,
        closed: crossbeam_channel::Receiver<()>,
    }

    impl Fake {
        fn new(name: &str, sink: u32, default: u32) -> Fake {
            let (path, listener) = silent(name);
            let world = Arc::new(Mutex::new(World {
                sink,
                default,
                looks: 0,
                moves: 0,
                client: Some(format!("cpal-pulseaudio-{}", process::id())),
                move_delay: Duration::ZERO,
            }));
            let (events_tx, events) = crossbeam_channel::bounded(1);
            let (closed_tx, closed) = crossbeam_channel::unbounded();
            let shared = Arc::clone(&world);
            thread::spawn(move || {
                for n in 0..2 {
                    let (peer, _) = listener.accept().expect("accept");
                    if n == 0 {
                        events_tx
                            .send(peer.try_clone().expect("clone"))
                            .expect("send");
                    }
                    let (world, closed) = (Arc::clone(&shared), closed_tx.clone());
                    thread::spawn(move || {
                        serve(peer, &world);
                        let _ = closed.send(());
                    });
                }
            });
            Fake {
                path,
                world,
                events,
                closed,
            }
        }

        fn wait_for(&self, what: &str, done: impl Fn(&World) -> bool) {
            let deadline = Instant::now() + HANG;
            while !done(&self.world.lock().expect("world")) {
                assert!(Instant::now() < deadline, "no {what}");
                thread::sleep(Duration::from_millis(5));
            }
        }
    }

    /// Answers one connection until the client ends it.
    fn serve(peer: UnixStream, world: &Mutex<World>) {
        let version = protocol::MAX_VERSION;
        let mut reader = BufReader::new(peer);
        while let Ok((seq, command)) = protocol::read_command_message(&mut reader, version) {
            let w = reader.get_mut();
            let sent = match command {
                Command::Auth(_) => protocol::write_reply_message(
                    w,
                    seq,
                    &protocol::AuthReply {
                        version,
                        ..Default::default()
                    },
                    version,
                ),
                Command::SetClientName(_) => protocol::write_reply_message(
                    w,
                    seq,
                    &protocol::SetClientNameReply { client_id: 1 },
                    version,
                ),
                Command::GetSinkInputInfoList => {
                    let world = world.lock().expect("world");
                    let inputs: Vec<_> = world
                        .client
                        .iter()
                        .map(|client| {
                            let mut props = Props::new();
                            let name = CString::new(client.as_str()).expect("name");
                            props.set(Prop::ApplicationName, name.as_c_str());
                            protocol::SinkInputInfo {
                                index: 7,
                                sink_index: world.sink,
                                props,
                                ..Default::default()
                            }
                        })
                        .collect();
                    protocol::write_reply_message(w, seq, &inputs, version)
                }
                Command::GetSinkInfo(ask) => {
                    let index = ask.index.expect("index");
                    let info = protocol::SinkInfo {
                        index,
                        name: sink_name(index),
                        ..Default::default()
                    };
                    protocol::write_reply_message(w, seq, &info, version)
                }
                Command::GetServerInfo => {
                    let mut world = world.lock().expect("world");
                    world.looks += 1;
                    let info = protocol::ServerInfo {
                        default_sink_name: Some(sink_name(world.default)),
                        ..Default::default()
                    };
                    protocol::write_reply_message(w, seq, &info, version)
                }
                Command::MoveSinkInput(_) => {
                    let delay = {
                        let mut world = world.lock().expect("world");
                        world.moves += 1;
                        world.move_delay
                    };
                    thread::sleep(delay);
                    protocol::write_ack_message(w, seq)
                }
                _ => protocol::write_ack_message(w, seq),
            };
            if sent.is_err() {
                return;
            }
        }
    }

    fn event(to: &mut UnixStream) {
        assert!(try_event(to), "event");
    }

    /// False once the client has closed the connection.
    fn try_event(to: &mut UnixStream) -> bool {
        let event = protocol::SubscriptionEvent {
            event_facility: protocol::SubscriptionEventFacility::SinkInput,
            event_type: protocol::SubscriptionEventType::Changed,
            index: Some(99),
        };
        protocol::write_command_message(
            to,
            u32::MAX,
            &Command::SubscribeEvent(event),
            protocol::MAX_VERSION,
        )
        .is_ok()
    }

    /// Longest wait of a test: only a hang reaches it.
    const HANG: Duration = Duration::from_secs(30);

    /// `logged_run` on its own thread, `meanwhile` on this one. A `run` that does not end fails
    /// the test, and so does a panic in `meanwhile`.
    fn logged_run_beside(
        fake: Fake,
        meanwhile: impl FnOnce(&Fake),
    ) -> (anyhow::Result<()>, String, Arc<Fake>) {
        let fake = Arc::new(fake);
        let (tx, rx) = crossbeam_channel::bounded(1);
        let ran = Arc::clone(&fake);
        thread::spawn(move || tx.send(logged_run(&ran)));
        meanwhile(&fake);
        let (ended, log) = rx.recv_timeout(HANG).expect("run did not end");
        (ended, log, fake)
    }

    /// `run` for sink A on this thread, and the warnings it logged.
    fn logged_run(fake: &Fake) -> (anyhow::Result<()>, String) {
        #[derive(Clone)]
        struct Buf(Arc<Mutex<Vec<u8>>>);
        impl io::Write for Buf {
            fn write(&mut self, b: &[u8]) -> io::Result<usize> {
                self.0.lock().expect("log").extend_from_slice(b);
                Ok(b.len())
            }
            fn flush(&mut self) -> io::Result<()> {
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
        let connect = || connect_nonblocking(&fake.path).expect("connect");
        // The fake takes the first connection for the events.
        let (events, ask) = (connect(), connect());
        let ended = tracing::subscriber::with_default(subscriber, || {
            run("A".into(), events, ask, Vec::new(), HANG)
        });
        let log = String::from_utf8(buf.0.lock().expect("log").clone()).expect("utf-8");
        (ended, log)
    }

    #[test]
    fn a_pin_without_a_stream_of_ours_says_so_once() {
        let name = format!("cpal-pulseaudio-{}", process::id());
        for (dir, client) in [("pin-none", None), ("pin-other", Some("cpal-9"))] {
            let fake = Fake::new(dir, 1, 2);
            fake.world.lock().expect("world").client = client.map(str::to_owned);
            let (ended, log) = logged_run(&fake);
            ended.expect("run");
            assert_eq!(log.lines().count(), 1, "{client:?}: {log}");
            assert!(log.contains("WARN"), "{client:?}: {log}");
            assert!(log.contains(&name), "{client:?}: {log}");
            assert_eq!(fake.world.lock().expect("world").moves, 0, "{client:?}");
        }
    }

    #[test]
    fn an_ordinary_end_of_a_pin_warns_of_nothing() {
        // The default takes the stream: one move, done.
        let (ended, log, fake) = logged_run_beside(Fake::new("pin-quiet-done", 1, 2), |fake| {
            // Events all the while: each stop signal starts the pin's own wait over, so a
            // machine that stops again and again would never let it run out.
            let mut events = fake.events.recv_timeout(HANG).expect("no connection");
            // Not before the handshake, whose answers an event would get between.
            fake.wait_for("first look", |w| w.looks > 0);
            let deadline = Instant::now() + HANG;
            while Instant::now() < deadline && try_event(&mut events) {
                thread::sleep(Duration::from_millis(50));
            }
        });
        ended.expect("done");
        assert_eq!(log, "", "done");
        assert_eq!(fake.world.lock().expect("world").moves, 1);

        // `run` with `then` done to the server after its first look.
        let after_the_first_look = |dir: &str, then: fn(&Fake, UnixStream)| {
            let (ended, log, _) = logged_run_beside(Fake::new(dir, 1, 1), |fake| {
                let events = fake.events.recv_timeout(HANG).expect("no connection");
                fake.wait_for("first look", |w| w.looks > 0);
                then(fake, events);
            });
            (ended, log)
        };
        let (ended, log) = after_the_first_look("pin-quiet-gone", |fake, mut events| {
            fake.world.lock().expect("world").client = None;
            event(&mut events);
        });
        ended.expect("stream gone");
        assert_eq!(log, "", "stream gone");

        let (ended, log) = after_the_first_look("pin-quiet-server", |_, events| {
            events.shutdown(std::net::Shutdown::Both).expect("shutdown");
        });
        ended.expect_err("server gone");
        assert_eq!(log, "", "server gone");
    }

    #[test]
    fn a_finished_pin_closes_both_connections() {
        // The default is B from the start: one move, then the pin is done.
        let fake = Fake::new("pin-done", 1, 2);
        let (_pin, thread) =
            SinkPin::start("A".into(), &fake.path, Vec::new(), Duration::from_secs(5))
                .expect("start");
        assert_ends(&thread, Duration::from_secs(5));
        assert_eq!(fake.world.lock().expect("world").moves, 1);
        for n in 0..2 {
            let closed = fake.closed.recv_timeout(Duration::from_secs(2));
            assert!(closed.is_ok(), "{n} of 2 connections closed");
        }
    }

    #[test]
    fn other_events_do_not_delay_a_mixer_move() {
        let fake = Fake::new("pin-mixer", 1, 1);
        let (_pin, _thread) =
            SinkPin::start("A".into(), &fake.path, Vec::new(), Duration::from_secs(5))
                .expect("start");
        let mut events = fake
            .events
            .recv_timeout(Duration::from_secs(5))
            .expect("no connection");
        fake.wait_for("first look", |w| w.looks > 0);

        // The mixer moves us to C, then other programs keep the server busy.
        fake.world.lock().expect("world").sink = 3;
        for _ in 0..40 {
            event(&mut events);
            thread::sleep(Duration::from_millis(50));
        }
        // C becomes the default: the stream is where the user put it.
        let looks = {
            let mut world = fake.world.lock().expect("world");
            world.default = 3;
            world.looks
        };
        event(&mut events);
        fake.wait_for("look at default C", |w| w.looks > looks);
        thread::sleep(Duration::from_millis(100));
        assert_eq!(fake.world.lock().expect("world").moves, 0, "pulled back");
    }

    #[test]
    fn a_slow_answer_to_a_move_does_not_end_the_pin() {
        let fake = Fake::new("pin-slow", 1, 2);
        fake.world.lock().expect("world").move_delay = SETTLE + Duration::from_millis(100);
        let (_pin, _thread) =
            SinkPin::start("A".into(), &fake.path, Vec::new(), Duration::from_secs(5))
                .expect("start");
        let mut events = fake
            .events
            .recv_timeout(Duration::from_secs(5))
            .expect("no connection");
        fake.wait_for("first move", |w| w.moves == 1);
        // Waits in the socket until the move is answered.
        event(&mut events);
        fake.wait_for("look after the move", |w| w.looks > 1);

        // The server takes the stream to the default after all.
        fake.world.lock().expect("world").sink = 2;
        event(&mut events);
        fake.wait_for("second move", |w| w.moves > 1);
    }

    /// The commands of the live tests. They change sinks and defaults, so they
    /// are reachable only through `Private`.
    mod live {
        use std::fs;
        use std::path::PathBuf;
        use std::process;
        use std::thread;
        use std::time::Duration;

        use super::*;

        /// Proof that the server is the private one; the only way to it.
        pub(super) struct Private(());

        /// What the environment says about the server. The paths are canonical,
        /// so a link shows where it really leads.
        struct Env {
            /// `KHZ_PRIVATE_PULSE`.
            flag: Option<String>,
            /// `XDG_RUNTIME_DIR`.
            runtime: Option<PathBuf>,
            /// A variable points some connection elsewhere.
            redirected: bool,
            /// The socket the test's own connections use.
            socket: Option<PathBuf>,
        }

        /// Why this is not the private session, or None. `ask` runs `pactl`, and
        /// only once the environment has passed.
        fn refusal(env: &Env, mut ask: impl FnMut(&[&str]) -> String) -> Option<&'static str> {
            if env.flag.as_deref() != Some("1") {
                return Some("KHZ_PRIVATE_PULSE is not 1");
            }
            if env.redirected {
                return Some("a variable points to another server");
            }
            let runtime = match &env.runtime {
                Some(dir) if !dir.starts_with("/run/user") => dir,
                _ => return Some("XDG_RUNTIME_DIR is not a private directory"),
            };
            let socket = runtime.join("pulse/native");
            if env.socket.as_ref() != Some(&socket) {
                return Some("the socket is not in the private directory");
            }
            let info = ask(&["info"]);
            let server = info.lines().find_map(|l| l.strip_prefix("Server String: "));
            if server.map(Path::new) != Some(socket.as_path()) {
                return Some("pactl talks to another server");
            }
            let list = ask(&["list", "short", "sinks"]);
            let mut names: Vec<String> = sink_list(&list).into_iter().map(|(_, n)| n).collect();
            names.sort();
            if names != ["A", "B", "C"] {
                return Some("the sinks are not A, B and C");
            }
            None
        }

        /// `(id, name)` of every sink of `list short sinks`.
        fn sink_list(list: &str) -> Vec<(String, String)> {
            list.lines()
                .filter_map(|l| {
                    let mut f = l.split('\t');
                    Some((f.next()?.to_owned(), f.next()?.to_owned()))
                })
                .collect()
        }

        /// `pactl` or `pw-metadata` itself. Private: everyone else goes through
        /// `Private`.
        fn run(program: &str, args: &[&str]) -> String {
            let out = process::Command::new(program)
                .env("LC_ALL", "C")
                .args(args)
                .output()
                .unwrap_or_else(|e| panic!("run {program}: {e}"));
            assert!(out.status.success(), "{program} {args:?}: {out:?}");
            String::from_utf8(out.stdout).expect("utf-8")
        }

        impl Private {
            /// Panics unless this is a private server with exactly the null
            /// sinks A, B and C.
            pub(super) fn enter() -> Private {
                let canonical = |path: PathBuf| fs::canonicalize(path).ok();
                let env = Env {
                    flag: std::env::var("KHZ_PRIVATE_PULSE").ok(),
                    runtime: std::env::var_os("XDG_RUNTIME_DIR").and_then(|d| canonical(d.into())),
                    redirected: [
                        "PULSE_SERVER",
                        "PULSE_RUNTIME_PATH",
                        "PIPEWIRE_REMOTE",
                        "PIPEWIRE_RUNTIME_DIR",
                    ]
                    .iter()
                    .any(|name| std::env::var_os(name).is_some()),
                    socket: socket_path_from_env().and_then(canonical),
                };
                if let Some(why) = refusal(&env, |args| run("pactl", args)) {
                    panic!("not a private session: {why}");
                }
                Private(())
            }

            pub(super) fn pactl(&self, args: &[&str]) -> String {
                run("pactl", args)
            }

            /// The whole default metadata. `pw-metadata` can leave before the
            /// entries arrive, above all under load: read until they are there.
            pub(super) fn metadata(&self) -> String {
                (0..100)
                    .map(|_| run("pw-metadata", &[]))
                    .find(|all| all.contains("key:'default.audio.sink'"))
                    .expect("the default metadata")
            }

            fn sinks(&self) -> Vec<(String, String)> {
                sink_list(&self.pactl(&["list", "short", "sinks"]))
            }

            /// The index of our newest stream and the name of its sink.
            pub(super) fn our_stream(&self) -> (u32, String) {
                let name = format!("application.name = \"cpal-pulseaudio-{}\"", process::id());
                let (index, sink) = self
                    .pactl(&["list", "sink-inputs"])
                    .split("Sink Input #")
                    .filter(|block| block.contains(&name))
                    .map(|block| {
                        let index: u32 = block
                            .lines()
                            .next()
                            .and_then(|l| l.parse().ok())
                            .expect("id");
                        let sink = block.lines().find_map(|l| l.trim().strip_prefix("Sink: "));
                        (index, sink.expect("sink").to_owned())
                    })
                    .max()
                    .expect("our stream");
                let sink = self.sinks().into_iter().find(|(id, _)| *id == sink);
                (index, sink.map(|(_, name)| name).unwrap_or_default())
            }

            pub(super) fn default_to(&self, sink: &str) {
                self.pactl(&["set-default-sink", sink]);
                // The server answers before the session manager has changed
                // the default, and a stream opened in between stays on the old
                // sink.
                let deadline = Instant::now() + Duration::from_secs(10);
                while self.pactl(&["get-default-sink"]).trim() != sink {
                    assert!(Instant::now() < deadline, "the default never became {sink}");
                    thread::sleep(Duration::from_millis(10));
                }
            }

            /// Our stream is on `want` a second after `step`.
            pub(super) fn check(&self, step: &str, want: &str) {
                thread::sleep(Duration::from_secs(1));
                assert_eq!(self.our_stream().1, want, "after {step}");
            }
        }

        #[test]
        fn only_the_private_session() {
            const SOCKET: &str = "/tmp/x/run/pulse/native";
            const INFO: &[&str] = &["info"];
            const SINKS: &[&str] = &["list", "short", "sinks"];

            let good = || Env {
                flag: Some("1".into()),
                runtime: Some("/tmp/x/run".into()),
                redirected: false,
                socket: Some(SOCKET.into()),
            };
            let info = |server: &str| {
                format!("Server Protocol Version: 35\nServer String: {server}\nCookie: 0:1\n")
            };
            let list = |names: &[&str]| -> String {
                names
                    .iter()
                    .enumerate()
                    .map(|(i, name)| {
                        let id = 50 + i;
                        format!("{id}\t{name}\tPipeWire\tfloat32le 2ch 48000Hz\tRUNNING\n")
                    })
                    .collect()
            };
            // The commands asked, for an environment and the server's answers.
            let look = |env: &Env, info: &str, list: &str| {
                let mut asked: Vec<Vec<String>> = Vec::new();
                let why = refusal(env, |args| {
                    asked.push(args.iter().map(|a| a.to_string()).collect());
                    if args == INFO { info } else { list }.to_owned()
                });
                (why, asked)
            };
            let right_info = info(SOCKET);
            let right_list = list(&["A", "B", "C"]);

            let flag = "KHZ_PRIVATE_PULSE is not 1";
            let dir = "XDG_RUNTIME_DIR is not a private directory";
            let socket = "the socket is not in the private directory";
            let environments = [
                (
                    "flag missing",
                    Env {
                        flag: None,
                        ..good()
                    },
                    flag,
                ),
                (
                    "flag empty",
                    Env {
                        flag: Some(String::new()),
                        ..good()
                    },
                    flag,
                ),
                (
                    "flag 0",
                    Env {
                        flag: Some("0".into()),
                        ..good()
                    },
                    flag,
                ),
                (
                    "no runtime directory",
                    Env {
                        runtime: None,
                        ..good()
                    },
                    dir,
                ),
                (
                    "the user's runtime directory",
                    Env {
                        runtime: Some("/run/user/1000".into()),
                        socket: Some("/run/user/1000/pulse/native".into()),
                        ..good()
                    },
                    dir,
                ),
                (
                    "inside the user's runtime directory",
                    Env {
                        runtime: Some("/run/user/1000/x".into()),
                        socket: Some("/run/user/1000/x/pulse/native".into()),
                        ..good()
                    },
                    dir,
                ),
                (
                    "redirected",
                    Env {
                        redirected: true,
                        ..good()
                    },
                    "a variable points to another server",
                ),
                (
                    "no socket",
                    Env {
                        socket: None,
                        ..good()
                    },
                    socket,
                ),
                (
                    "a link out of the directory",
                    Env {
                        socket: Some("/run/user/1000/pulse/native".into()),
                        ..good()
                    },
                    socket,
                ),
            ];
            for (name, env, why) in environments {
                let got = look(&env, &right_info, &right_list);
                assert_eq!(got, (Some(why), Vec::new()), "{name}");
            }

            let servers = [
                ("the user's server", info("/run/user/1000/pulse/native")),
                ("a longer name", info("/tmp/x/run2/pulse/native")),
                ("no server string", "Cookie: 0:1\n".to_owned()),
            ];
            for (name, answer) in servers {
                let (why, asked) = look(&good(), &answer, &right_list);
                assert_eq!(why, Some("pactl talks to another server"), "{name}");
                assert_eq!(asked, [INFO], "{name}");
            }

            let sinks: [&[&str]; 5] = [
                &["A", "B"],
                &["A", "B", "C", "D"],
                &["alsa_output.pci-0000_00_1f.3.analog-stereo"],
                &[],
                &["A", "A", "B", "C"],
            ];
            for names in sinks {
                let (why, asked) = look(&good(), &right_info, &list(names));
                assert_eq!(why, Some("the sinks are not A, B and C"), "{names:?}");
                assert_eq!(asked, [INFO, SINKS], "{names:?}");
            }

            for names in [["A", "B", "C"], ["C", "A", "B"]] {
                let (why, asked) = look(&good(), &right_info, &list(&names));
                assert_eq!(why, None, "{names:?}");
                assert_eq!(asked, [INFO, SINKS], "{names:?}");
            }
        }
    }

    use live::Private;

    fn open_output(_: &Private, device: Option<&str>) -> OutputParts {
        let shared = Arc::new(Shared::new(0.8, 0.0));
        output::open(shared, egui::Context::default(), device).expect("open")
    }

    /// Changes sinks and defaults: it refuses to run against anything but a
    /// private server with exactly the null sinks A, B and C.
    #[test]
    #[ignore = "needs a private pulse server"]
    fn named_output_stays() {
        let server = Private::enter();
        assert_eq!(cpal::default_host().id(), cpal::HostId::PulseAudio);

        server.default_to("A");
        let out = open_output(&server, Some("pulseaudio:A"));
        server.check("open", "A");
        for sink in ["B", "C", "A", "B"] {
            server.default_to(sink);
            server.check(&format!("default {sink}"), "A");
        }
        // The mixer stays connected: a busy server can lose the move of a
        // client that leaves at once, as `pactl` does.
        let mut mixer = Mover::connect(&server);
        mixer.move_to(server.our_stream().0, "C");
        server.check("mixer move to C", "C");
        for sink in ["A", "B"] {
            server.default_to(sink);
            server.check(&format!("mixer move, default {sink}"), "C");
        }
        drop(mixer);

        output::retire(out.output);
        let out = open_output(&server, Some("pulseaudio:A"));
        server.check("reopen", "A");
        let modules = server.pactl(&["list", "short", "modules"]);
        let module = modules
            .lines()
            .find(|l| l.split_whitespace().any(|word| word == "sink_name=A"))
            .and_then(|l| l.split('\t').next())
            .expect("the module of A");
        server.pactl(&["unload-module", module]);
        server.check("unload A", "B");
        output::retire(out.output);
        server.pactl(&["load-module", "module-null-sink", "sink_name=A"]);

        server.default_to("A");
        let out = open_output(&server, None);
        server.check("system default, open", "A");
        server.default_to("B");
        server.check("system default, default B", "B");
        output::retire(out.output);
    }

    /// A connection to the private server that stays open, as a mixer's does.
    struct Mover(Raw);

    impl Mover {
        fn connect(_: &Private) -> Mover {
            let path = socket_path_from_env().expect("socket path");
            let cookie = cookie_path_from_env().and_then(|p| std::fs::read(p).ok());
            let socket = connect_nonblocking(&path).expect("connect");
            let cookie = cookie.unwrap_or_default();
            let raw = open_raw(socket, cookie, CONNECT_TIMEOUT, |_| Ok(())).expect("handshake");
            // A loaded server may answer late; only a hung one ends the test.
            let limit = Some(Duration::from_secs(10));
            raw.socket.get_ref().set_read_timeout(limit).expect("limit");
            Mover(raw)
        }

        fn move_to(&mut self, stream: u32, sink: &str) {
            let move_to = protocol::MoveStreamParams {
                index: Some(stream),
                device_index: None,
                device_name: Some(CString::new(sink).expect("sink name")),
            };
            self.0.ack(&Command::MoveSinkInput(move_to)).expect("move");
        }
    }

    /// A silent cpal stream on the sink `sink`, without a pin.
    fn bare_stream(_: &Private, sink: &str) -> cpal::Stream {
        let host = cpal::default_host();
        let id = format!("pulseaudio:{sink}");
        let device = host
            .output_devices()
            .expect("devices")
            .find(|d| d.id().is_ok_and(|found| found.to_string() == id))
            .expect("the device");
        let config = device.default_output_config().expect("config").config();
        let stream = device
            .build_output_stream::<f32, _, _>(
                config,
                |data: &mut [f32], _: &cpal::OutputCallbackInfo| data.fill(0.0),
                |e| eprintln!("stream: {e}"),
                None,
            )
            .expect("stream");
        stream.play().expect("play");
        stream
    }

    /// The `target.object` of our stream `stream`: the sink it was told to
    /// stay on, if any.
    fn target_of(server: &Private, stream: u32) -> Option<String> {
        let inputs = server.pactl(&["list", "sink-inputs"]);
        let block = inputs
            .split("Sink Input #")
            .find(|block| block.lines().next() == Some(&stream.to_string()))
            .expect("our stream");
        let node = block
            .lines()
            .find_map(|l| l.trim().strip_prefix("object.id = "))
            .expect("the node")
            .trim_matches('"');
        let key = format!("id:{node} key:'target.object'");
        let metadata = server.metadata();
        let line = metadata.lines().find(|l| l.contains(&key))?;
        let value = line.split("value:'").nth(1)?;
        value.split('\'').next().map(str::to_owned)
    }

    /// Waits until the server has no stream of ours.
    fn await_no_stream(server: &Private) {
        let name = format!("application.name = \"cpal-pulseaudio-{}\"", process::id());
        let deadline = Instant::now() + Duration::from_secs(10);
        while server.pactl(&["list", "sink-inputs"]).contains(&name) {
            assert!(Instant::now() < deadline, "the stream stayed");
            thread::sleep(Duration::from_millis(50));
        }
    }

    /// One case of the moves: A to C by `pactl`, or over a kept connection.
    struct MoveCase {
        name: &'static str,
        /// The stream has the target A before the move.
        target: bool,
        /// The move goes over a `Mover`.
        kept: bool,
    }

    /// Moves a fresh stream from A to C while B is the default. Returns the
    /// row to print and the verdict, None when the stream was not as the case
    /// needs it before the move.
    fn one_move(server: &Private, case: &MoveCase) -> (String, Option<&'static str>) {
        let second = Duration::from_secs(1);
        server.default_to("C");
        let stream = bare_stream(server, "A");
        thread::sleep(second);
        server.default_to("B");
        thread::sleep(second);
        let index = server.our_stream().0;
        let mut mover = Mover::connect(server);
        if case.target {
            mover.move_to(index, "A");
            thread::sleep(second);
        }
        let before = server.our_stream().1;
        let target = target_of(server, index);
        let mut row = format!("before {before}, target {target:?}");
        let mut verdict = None;
        if before == "A" && target.is_some() == case.target {
            if case.kept {
                mover.move_to(index, "C");
            } else {
                server.pactl(&["move-sink-input", &index.to_string(), "C"]);
            }
            let moved = Instant::now();
            // The first look can show the server's promise, not the real
            // place: held needs two.
            let look = |after: Duration| {
                thread::sleep(after.saturating_sub(moved.elapsed()));
                server.our_stream().1
            };
            let first = look(second);
            let again = look(Duration::from_millis(1500));
            row += &format!(", looks {first} {again}");
            verdict = Some(if first == "C" && again == "C" {
                "held"
            } else {
                let last = look(Duration::from_secs(4));
                row += &format!(" {last}, target after {:?}", target_of(server, index));
                if last == "C" { "late" } else { "lost" }
            });
        }
        drop(stream);
        await_no_stream(server);
        (row, verdict)
    }

    /// Counts the lost moves of `pactl`, which leaves at once, and of a
    /// connection that stays open, without and with a target. Run it under
    /// load; `KHZ_ROUNDS` rounds of the four cases.
    #[test]
    #[ignore = "needs a private pulse server"]
    fn mixer_moves_under_load() {
        const MAX_INVALID: usize = 5;
        let server = Private::enter();
        assert_eq!(cpal::default_host().id(), cpal::HostId::PulseAudio);
        let rounds: usize =
            std::env::var("KHZ_ROUNDS").map_or(1, |n| n.parse().expect("KHZ_ROUNDS"));
        #[rustfmt::skip]
        let cases = [
            MoveCase { name: "pactl, no target", target: false, kept: false },
            MoveCase { name: "pactl, target A", target: true, kept: false },
            MoveCase { name: "kept, no target", target: false, kept: true },
            MoveCase { name: "kept, target A", target: true, kept: true },
        ];
        // Runs, lost, late, invalid.
        let mut counts = [[0usize; 4]; 4];
        let mut invalid = 0;
        'rounds: for round in 0..rounds {
            // None of the cases always comes first.
            for turn in 0..cases.len() {
                let n = (round + turn) % cases.len();
                let case = &cases[n];
                loop {
                    let (row, verdict) = one_move(&server, case);
                    let said = verdict.unwrap_or("invalid");
                    println!("round {round}, {}: {row}: {said}", case.name);
                    let Some(verdict) = verdict else {
                        counts[n][3] += 1;
                        invalid += 1;
                        if invalid > MAX_INVALID {
                            break 'rounds;
                        }
                        continue;
                    };
                    counts[n][0] += 1;
                    counts[n][1] += usize::from(verdict == "lost");
                    counts[n][2] += usize::from(verdict == "late");
                    break;
                }
            }
        }
        for (case, [runs, lost, late, invalid]) in cases.iter().zip(counts) {
            println!(
                "{}: runs {runs}, lost {lost}, late {late}, invalid {invalid}",
                case.name
            );
        }
        assert!(invalid <= MAX_INVALID, "too many invalid runs");
        let kept_lost: usize = cases
            .iter()
            .zip(counts)
            .filter(|(case, _)| case.kept)
            .map(|(_, count)| count[1])
            .sum();
        assert_eq!(kept_lost, 0, "a kept connection lost a move");
    }
}
