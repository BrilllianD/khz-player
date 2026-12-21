//! Follows the system default sink. A background `sink-watch` thread polls the
//! pulse server for its default sink name; `Follow` decides when the app must
//! reopen the output on it. Only "System default" (`cfg.output_device` None)
//! follows: a named device, video playback and an in-flight reopen never do,
//! and the first observation is only recorded, so startup never reopens.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::Receiver;
use futures_lite::future::block_on;
use pulseaudio::{Client, socket_path_from_env};

/// How often the watcher asks the server for the default sink.
pub const POLL_INTERVAL: Duration = Duration::from_secs(1);

/// Why following is off this frame; every field except `system_default` names
/// something that owns the output.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Gate {
    /// `cfg.output_device` is None.
    pub system_default: bool,
    /// `Backend::Video`: mpv owns playback.
    pub video_owns: bool,
    /// `AudioHandle::reopening() || AudioHandle::device_lost()`.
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
        if self.acted.is_none() {
            // First observation: remember it, never reopen on startup.
            self.acted = Some(seen.to_owned());
            return false;
        }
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
}

impl SinkWatch {
    /// Starts the real pulse poller; the thread idles until `set_active(true)`.
    pub fn spawn(repaint: egui::Context) -> SinkWatch {
        Self::spawn_with(repaint, POLL_INTERVAL, pulse_query())
    }

    fn spawn_with<Q>(repaint: egui::Context, interval: Duration, mut query: Q) -> SinkWatch
    where
        Q: FnMut() -> Option<String> + Send + 'static,
    {
        let active = Arc::new(AtomicBool::new(false));
        let (tx, rx) = crossbeam_channel::unbounded();
        let thread_active = Arc::clone(&active);
        thread::Builder::new()
            .name("sink-watch".into())
            .spawn(move || {
                let mut last: Option<String> = None;
                while Arc::strong_count(&thread_active) > 1 {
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
            })
            .expect("spawn sink-watch");
        Self {
            active,
            rx,
            latest: None,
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

/// Asks one owned pulse client for the server's default sink name. Without a
/// pulse socket, or for 30 s after a failed connect, it answers None.
fn pulse_query() -> impl FnMut() -> Option<String> + Send {
    let mut client: Option<Client> = None;
    let mut retry_at: Option<Instant> = None;
    move || {
        let now = Instant::now();
        if retry_at.is_some_and(|at| now < at) {
            return None;
        }
        if client.is_none() {
            socket_path_from_env()?;
            match Client::from_env(c"khz-player-sink-watch") {
                Ok(c) => client = Some(c),
                Err(e) => {
                    retry_at = Some(now + Duration::from_secs(30));
                    tracing::debug!("pulse client: {e}");
                    return None;
                }
            }
        }
        let c = client.as_ref()?;
        match block_on(c.server_info()) {
            Ok(info) => info
                .default_sink_name
                .and_then(|name| name.to_str().ok().map(str::to_owned)),
            Err(e) => {
                // The connection is gone: reconnect on the next call.
                client = None;
                tracing::debug!("pulse server info: {e}");
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
        let deadline = Instant::now() + Duration::from_secs(1);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let value = watch.rx.recv_timeout(left).expect("no B within 1 s");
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
        thread::sleep(Duration::from_millis(20));
        let idle = calls.load(Ordering::Relaxed);
        thread::sleep(Duration::from_millis(50));
        assert_eq!(calls.load(Ordering::Relaxed), idle);
    }
}
