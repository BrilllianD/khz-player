use std::path::PathBuf;
use std::time::Instant;

use super::{Confirm, JumpState, Prompt};
use crate::library::Track;

/// The open state of every modal. Opened only by the `App` openers; the UI closes one by
/// writing `None` or `false`.
#[derive(Default)]
pub struct Modals {
    /// The text prompt.
    pub prompt: Option<Prompt>,
    /// The yes/no question before a playlist is deleted or cleared.
    pub confirm: Option<Confirm>,
    /// The jump-to-track dialog.
    pub jump: Option<JumpState>,
    /// The track shown in the file info dialog.
    pub info: Option<Track>,
    /// The settings dialog.
    pub settings_open: bool,
    /// The downloads dialog.
    pub jobs_open: bool,
}

impl Modals {
    /// True while any modal is open: global shortcuts are suspended.
    pub fn any_open(&self) -> bool {
        // Exhaustive, so a new modal field fails to compile until it is gated.
        let Modals {
            prompt,
            confirm,
            jump,
            info,
            settings_open,
            jobs_open,
        } = self;
        prompt.is_some()
            || confirm.is_some()
            || jump.is_some()
            || info.is_some()
            || *settings_open
            || *jobs_open
    }
}

/// Per-frame UI state of [`App`](super::App): what the panels and modals show.
pub struct UiState {
    pub cover_tex: crate::ui::cover::CoverTexture,
    pub info_cover: crate::ui::cover::CoverTexture,
    /// While dragging the seek bar: fraction 0..1.
    pub seek_drag: Option<f32>,
    /// While dragging the speed slider: the value it shows; applied on release.
    pub speed_drag: Option<f32>,
    /// When the engine's speed was first seen differing from the configured
    /// one; bounds how long the UI waits for the engine to publish.
    pub speed_wait_since: Option<Instant>,
    pub marquee_start: Instant,
    pub library_search: String,
    pub library_cache: crate::ui::library_panel::Cache,
    pub prompt_keep_video: bool,
    /// Which modal dialogs are open.
    pub modals: Modals,
    /// Cover image of the track in the info dialog; set by the cover thread.
    pub info_art: Option<PathBuf>,
    pub toasts: Vec<(String, Instant)>,
    /// Scroll the playlist to this row on the next frame.
    pub scroll_to: Option<(usize, crate::ui::playlist_panel::ScrollMode)>,
    /// The playlist has keyboard focus (set by clicks in its panel).
    pub playlist_focus: bool,
    /// The library tree has keyboard focus (set by clicks in its panel).
    pub library_focus: bool,
    /// Ctrl+F: the library panel focuses its search field on its next draw.
    pub library_search_focus: bool,
    /// Keyboard focus came from Tab: global keys wait until a click, Esc or focus loss.
    pub key_nav: bool,
    /// Rows that fit in the playlist view; written by the panel each frame.
    pub playlist_page_rows: usize,
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            cover_tex: crate::ui::cover::CoverTexture::new("cover"),
            info_cover: crate::ui::cover::CoverTexture::new("info-cover"),
            seek_drag: None,
            speed_drag: None,
            speed_wait_since: None,
            marquee_start: Instant::now(),
            library_search: String::new(),
            library_cache: Default::default(),
            prompt_keep_video: false,
            modals: Modals::default(),
            info_art: None,
            toasts: Vec::new(),
            scroll_to: None,
            playlist_focus: false,
            library_focus: false,
            library_search_focus: false,
            key_nav: false,
            playlist_page_rows: 1,
        }
    }
}

impl UiState {
    /// `frame_actions`' focus flag: the playlist or the library tree takes the row keys.
    pub fn rows_focus(&self) -> bool {
        self.playlist_focus || self.library_focus
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::PromptKind;

    #[test]
    fn default_matches_app_new() {
        let ui = UiState::default();
        assert_eq!(ui.playlist_page_rows, 1);
        assert!(ui.modals.prompt.is_none());
        assert!(ui.modals.confirm.is_none());
        assert!(ui.modals.jump.is_none());
        assert!(ui.modals.info.is_none());
        assert!(ui.info_art.is_none());
        assert!(ui.scroll_to.is_none());
        assert!(ui.seek_drag.is_none());
        assert!(ui.toasts.is_empty());
        assert!(ui.library_search.is_empty());
        assert!(!ui.modals.settings_open);
        assert!(!ui.modals.jobs_open);
        assert!(!ui.prompt_keep_video);
        assert!(!ui.playlist_focus);
        assert!(!ui.library_focus);
        assert!(!ui.rows_focus());
        assert!(!ui.library_search_focus);
        assert!(!ui.key_nav);
        assert!(!ui.modals.any_open());
    }

    #[test]
    fn any_open_sees_each_modal() {
        let d = Modals::default;
        let opens = [
            Modals {
                prompt: Some(Prompt {
                    kind: PromptKind::AddPath,
                    text: String::new(),
                    focus: false,
                }),
                ..d()
            },
            Modals {
                confirm: Some(Confirm::ClearPlaylist(0)),
                ..d()
            },
            Modals {
                jump: Some(JumpState::default()),
                ..d()
            },
            Modals {
                info: Some(Track::default()),
                ..d()
            },
            Modals {
                settings_open: true,
                ..d()
            },
            Modals {
                jobs_open: true,
                ..d()
            },
        ];
        for (i, m) in opens.iter().enumerate() {
            assert!(m.any_open(), "modal {i}");
        }
    }
}
