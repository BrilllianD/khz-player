//! Video playback in a separate mpv window (libmpv, feature `video`). Without the feature
//! `open` fails, so callers fall back to audio only.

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

/// The mpv calls the app makes; the libmpv player and the test fake implement it.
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
pub use player::libmpv_version;

/// Opens the video player of this build; its core is closed through `closer`.
#[cfg(feature = "video")]
pub fn open(repaint: egui::Context, closer: Closer) -> anyhow::Result<Box<dyn MpvPort>> {
    Ok(Box::new(player::VideoPlayer::new(repaint, closer)?))
}

/// A build without the `video` feature has no player, so callers play the audio only.
#[cfg(not(feature = "video"))]
pub fn open(_repaint: egui::Context, _closer: Closer) -> anyhow::Result<Box<dyn MpvPort>> {
    Err(anyhow::anyhow!("built without the video feature"))
}

#[cfg(not(feature = "video"))]
pub fn libmpv_version() -> Result<String, String> {
    Err("built without video support".into())
}

#[cfg(all(test, not(feature = "video")))]
mod tests {
    use super::*;

    #[test]
    fn open_fails_without_video() {
        let e = open(egui::Context::default(), Closer::default()).err();
        assert_eq!(
            e.map(|e| format!("{e:#}")),
            Some("built without the video feature".into())
        );
    }

    #[test]
    fn libmpv_version_needs_video() {
        assert_eq!(libmpv_version(), Err("built without video support".into()));
    }
}
