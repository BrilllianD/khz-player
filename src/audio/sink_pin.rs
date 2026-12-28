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
use std::time::Duration;

use pulseaudio::protocol::{
    self, Command, CommandReply, Prop, Props, ProtocolError, SubscriptionMask,
};
use pulseaudio::{ClientError, cookie_path_from_env, socket_path_from_env};

use super::sink_watch::{
    CONNECT_TIMEOUT, Closer, INFO_TIMEOUT, connect_nonblocking, with_deadline,
};

/// How long without an event before the server counts as settled.
const QUIET: Duration = Duration::from_millis(500);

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
    /// Wait for the next event or for `QUIET`.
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
    /// unknown. `quiet`: `QUIET` passed without an event.
    fn step(&mut self, sink: Option<&str>, default: Option<&str>, quiet: bool) -> Next {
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
            return self.gone(quiet);
        }
        if on_want {
            // A move while another sink is the default is what pins the stream.
            return if self.moves == 0 {
                self.moves = 1;
                Next::Move
            } else if quiet {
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
        self.gone(quiet)
    }

    /// The stream is somewhere the default did not take it: it counts as moved
    /// by the user once that has lasted.
    fn gone(&mut self, quiet: bool) -> Next {
        if quiet {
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

    /// Waits for an event, up to `limit`; false when none came.
    fn wait_event(&mut self, limit: Option<Duration>) -> anyhow::Result<bool> {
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
                    return Ok(false);
                }
                Err(e) => return Err(e.into()),
            }
        }
        self.socket.get_ref().set_read_timeout(Some(INFO_TIMEOUT))?;
        protocol::read_command_message(&mut self.socket, self.version)?;
        Ok(true)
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
        let thread = thread::Builder::new()
            .name("sink-pin".into())
            .spawn(move || {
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
        return Ok(());
    };
    let mut pin = Pin::new(want);
    let mut quiet = false;
    loop {
        let Some(sink) = ask.sink_of(index)? else {
            return Ok(());
        };
        let default = ask.default_sink()?;
        let limit = match pin.step(sink.as_deref(), default.as_deref(), quiet) {
            Next::Wait => None,
            Next::Settle => Some(QUIET),
            Next::Done => return Ok(()),
            Next::Move => {
                let moved = ask.ack(&Command::MoveSinkInput(protocol::MoveStreamParams {
                    index: Some(index),
                    device_index: None,
                    device_name: Some(device_name.clone()),
                }));
                match moved {
                    Ok(()) => Some(QUIET),
                    Err(ProtocolError::ServerError(e)) => {
                        tracing::debug!("sink pin: move: {e}");
                        pin.move_failed();
                        None
                    }
                    Err(e) => return Err(e.into()),
                }
            }
        };
        quiet = !events.wait_event(limit)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;
    use std::process;
    use std::sync::Arc;
    use std::time::Instant;

    use crate::audio::output::{self, OutputParts};
    use crate::audio::shared::Shared;

    /// One look: sink, default, quiet, and the expected answer.
    type Look = (Option<&'static str>, Option<&'static str>, bool, Next);

    const A: Option<&str> = Some("A");
    const B: Option<&str> = Some("B");
    const C: Option<&str> = Some("C");

    #[test]
    fn pin_table() {
        use Next::{Done, Move, Settle, Wait};

        let run = |name: &str, pin: &mut Pin, looks: &[Look]| {
            for (i, &(sink, default, quiet, want)) in looks.iter().enumerate() {
                assert_eq!(pin.step(sink, default, quiet), want, "{name}, look {i}");
            }
        };
        // (row, home before, moves before, look, home after, moves after)
        #[rustfmt::skip]
        let rows: [(&str, bool, u8, Look, bool, u8); 16] = [
            ("at home", false, 0, (A, A, false, Wait), true, 0),
            ("default unknown", true, 3, (A, None, false, Wait), true, 0),
            ("never home", false, 2, (C, A, false, Wait), false, 0),
            ("away, not quiet", true, 1, (C, A, false, Settle), true, 0),
            ("away, quiet", true, 1, (C, A, true, Wait), false, 0),
            ("no sink, not quiet", true, 1, (None, None, false, Settle), true, 0),
            ("first move", false, 0, (A, B, false, Move), true, 1),
            ("moved, not quiet", true, 1, (A, B, false, Settle), true, 1),
            ("moved, quiet", true, 1, (A, B, true, Done), true, 1),
            ("never on it", false, 0, (B, B, true, Wait), false, 0),
            ("taken along", true, 0, (B, B, false, Move), true, 1),
            ("fifth move", true, 4, (B, B, false, Move), true, 5),
            ("no sixth move", true, 5, (B, B, false, Done), true, 5),
            ("third sink, not quiet", true, 1, (C, B, false, Settle), true, 1),
            ("third sink, quiet", true, 1, (C, B, true, Wait), false, 1),
            ("unknown sink, quiet", true, 1, (None, B, true, Wait), false, 1),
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

    fn pactl(args: &[&str]) -> String {
        let out = process::Command::new("pactl")
            .env("LC_ALL", "C")
            .args(args)
            .output()
            .expect("run pactl");
        assert!(out.status.success(), "pactl {args:?}: {out:?}");
        String::from_utf8(out.stdout).expect("utf-8")
    }

    /// `(id, name)` of every sink.
    fn sinks() -> Vec<(String, String)> {
        pactl(&["list", "short", "sinks"])
            .lines()
            .filter_map(|l| {
                let mut f = l.split('\t');
                Some((f.next()?.to_owned(), f.next()?.to_owned()))
            })
            .collect()
    }

    /// The index of our newest stream and the name of its sink.
    fn our_stream() -> (u32, String) {
        let name = format!("application.name = \"cpal-pulseaudio-{}\"", process::id());
        let (index, sink) = pactl(&["list", "sink-inputs"])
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
        let sink = sinks().into_iter().find(|(id, _)| *id == sink);
        (index, sink.map(|(_, name)| name).unwrap_or_default())
    }

    fn check(step: &str, want: &str) {
        thread::sleep(Duration::from_secs(1));
        assert_eq!(our_stream().1, want, "after {step}");
    }

    fn open_output(device: Option<&str>) -> OutputParts {
        let shared = Arc::new(Shared::new(0.8, 0.0));
        output::open(shared, egui::Context::default(), device).expect("open")
    }

    fn default_to(sink: &str) {
        pactl(&["set-default-sink", sink]);
    }

    /// Changes sinks and defaults: it refuses to run against anything but a
    /// private server with exactly the null sinks A, B and C.
    #[test]
    #[ignore = "needs a private pulse server"]
    fn named_output_stays() {
        assert_eq!(
            std::env::var("KHZ_PRIVATE_PULSE").as_deref(),
            Ok("1"),
            "not a private session"
        );
        let mut names: Vec<String> = sinks().into_iter().map(|(_, name)| name).collect();
        names.sort();
        assert_eq!(names, ["A", "B", "C"], "not a private session");
        assert_eq!(cpal::default_host().id(), cpal::HostId::PulseAudio);

        default_to("A");
        let out = open_output(Some("pulseaudio:A"));
        check("open", "A");
        for sink in ["B", "C", "A", "B"] {
            default_to(sink);
            check(&format!("default {sink}"), "A");
        }
        pactl(&["move-sink-input", &our_stream().0.to_string(), "C"]);
        check("mixer move to C", "C");
        for sink in ["A", "B"] {
            default_to(sink);
            check(&format!("mixer move, default {sink}"), "C");
        }

        output::retire(out.output);
        let out = open_output(Some("pulseaudio:A"));
        check("reopen", "A");
        let modules = pactl(&["list", "short", "modules"]);
        let module = modules
            .lines()
            .find(|l| l.split_whitespace().any(|word| word == "sink_name=A"))
            .and_then(|l| l.split('\t').next())
            .expect("the module of A");
        pactl(&["unload-module", module]);
        check("unload A", "B");
        output::retire(out.output);
        pactl(&["load-module", "module-null-sink", "sink_name=A"]);

        default_to("A");
        let out = open_output(None);
        check("system default, open", "A");
        default_to("B");
        check("system default, default B", "B");
        output::retire(out.output);
    }
}
