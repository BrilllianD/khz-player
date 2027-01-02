use std::path::PathBuf;
use std::time::Instant;

use super::{Confirm, JumpState, Prompt};
use crate::library::Track;
use crate::playlist::Move;
use crate::shortcuts::Action;
use crate::ui::info_dialog::{InfoEdit, InfoFile};
use crate::ui::settings::Section;
use crate::ui::tag_dialog::TagDialog;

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
    /// The fields of that dialog, while they are open.
    pub info_edit: Option<InfoEdit>,
    /// What the file of that dialog tells, once read; asked anew at each opening.
    pub(crate) info_file: Option<InfoFile>,
    /// The window that edits the tags of several files.
    pub tags: Option<TagDialog>,
    /// The settings dialog.
    pub settings_open: bool,
    /// The section Settings shows when it is painted next; `None` keeps the last one.
    pub(crate) settings_section: Option<Section>,
    /// The downloads dialog.
    pub jobs_open: bool,
    /// The download row Downloads still has to scroll to; `None` leaves its list where it is.
    pub(crate) jobs_row: Option<u64>,
    /// The newest download when Downloads was opened: a newer one brings the list to its top.
    pub(crate) jobs_newest: u64,
    /// The About dialog.
    pub about_open: bool,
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
            // `info` gates it: there are no fields without the dialog.
            info_edit: _,
            info_file: _,
            tags,
            settings_open,
            settings_section: _,
            jobs_open,
            jobs_row: _,
            jobs_newest: _,
            about_open,
        } = self;
        prompt.is_some()
            || confirm.is_some()
            || jump.is_some()
            || info.is_some()
            || tags.is_some()
            || *settings_open
            || *jobs_open
            || *about_open
    }
}

impl UiState {
    /// The track changed: a press held on the seek bar no longer has one to seek.
    pub(super) fn drop_seek_press(&mut self) {
        self.seek_drag = None;
        if self.seek_press.is_some() {
            self.seek_press = Some(false);
        }
    }
}

/// Per-frame UI state of [`App`](super::App): what the panels and modals show.
pub struct UiState {
    pub cover_tex: crate::ui::cover::CoverTexture,
    pub info_cover: crate::ui::cover::CoverTexture,
    /// While dragging the seek bar: fraction 0..1.
    pub seek_drag: Option<f32>,
    /// The press held on the seek bar: `None` with the button up, `Some(true)` while it is for the
    /// present track, `Some(false)` once the track changed.
    pub seek_press: Option<bool>,
    /// When a key last moved the position; the seek popup shows for `VALUE_POPUP` after it.
    pub seek_key_at: Option<Instant>,
    /// When a key or the wheel last changed the volume; the volume popup shows for `VALUE_POPUP`
    /// after it.
    pub volume_key_at: Option<Instant>,
    /// While dragging the speed slider: the value it shows; applied on release.
    pub speed_drag: Option<f32>,
    /// While dragging the interface scale slider: the value it shows; applied on release.
    pub scale_drag: Option<f32>,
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
    pub toasts: Vec<(String, Instant, Severity)>,
    /// Scroll the playlist to this row on the next frame.
    pub scroll_to: Option<(usize, ScrollMode)>,
    /// The playlist has keyboard focus (set by clicks in its panel).
    pub playlist_focus: bool,
    /// The library tree has keyboard focus (set by clicks in its panel).
    pub library_focus: bool,
    /// Ctrl+F: the library panel focuses its search field on its next draw.
    pub library_search_focus: bool,
    /// Keyboard focus came from Tab: global keys wait until a click, Esc or focus loss.
    pub key_nav: bool,
    /// The context menu asked for and opened by the keyboard.
    pub key_menu: crate::ui::key_menu::KeyMenu,
    /// Rows that fit in the playlist view; written by the panel each frame.
    pub playlist_page_rows: usize,
    /// The effect on the playlist rows after a removal.
    pub row_motion: crate::ui::row_motion::Motion,
    /// A key just moved the playlist cursor to this row.
    pub cursor_moved: Option<usize>,
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            cover_tex: crate::ui::cover::CoverTexture::new("cover"),
            info_cover: crate::ui::cover::CoverTexture::new("info-cover"),
            seek_drag: None,
            seek_press: None,
            seek_key_at: None,
            volume_key_at: None,
            speed_drag: None,
            scale_drag: None,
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
            key_menu: Default::default(),
            playlist_page_rows: 1,
            row_motion: Default::default(),
            cursor_moved: None,
        }
    }
}

