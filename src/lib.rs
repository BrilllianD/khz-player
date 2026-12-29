//! khz-player library crate: everything except the entry point; only what `main.rs` and the benches use is public.

mod app;
mod audio;
mod config;
mod dialog;
mod download;
mod eq_presets;
mod fonts;
mod job;
mod library;
#[cfg_attr(not(test), expect(dead_code, reason = "used from yman 255, task 2"))]
mod library_watch;
mod m3u;
mod mpris;
mod playlist;
mod shortcuts;
mod theme;
mod theme_watch;
mod ui;
mod video;

pub use app::{App, initial_viewport};
pub use audio::{
    decoder::Decoder,
    dsp::{EqParams, Equalizer},
    resample::Resampler,
    spectrum::Spectrum,
};
pub use config::{Config, migrate_legacy_dirs, project_dirs};
pub use download::{sweep_stale_jobs, temp_root};
pub use library::Track;
pub use mpris::{Forward, OWNER_WAIT, forward_to_running};
pub use theme::Theme;

/// Library tree items the benches drive.
pub mod library_panel {
    pub use crate::ui::key_menu::KeyMenu;
    pub use crate::ui::library_panel::{Cache, Spec, refresh, tree};
}
