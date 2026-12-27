//! `MpvPort` for tests: logs the calls, replays queued events.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use super::{MpvPort, VideoEvent};

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum MpvCall {
    Load {
        path: PathBuf,
        play: bool,
        start: Duration,
    },
    Play,
    Pause,
    Stop,
    Seek(Duration),
    SeekRel(i64),
    SetVolume {
        volume: f32,
        sleep_gain: f32,
    },
    SetSpeed {
        speed: f32,
        pitch_correction: bool,
    },
    SetDevice(Option<String>),
    Raise,
    ShowText(String),
}

/// Told of each call as it happens, and `None` when the app's port (from `port`) is dropped.
type Observer = Box<dyn FnMut(Option<&MpvCall>) + Send>;

#[derive(Default)]
struct Inner {
    observer: Option<Observer>,
    calls: Vec<MpvCall>,
    events: Vec<VideoEvent>,
    position: Duration,
    /// Loads through the current port.
    loads: u32,
    /// `begin` was called since the last load.
    begun: bool,
}

/// Clones share one log, so a test keeps one and hands `port()` to the app.
/// Only a port reports its drop to the observer; a plain clone does not.
#[derive(Clone, Default)]
pub(crate) struct FakeMpv(Arc<Mutex<Inner>>, bool);

impl FakeMpv {
    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap()
    }

    /// The handle the app owns: dropping it means the app closed mpv.
    pub(crate) fn port(&self) -> Self {
        self.inner().loads = 0;
        Self(Arc::clone(&self.0), true)
    }

    /// Runs the observer without the lock held, so it may use the fake.
    fn notify(&self, c: Option<&MpvCall>) {
        let Ok(mut inner) = self.0.lock() else { return };
        let Some(mut f) = inner.observer.take() else {
            return;
        };
        drop(inner);
        f(c);
        if let Ok(mut inner) = self.0.lock() {
            inner.observer.get_or_insert(f);
        }
    }

    fn call(&self, c: MpvCall) {
        self.notify(Some(&c));
        self.inner().calls.push(c);
    }

    /// Lets a test put the calls in one log with what else the app does.
    pub(crate) fn observe(&self, f: impl FnMut(Option<&MpvCall>) + Send + 'static) {
        self.inner().observer = Some(Box::new(f));
    }

    /// The calls since the last take.
    pub(crate) fn take_calls(&self) -> Vec<MpvCall> {
        std::mem::take(&mut self.inner().calls)
    }

    /// Queues an event for the next `poll`.
    pub(crate) fn emit(&self, ev: VideoEvent) {
        self.inner().events.push(ev);
    }

    /// mpv begins the newest load, as its start-file event tells.
    pub(crate) fn begin(&self) {
        self.inner().begun = true;
    }

    pub(crate) fn set_position(&self, d: Duration) {
        self.inner().position = d;
    }
}

impl Drop for FakeMpv {
    fn drop(&mut self) {
        // `notify` never panics on a poisoned lock: a panic here while a test unwinds would abort.
        if self.1 {
            self.notify(None);
        }
    }
}

impl MpvPort for FakeMpv {
    fn load(&self, path: &Path, play: bool, start: Duration) {
        {
            let mut inner = self.inner();
            inner.loads += 1;
            inner.begun = false;
        }
        self.call(MpvCall::Load {
            path: path.to_path_buf(),
            play,
            start,
        });
    }

    fn play(&self) {
        self.call(MpvCall::Play);
    }

    fn pause(&self) {
        self.call(MpvCall::Pause);
    }

    fn stop(&self) {
        self.call(MpvCall::Stop);
    }

    fn seek(&self, to: Duration) {
        self.call(MpvCall::Seek(to));
    }

    fn seek_rel(&self, ms: i64) {
        self.call(MpvCall::SeekRel(ms));
    }

    fn set_volume(&self, volume: f32, sleep_gain: f32) {
        self.call(MpvCall::SetVolume { volume, sleep_gain });
    }

    fn set_speed(&self, speed: f32, pitch_correction: bool) {
        self.call(MpvCall::SetSpeed {
            speed,
            pitch_correction,
        });
    }

    fn set_device(&self, dev: Option<&str>) {
        self.call(MpvCall::SetDevice(dev.map(str::to_owned)));
    }

    fn held_up(&self) -> bool {
        let inner = self.inner();
        inner.loads > 1 && !inner.begun
    }

    fn raise(&self) {
        self.call(MpvCall::Raise);
    }

    fn show_text(&self, text: &str) {
        self.call(MpvCall::ShowText(text.to_string()));
    }

    fn position(&self) -> Duration {
        self.inner().position
    }

    fn poll(&self) -> Vec<VideoEvent> {
        std::mem::take(&mut self.inner().events)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fake_logs_calls_and_replays_events() {
        let fake = FakeMpv::default();
        let port: Box<dyn MpvPort> = Box::new(fake.clone());
        port.load(Path::new("/a.mkv"), true, Duration::ZERO);
        port.pause();
        port.set_device(Some("sink"));
        assert_eq!(
            fake.take_calls(),
            [
                MpvCall::Load {
                    path: "/a.mkv".into(),
                    play: true,
                    start: Duration::ZERO,
                },
                MpvCall::Pause,
                MpvCall::SetDevice(Some("sink".into())),
            ]
        );
        assert!(fake.take_calls().is_empty());

        fake.emit(VideoEvent::WindowClosed);
        assert!(matches!(port.poll()[..], [VideoEvent::WindowClosed]));
        assert!(port.poll().is_empty());

        fake.set_position(Duration::from_secs(3));
        assert_eq!(port.position(), Duration::from_secs(3));
        assert!(fake.take_calls().is_empty());
    }
}