impl UiState {
    /// `frame_actions`' focus flag: the playlist or the library tree takes the row keys. A
    /// playlist that is not painted takes none, though it keeps its focus.
    pub fn rows_focus(&self, playlist_shown: bool) -> bool {
        self.library_focus || self.playlist_focus && playlist_shown
    }
}

/// What a toast reports; picks its border colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Failure,
    Notice,
    /// A failed download: a failure that also offers the way to Downloads, at the `id` of its row.
    DownloadFailed(u64),
}

/// Where a scrolled-to row lands in the view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollMode {
    /// A third of the way down.
    Third,
    /// The nearest edge, so stepping row by row does not jump.
    Nearest,
}

#[derive(Debug, PartialEq)]
pub enum Act {
    Add(Vec<usize>),
    Replace(Vec<usize>),
    /// Queue library tracks in the active playlist.
    Enqueue(Vec<usize>),
    /// Open the file info dialog for one track (library index).
    Info(usize),
    /// Open the window that edits the tags of these tracks (library indices).
    EditTags(Vec<usize>),
}

/// What a row key means in the library tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TreeKey {
    Cursor(Move, bool),
    SelectAll,
    Add,
    Enqueue,
    Ignore,
}

/// None: not a tree key (or no tree focus); dispatch the action as usual.
pub fn tree_key(a: Action, library_focus: bool) -> Option<TreeKey> {
    if !library_focus {
        return None;
    }
    Some(match a {
        Action::Cursor(mv, extend) => TreeKey::Cursor(mv, extend),
        Action::SelectAll => TreeKey::SelectAll,
        Action::PlaySelected => TreeKey::Add,
        Action::EnqueueSelected => TreeKey::Enqueue,
        Action::RemoveSelected | Action::MoveSelected(_) => TreeKey::Ignore,
        _ => return None,
    })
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
        assert!(!ui.modals.about_open);
        assert!(!ui.prompt_keep_video);
        assert!(!ui.playlist_focus);
        assert!(!ui.library_focus);
        assert!(!ui.rows_focus(true));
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
                tags: Some(TagDialog::new(Vec::new(), &egui::Context::default())),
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
            Modals {
                about_open: true,
                ..d()
            },
        ];
        for (i, m) in opens.iter().enumerate() {
            assert!(m.any_open(), "modal {i}");
        }
    }

    #[test]
    fn tree_key_maps_row_keys() {
        let cases = [
            (
                Action::Cursor(Move::By(1), false),
                TreeKey::Cursor(Move::By(1), false),
            ),
            (
                Action::Cursor(Move::Last, true),
                TreeKey::Cursor(Move::Last, true),
            ),
            (Action::SelectAll, TreeKey::SelectAll),
            (Action::PlaySelected, TreeKey::Add),
            (Action::EnqueueSelected, TreeKey::Enqueue),
            (Action::RemoveSelected, TreeKey::Ignore),
            (Action::MoveSelected(-1), TreeKey::Ignore),
            (Action::MoveSelected(1), TreeKey::Ignore),
        ];
        for (a, k) in cases {
            assert_eq!(tree_key(a, true), Some(k), "{a:?}");
        }
        for a in [
            Action::TogglePlay,
            Action::SeekRel(5000),
            Action::VolumeDelta(0.02),
            Action::FocusLibrarySearch,
        ] {
            assert_eq!(tree_key(a, true), None, "{a:?}");
        }
        assert_eq!(tree_key(Action::RemoveSelected, false), None);
    }
}
