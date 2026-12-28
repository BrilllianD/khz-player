//! Video playback in a separate mpv window (libmpv, feature `video`). Without the feature
//! `VideoPlayer` is a stub whose `new` fails, so callers fall back to audio only.

use std::path::Path;
use std::time::Duration;

#[cfg_attr(not(feature = "video"), allow(dead_code))]
mod close;
#[cfg_attr(not(feature = "video"), allow(dead_code))]
mod events;
#[cfg_attr(not(feature = "video"), allow(dead_code))]
mod hypr;
pub use close::Closer;
pub use events::VideoEvent;

/// The mpv calls the app makes; `VideoPlayer` and the test fake implement it.
pub trait MpvPort {
    fn load(&self, path: &Path, play: bool, start: Duration);
    fn play(&self);
    fn pause(&self);
    fn stop(&self);
    fn seek(&self, to: Duration);
    fn seek_rel(&self, ms: i64);
    fn set_volume(&self, v: f32, sleep_gain: f32);
    fn set_speed(&self, speed: f32, pitch_correction: bool);
    fn set_device(&self, dev: Option<&str>);
    /// The newest load went into an mpv that already had a file, and mpv has not begun it:
    /// that file may keep mpv from ever getting to it.
    fn held_up(&self) -> bool;
    fn raise(&self);
    /// Shows `text` over the video for a moment.
    fn show_text(&self, text: &str);
    fn position(&self) -> Duration;
    fn poll(&self) -> Vec<VideoEvent>;
}

#[cfg(test)]
mod fake;
#[cfg(test)]
pub(crate) use fake::{FakeMpv, MpvCall};

#[cfg(feature = "video")]
mod player;
#[cfg(feature = "video")]
pub use player::{VideoPlayer, libmpv_version};

#[cfg(not(feature = "video"))]
pub use stub::{VideoPlayer, libmpv_version};

#[cfg(not(feature = "video"))]
mod stub {
    use std::path::Path;
    use std::time::Duration;

    use super::{Closer, MpvPort, VideoEvent};

    pub fn libmpv_version() -> Result<String, String> {
        Err("built without video support".into())
    }

    /// Placeholder in builds without the `video` feature; it cannot be constructed.
    pub struct VideoPlayer {
        never: std::convert::Infallible,
    }

    impl VideoPlayer {
        pub fn new(_repaint: egui::Context, _closer: Closer) -> anyhow::Result<Self> {
            Err(anyhow::anyhow!("built without the video feature"))
        }
    }

    impl MpvPort for VideoPlayer {
        fn load(&self, _path: &Path, _play: bool, _start: Duration) {
            match self.never {}
        }
        fn play(&self) {
            match self.never {}
        }
        fn pause(&self) {
            match self.never {}
        }
        fn stop(&self) {
            match self.never {}
        }
        fn seek(&self, _to: Duration) {
            match self.never {}
        }
        fn seek_rel(&self, _ms: i64) {
            match self.never {}
        }
        fn set_volume(&self, _v: f32, _sleep_gain: f32) {
            match self.never {}
        }
        fn set_speed(&self, _speed: f32, _pitch_correction: bool) {
            match self.never {}
        }
        fn set_device(&self, _dev: Option<&str>) {
            match self.never {}
        }
        fn held_up(&self) -> bool {
            match self.never {}
        }
        fn raise(&self) {
            match self.never {}
        }
        fn show_text(&self, _text: &str) {
            match self.never {}
        }
        fn position(&self) -> Duration {
            match self.never {}
        }
        fn poll(&self) -> Vec<VideoEvent> {
            match self.never {}
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn new_fails_without_video() {
            assert!(VideoPlayer::new(egui::Context::default(), Closer::default()).is_err());
        }

        #[test]
        fn libmpv_version_needs_video() {
            assert_eq!(libmpv_version(), Err("built without video support".into()));
        }
    }
}
