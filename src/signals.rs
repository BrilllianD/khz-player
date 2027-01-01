//! SIGTERM, SIGINT and SIGHUP end the player like Quit: the handler only writes to a pipe,
//! and a thread turns the byte into a flag and a repaint for `App::logic`.

use std::io::{self, Read};
use std::os::fd::IntoRawFd;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Set by the handler; the first signal writes the byte and leaves the rest to `watch`.
static ASKED: AtomicBool = AtomicBool::new(false);

/// The read end of the pipe the handlers write to.
pub struct Signals(std::io::PipeReader);

/// Puts the handled signals back to the default action, leaving one ignored at the start.
fn restore_default_handlers() {
    for sig in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        let mut old: libc::sigaction = unsafe { std::mem::zeroed() };
        if unsafe { libc::sigaction(sig, std::ptr::null(), &mut old) } != 0 {
            continue;
        }
        if old.sa_sigaction == libc::SIG_IGN {
            continue;
        }
        unsafe {
            libc::signal(sig, libc::SIG_DFL);
        }
    }
}

impl Signals {
    /// Installs the handlers for SIGTERM, SIGINT and SIGHUP; a signal ignored at the start stays
    /// ignored. The write end of the pipe stays open for the life of the process.
    pub fn install() -> io::Result<Self> {
        let (reader, writer) = std::io::pipe()?;
        let fd = writer.into_raw_fd();
        for sig in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            let mut old: libc::sigaction = unsafe { std::mem::zeroed() };
            if unsafe { libc::sigaction(sig, std::ptr::null(), &mut old) } != 0 {
                return Err(io::Error::last_os_error());
            }
            if old.sa_sigaction == libc::SIG_IGN {
                continue;
            }
            let handler = move || {
                if !ASKED.swap(true, Ordering::SeqCst) {
                    // Async-signal-safe: one byte, no lock, no allocation.
                    unsafe {
                        let _ = libc::write(fd, [0u8].as_ptr().cast(), 1);
                    }
                } else if sig != libc::SIGHUP {
                    // Default action acts when the handler returns.
                    unsafe {
                        libc::signal(sig, libc::SIG_DFL);
                        libc::raise(sig);
                    }
                }
            };
            if let Err(e) = unsafe { signal_hook_registry::register(sig, handler) } {
                restore_default_handlers();
                return Err(e);
            }
        }
        Ok(Self(reader))
    }

    /// Starts the `signals` thread: it waits for the first byte, sets the flag, then asks `ctx`
    /// for a repaint, in that order.
    pub fn watch(mut self, ctx: egui::Context) -> io::Result<Arc<AtomicBool>> {
        let asked = Arc::new(AtomicBool::new(false));
        let flag = asked.clone();
        let spawned = std::thread::Builder::new()
            .name("signals".into())
            .spawn(move || {
                let mut byte = [0u8; 1];
                if self.0.read_exact(&mut byte).is_err() {
                    return;
                }
                flag.store(true, Ordering::SeqCst);
                ctx.request_repaint();
            });
        if let Err(e) = spawned {
            restore_default_handlers();
            return Err(e);
        }
        Ok(asked)
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    use std::process::{ChildStdin, ChildStdout, Command, ExitStatus, Stdio};
    use std::time::Duration;

    use super::*;

    fn spawn(ignored: &[libc::c_int]) -> Child {
        spawn_mode(ignored, "1")
    }

    fn spawn_mode(ignored: &[libc::c_int], mode: &str) -> Child {
        let ignored = ignored.to_vec();
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args([
            "--exact",
            "signals::tests::child",
            "--ignored",
            "--nocapture",
        ])
        .env("KHZ_TEST_SIGNALS_CHILD", mode)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
        unsafe {
            cmd.pre_exec(move || {
                for sig in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
                    let how = if ignored.contains(&sig) {
                        libc::SIG_IGN
                    } else {
                        libc::SIG_DFL
                    };
                    if libc::signal(sig, how) == libc::SIG_ERR {
                        return Err(io::Error::last_os_error());
                    }
                }
                Ok(())
            });
        }
        let mut child = cmd.spawn().unwrap();
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Child {
            inner: Some(child),
            stdin: Some(stdin),
            stdout,
        }
    }

    struct Child {
        inner: Option<std::process::Child>,
        stdin: Option<ChildStdin>,
        stdout: BufReader<ChildStdout>,
    }

    impl Child {
        fn expect(&mut self, want: &str) {
            let mut line = String::new();
            loop {
                line.clear();
                let n = self.stdout.read_line(&mut line).unwrap();
                assert!(n > 0, "child ended before saying {want:?}");
                if line.trim_end().ends_with(want) {
                    return;
                }
            }
        }

        fn signal(&self, sig: libc::c_int) {
            let pid = self.inner.as_ref().unwrap().id() as libc::pid_t;
            assert_eq!(unsafe { libc::kill(pid, sig) }, 0, "kill {sig}");
        }

        fn line(&mut self, text: &str) {
            let stdin = self.stdin.as_mut().unwrap();
            writeln!(stdin, "{text}").unwrap();
            stdin.flush().unwrap();
        }

        fn finish(mut self) -> ExitStatus {
            drop(self.stdin.take());
            self.inner.take().unwrap().wait().unwrap()
        }
    }

    impl Drop for Child {
        fn drop(&mut self) {
            if let Some(mut child) = self.inner.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }

    #[test]
    fn a_signal_asks_to_quit_and_the_next_ends_the_process() {
        for first in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            for second in [libc::SIGTERM, libc::SIGINT] {
                let mut c = spawn(&[]);
                c.expect("ready");
                c.signal(first);
                c.line("");
                c.expect("asked");
                c.signal(second);
                let status = c.finish();
                assert_eq!(
                    status.signal(),
                    Some(second),
                    "first {first}, second {second}"
                );
            }
        }
    }

    #[test]
    fn a_later_hangup_does_not_cut_the_exit_short() {
        for first in [libc::SIGTERM, libc::SIGHUP] {
            let mut c = spawn(&[]);
            c.expect("ready");
            c.signal(first);
            c.line("");
            c.expect("asked");
            c.signal(libc::SIGHUP);
            c.line("");
            c.expect("alive");
            let status = c.finish();
            assert_eq!(status.signal(), None, "first {first}");
        }
    }

    #[test]
    fn a_signal_ignored_at_the_start_stays_ignored() {
        let mut c = spawn(&[libc::SIGHUP]);
        c.expect("ready");
        c.signal(libc::SIGHUP);
        c.line("");
        c.signal(libc::SIGTERM);
        c.expect("asked");
        c.signal(libc::SIGTERM);
        let status = c.finish();
        assert_eq!(status.signal(), Some(libc::SIGTERM));
    }

    #[test]
    fn restored_handlers_end_the_process_by_the_signal() {
        for sig in [libc::SIGTERM, libc::SIGHUP] {
            let mut c = spawn_mode(&[], "reset");
            c.expect("ready");
            c.signal(sig);
            let status = c.finish();
            assert_eq!(status.signal(), Some(sig), "signal {sig}");
        }

        // SIGHUP ignored at the start stays ignored.
        let mut c = spawn_mode(&[libc::SIGHUP], "reset");
        c.expect("ready");
        c.signal(libc::SIGHUP);
        c.line("");
        c.expect("alive");
        c.signal(libc::SIGTERM);
        let status = c.finish();
        assert_eq!(status.signal(), Some(libc::SIGTERM));
    }

    /// The child process of the tests above: uses no config, library, sound or window.
    #[test]
    #[ignore]
    fn child() {
        let Ok(mode) = std::env::var("KHZ_TEST_SIGNALS_CHILD") else {
            return;
        };
        let mut out = io::stdout().lock();
        let mut stdin = io::stdin().lock();
        let mut read = || {
            let mut s = String::new();
            stdin.read_line(&mut s).unwrap();
        };
        if mode == "reset" {
            let _signals = Signals::install().unwrap();
            restore_default_handlers();
            writeln!(out, "ready").unwrap();
            out.flush().unwrap();
            read();
            writeln!(out, "alive").unwrap();
            out.flush().unwrap();
            read();
            return;
        }
        let signals = Signals::install().unwrap();
        writeln!(out, "ready").unwrap();
        out.flush().unwrap();
        read();

        let ctx = egui::Context::default();
        let (tx, rx) = crossbeam_channel::unbounded();
        let (seen_tx, seen_rx) = crossbeam_channel::bounded::<()>(1);
        ctx.set_request_repaint_callback(move |_| {
            let _ = tx.send(());
            // Holds the signals thread until the flag was read, so a flag stored after the
            // repaint request is seen as false every time.
            let _ = seen_rx.recv_timeout(Duration::from_secs(5));
        });
        let asked = signals.watch(ctx).unwrap();
        rx.recv_timeout(Duration::from_secs(10))
            .expect("repaint requested");
        let got = asked.load(Ordering::SeqCst);
        let _ = seen_tx.send(());
        assert!(got, "the flag was not set before the repaint request");
        writeln!(out, "asked").unwrap();
        out.flush().unwrap();
        read();
        writeln!(out, "alive").unwrap();
        out.flush().unwrap();
        read();
    }
}
