//! Global keyboard shortcuts (Winamp layout).

use std::time::Duration;

use egui::{Key, Modifiers};

use crate::playlist::{Move, Repeat};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Action {
    Prev,
    Play,
    /// Winamp's C: pause, or resume when paused.
    PauseToggle,
    Stop,
    Next,
    TogglePlay,
    SeekRel(i64),
    VolumeDelta(f32),
    CycleRepeat,
    ToggleShuffle,
    ToggleEq,
    TogglePlaylist,
    ToggleLibrary,
    AddFiles,
    /// Ctrl+L: download a URL with yt-dlp.
    DownloadUrl,
    Jump,
    RemoveSelected,
    /// Ctrl+Z: bring back the rows last removed from a playlist, or the playlist last deleted.
    UndoRemove,
    /// Shift+Backspace: switch the speed mode between varispeed and tempo.
    ToggleSpeedMode,
    /// F1 or a click on the version: the About window.
    About,
    /// Shift+F10: the context menu of the cursor row in the focused list.
    ContextMenu,
    /// Q: queue or unqueue the selection.
    EnqueueSelected,
    /// Ctrl+V: stop when the current track ends (toggle).
    StopAfterCurrent,
    /// Ctrl+S: start or cancel the sleep timer.
    SleepTimer,
    PlaySelected,
    /// Alt+3: file info of the cursor track (or the playing one).
    FileInfo,
    SelectAll,
    Settings,
    /// Elapsed / remaining time on the digits.
    ToggleTimeDisplay,
    /// Ctrl+D: UI at double size (toggle).
    ToggleDoubleSize,
    /// Ctrl+0: interface scale back to 1, double size off.
    ResetScale,
    /// Alt+V: raise the video window.
    ShowVideo,
    /// Move the playlist cursor; the bool extends the selection (Shift).
    Cursor(Move, bool),
    /// Move the selected block one row: -1 up, +1 down.
    MoveSelected(isize),
    /// MPRIS Play: start or resume; never restarts a playing track.
    Resume,
    /// MPRIS Pause: pause only, never resumes.
    Pause,
    /// MPRIS Seek: relative offset in microseconds; past the end of the track skips to the next.
    SeekOrNext(i64),
    /// MPRIS SetPosition: absolute position.
    SeekTo(Duration),
    /// MPRIS Volume: absolute volume.
    SetVolume(f32),
    /// MPRIS Shuffle.
    SetShuffle(bool),
    /// MPRIS LoopStatus.
    SetRepeat(Repeat),
    /// Ctrl+F: focus the library search (shows the library when hidden).
    FocusLibrarySearch,
    /// Ctrl+PgDn: next playlist tab, wrapping to the first.
    NextPlaylist,
    /// Ctrl+PgUp: previous playlist tab, wrapping to the last.
    PrevPlaylist,
    /// `]` / `[`: speed up / down by this many `SPEED_STEP`s.
    SpeedDelta(i8),
    /// Backspace or a click on the speed mark: back to 1.0.
    SpeedReset,
    /// Settings slider and MPRIS SetRate (Slice 3): absolute speed, snapped by the app.
    SetSpeed(f32),
}

/// Matching is exact on Alt and Shift (see `binding_matches`), so no two rows of a table match
/// the same press and row order inside a table does not matter (test `rows_never_overlap`).
/// `PLAYLIST_BINDINGS` wins over `BINDINGS` only because `collect` scans it first.
const BINDINGS: &[(Modifiers, Key, Action)] = &[
    (Modifiers::NONE, Key::Z, Action::Prev),
    (Modifiers::NONE, Key::X, Action::Play),
    (Modifiers::NONE, Key::C, Action::PauseToggle),
    (Modifiers::ALT, Key::V, Action::ShowVideo),
    (Modifiers::NONE, Key::V, Action::Stop),
    (Modifiers::NONE, Key::B, Action::Next),
    (Modifiers::NONE, Key::Space, Action::TogglePlay),
    (Modifiers::NONE, Key::ArrowLeft, Action::SeekRel(-5000)),
    (Modifiers::NONE, Key::ArrowRight, Action::SeekRel(5000)),
    (Modifiers::NONE, Key::ArrowUp, Action::VolumeDelta(0.02)),
    (Modifiers::NONE, Key::ArrowDown, Action::VolumeDelta(-0.02)),
    (Modifiers::NONE, Key::Plus, Action::VolumeDelta(0.02)),
    (Modifiers::NONE, Key::Equals, Action::VolumeDelta(0.02)),
    (Modifiers::NONE, Key::Minus, Action::VolumeDelta(-0.02)),
    (Modifiers::NONE, Key::R, Action::CycleRepeat),
    (Modifiers::NONE, Key::S, Action::ToggleShuffle),
    (Modifiers::ALT, Key::G, Action::ToggleEq),
    (Modifiers::ALT, Key::E, Action::TogglePlaylist),
    (Modifiers::ALT, Key::L, Action::ToggleLibrary),
    (Modifiers::ALT, Key::Num3, Action::FileInfo),
    (Modifiers::NONE, Key::L, Action::AddFiles),
    (Modifiers::NONE, Key::J, Action::Jump),
    (Modifiers::CTRL, Key::L, Action::DownloadUrl),
    (Modifiers::CTRL, Key::P, Action::Settings),
    (Modifiers::CTRL, Key::T, Action::ToggleTimeDisplay),
    (Modifiers::CTRL, Key::S, Action::SleepTimer),
    (Modifiers::CTRL, Key::D, Action::ToggleDoubleSize),
    (Modifiers::CTRL, Key::Num0, Action::ResetScale),
    (Modifiers::CTRL, Key::F, Action::FocusLibrarySearch),
    (Modifiers::CTRL, Key::PageDown, Action::NextPlaylist),
    (Modifiers::CTRL, Key::PageUp, Action::PrevPlaylist),
    (Modifiers::CTRL, Key::Z, Action::UndoRemove),
    (Modifiers::NONE, Key::CloseBracket, Action::SpeedDelta(1)),
    (Modifiers::NONE, Key::OpenBracket, Action::SpeedDelta(-1)),
    (Modifiers::NONE, Key::Backspace, Action::SpeedReset),
    (Modifiers::SHIFT, Key::Backspace, Action::ToggleSpeedMode),
    (Modifiers::NONE, Key::F1, Action::About),
];

/// Consumed before BINDINGS while the playlist has focus (set by a click in it): the cursor
/// keys and the keys that act on its rows. Matching is exact on Alt and Shift, so row order
/// does not matter (see the note at `BINDINGS`).
const PLAYLIST_BINDINGS: &[(Modifiers, Key, Action)] = &[
    (Modifiers::CTRL, Key::A, Action::SelectAll),
    (Modifiers::CTRL, Key::ArrowUp, Action::MoveSelected(-1)),
    (Modifiers::CTRL, Key::ArrowDown, Action::MoveSelected(1)),
    (
        Modifiers::SHIFT,
        Key::ArrowUp,
        Action::Cursor(Move::By(-1), true),
    ),
    (
        Modifiers::SHIFT,
        Key::ArrowDown,
        Action::Cursor(Move::By(1), true),
    ),
    (
        Modifiers::SHIFT,
        Key::PageUp,
        Action::Cursor(Move::Page(-1), true),
    ),
    (
        Modifiers::SHIFT,
        Key::PageDown,
        Action::Cursor(Move::Page(1), true),
    ),
    (
        Modifiers::SHIFT,
        Key::Home,
        Action::Cursor(Move::First, true),
    ),
    (Modifiers::SHIFT, Key::End, Action::Cursor(Move::Last, true)),
    (
        Modifiers::NONE,
        Key::ArrowUp,
        Action::Cursor(Move::By(-1), false),
    ),
    (
        Modifiers::NONE,
        Key::ArrowDown,
        Action::Cursor(Move::By(1), false),
    ),
    (
        Modifiers::NONE,
        Key::PageUp,
        Action::Cursor(Move::Page(-1), false),
    ),
    (
        Modifiers::NONE,
        Key::PageDown,
        Action::Cursor(Move::Page(1), false),
    ),
    (
        Modifiers::NONE,
        Key::Home,
        Action::Cursor(Move::First, false),
    ),
    (Modifiers::NONE, Key::End, Action::Cursor(Move::Last, false)),
    (Modifiers::NONE, Key::Q, Action::EnqueueSelected),
    (Modifiers::NONE, Key::Delete, Action::RemoveSelected),
    (Modifiers::NONE, Key::Enter, Action::PlaySelected),
    (Modifiers::SHIFT, Key::F10, Action::ContextMenu),
];

/// The rows of the About window's key list: what the keys of these actions do.
const MAIN_KEYS: &[(&[Action], &str)] = &[
    (
        &[
            Action::Prev,
            Action::Play,
            Action::PauseToggle,
            Action::Stop,
            Action::Next,
        ],
        "Previous, play, pause / resume, stop, next",
    ),
    (&[Action::TogglePlay], "Play / pause"),
    (
        &[Action::SeekRel(-5000), Action::SeekRel(5000)],
        "Seek 5 s back / forward",
    ),
    (&[Action::VolumeDelta(0.02)], "Volume up"),
    (&[Action::VolumeDelta(-0.02)], "Volume down"),
    (
        &[Action::SpeedDelta(1), Action::SpeedDelta(-1)],
        "Speed up / down",
    ),
    (&[Action::SpeedReset], "Normal speed"),
    (&[Action::ToggleSpeedMode], "Switch the speed mode"),
    (&[Action::CycleRepeat], "Cycle repeat"),
    (&[Action::ToggleShuffle], "Shuffle"),
    (&[Action::AddFiles], "Add files"),
    (&[Action::DownloadUrl], "Download a URL"),
    (&[Action::Jump], "Jump to a track"),
    (&[Action::FocusLibrarySearch], "Search the library"),
    (&[Action::RemoveSelected], "Remove (in the playlist)"),
    (&[Action::EnqueueSelected], "Queue (in the playlist)"),
    (&[Action::ContextMenu], "Context menu (in a list)"),
    (
        &[Action::UndoRemove],
        "Undo a removal or a deleted playlist",
    ),
    (
        &[
            Action::ToggleEq,
            Action::TogglePlaylist,
            Action::ToggleLibrary,
        ],
        "Equalizer / playlist / library",
    ),
    (&[Action::FileInfo], "File info"),
    (&[Action::Settings], "Settings"),
    (&[Action::ToggleDoubleSize], "Double size"),
    (&[Action::About], "About"),
];

/// A binding as the man page spells it.
pub fn key_text(m: Modifiers, k: Key) -> String {
    let word = match k {
        Key::PageUp => "PgUp",
        Key::PageDown => "PgDn",
        Key::Delete => "Del",
        Key::Plus => "+",
        Key::Equals => "=",
        Key::Minus => "-",
        Key::OpenBracket => "[",
        Key::CloseBracket => "]",
        other => other.name(),
    };
    let mut s = String::new();
    if m.ctrl || m.command {
        s.push_str("Ctrl+");
    }
    if m.alt {
        s.push_str("Alt+");
    }
    if m.shift {
        s.push_str("Shift+");
    }
    s + word
}

/// The key list of the About window: the keys of each row, from the binding tables, and what
/// they do.
pub fn main_keys() -> Vec<(String, &'static str)> {
    MAIN_KEYS
        .iter()
        .map(|&(actions, text)| {
            let keys: Vec<String> = actions
                .iter()
                .flat_map(|a| {
                    BINDINGS
                        .iter()
                        .chain(PLAYLIST_BINDINGS)
                        .filter(move |(.., b)| b == a)
                        .map(|&(m, k, _)| key_text(m, k))
                })
                .collect();
            (keys.join(", "), text)
        })
        .collect()
}

/// Ctrl+V, for `key_of`. `collect` fires this action on the release of V, so it must stay out of
/// the scanned tables or it would fire twice.
const STOP_AFTER_KEY: (Modifiers, Key, Action) =
    (Modifiers::CTRL, Key::V, Action::StopAfterCurrent);

/// The first key bound to `a`, as the man page spells it; panics in debug builds when none is.
pub fn key_of(a: Action) -> String {
    let key = BINDINGS
        .iter()
        .chain(PLAYLIST_BINDINGS)
        .chain([&STOP_AFTER_KEY])
        .find(|(.., b)| *b == a)
        .map(|&(m, k, _)| key_text(m, k));
    debug_assert!(key.is_some(), "no key is bound to {a:?}");
    key.unwrap_or_default()
}

/// `text` with its key: "Library (Alt+L)".
pub fn hint(text: &str, a: Action) -> String {
    let key = key_of(a);
    if key.is_empty() {
        text.to_owned()
    } else {
        format!("{text} ({key})")
    }
}

/// Consumes the presses of the global keys bound to `a`; true for a fresh one, not a repeat.
/// For a dialog, where `collect` does not run.
pub fn pressed(ctx: &egui::Context, a: Action) -> bool {
    ctx.input_mut(|i| {
        let mut fresh = false;
        for (m, k, _) in BINDINGS.iter().filter(|(.., b)| *b == a) {
            fresh |= take(i, *m, *k) == Some(true);
        }
        fresh
    })
}

/// The Pause button in the main panel: the same action as the C key.
pub const PAUSE_BUTTON: Action = Action::PauseToggle;

impl Action {
    /// Held keys repeat only these; toggles and one-shots fire once per press.
    pub fn repeats(self) -> bool {
        matches!(
            self,
            Action::SeekRel(_)
                | Action::VolumeDelta(_)
                | Action::Cursor(..)
                | Action::MoveSelected(_)
        )
    }
}

/// A press with modifiers `pressed` fires the binding `(m, k)`. Ctrl/Command as in
/// `matches_logically`; Alt and Shift must equal the binding's, except that Shift is
/// ignored for `Key::Plus` (Shift+= on US layouts).
fn binding_matches(pressed: Modifiers, m: Modifiers, k: Key) -> bool {
    pressed.matches_logically(m)
        && pressed.alt == m.alt
        && (pressed.shift == m.shift || k == Key::Plus)
}

/// Removes every press of `k` matching `m` (as egui's `consume_key` does).
/// `None`: no match. `Some(true)`: at least one fresh press; `Some(false)`:
/// only key repeats.
fn take(i: &mut egui::InputState, m: Modifiers, k: Key) -> Option<bool> {
    let mut found = None;
    i.events.retain(|e| match e {
        egui::Event::Key {
            key,
            pressed: true,
            repeat,
            modifiers,
            ..
        } if *key == k && binding_matches(*modifiers, m, k) => {
            found = Some(found.unwrap_or(false) || !*repeat);
            false
        }
        _ => true,
    });
    found
}

/// Per-frame memory of `collect`, kept in egui temp data.
#[derive(Clone, Copy, Default)]
struct VState {
    /// A plain V press (no Ctrl) is held until its release.
    v_down: bool,
    /// V is held by a Ctrl+V (a Paste arrived while Ctrl was down) until the
    /// next V release.
    v_ctrl: bool,
    /// V is held by a press that toggles nothing (a Ctrl+Shift/Alt+V Paste, or a press made or
    /// held while shortcuts were suspended). Until its release its autorepeats are swallowed
    /// and the release is no toggle.
    v_mute: bool,
    /// Modifiers as far as the event walk knows.
    mods: Modifiers,
}

/// Ctrl (or Command) without Alt and Shift: the only modifiers of a Ctrl+V.
fn exact_ctrl(m: Modifiers) -> bool {
    (m.ctrl || m.command) && !m.alt && !m.shift
}

/// Call instead of `collect` in a frame where shortcuts are not handled (text field focus,
/// modal): the events of those frames are not handled, but a V held across them is kept as
/// muted and the modifiers are read from the input.
pub fn suspend(ctx: &egui::Context) {
    let id = egui::Id::new(V_STATE_ID);
    let old = ctx.data(|d| d.get_temp::<VState>(id)).unwrap_or_default();
    let mut mute = old.v_down || old.v_ctrl || old.v_mute;
    let mut mods = old.mods;
    ctx.input(|i| {
        for event in &i.events {
            match event {
                egui::Event::ModifiersChanged(m) => mods = *m,
                egui::Event::Paste(_) if mods.ctrl || mods.command => mute = true,
                egui::Event::Key {
                    key: Key::V,
                    pressed,
                    modifiers,
                    ..
                } => {
                    mute = *pressed;
                    mods = *modifiers;
                }
                egui::Event::Key { modifiers, .. } => mods = *modifiers,
                egui::Event::WindowFocused(false) => {
                    mute = false;
                    mods = Modifiers::NONE;
                }
                _ => {}
            }
        }
    });
    let mods = ctx.input(|i| i.modifiers);
    ctx.data_mut(|d| {
        d.insert_temp(
            id,
            VState {
                mods,
                v_mute: mute,
                ..Default::default()
            },
        );
    });
}

const V_STATE_ID: &str = "khz.shortcuts.v_state";

/// Consumes matching key presses. Call only when no text field has focus.
/// With `playlist_focus`, PLAYLIST_BINDINGS win over BINDINGS. A repeated
/// press fires only the actions for which `Action::repeats` holds, but is
/// consumed either way.
///
/// Ctrl+V: egui-winit turns a Ctrl+V press into `Event::Paste` (or nothing
/// with an empty clipboard) and drops the Key event. A Paste while Ctrl is
/// down marks V as held by Ctrl+V until its release, so V autorepeats after
/// Ctrl goes up do not stop. A V release with no plain V press before it is
/// still a Ctrl+V, unless Alt or Shift is in play. A Paste under Ctrl with Alt or Shift mutes
/// the V until its release. `VState` (egui temp data) holds these marks.
pub fn collect(ctx: &egui::Context, playlist_focus: bool) -> Vec<Action> {
    let id = egui::Id::new(V_STATE_ID);
    let mut s = ctx.data(|d| d.get_temp::<VState>(id)).unwrap_or_default();
    let mut stop_after = false;
    let mut actions = ctx.input_mut(|i| {
        i.events.retain(|e| match e {
            egui::Event::ModifiersChanged(m) => {
                s.mods = *m;
                true
            }
            egui::Event::Paste(_) if exact_ctrl(s.mods) => {
                s.v_ctrl = true;
                true
            }
            egui::Event::Paste(_) if s.mods.ctrl || s.mods.command => {
                s.v_mute = true;
                true
            }
            egui::Event::Key {
                key: Key::V,
                pressed: true,
                ..
            } if s.v_ctrl || s.v_mute => false,
            egui::Event::Key {
                key: Key::V,
                pressed: true,
                modifiers,
                ..
            } if !modifiers.ctrl && !modifiers.command => {
                s.v_down = true;
                s.mods = *modifiers;
                true
            }
            egui::Event::Key {
                key: Key::V,
                pressed: false,
                modifiers,
                ..
            } => {
                // Alt or Shift in play: not a Ctrl+V, so the unmatched release is no toggle.
                let odd = s.mods.alt || s.mods.shift || modifiers.alt || modifiers.shift;
                let qualifies = s.v_ctrl || (!s.v_mute && !s.v_down && !odd);
                stop_after |= qualifies;
                s.v_ctrl = false;
                s.v_down = false;
                s.v_mute = false;
                s.mods = *modifiers;
                false
            }
            egui::Event::Key { modifiers, .. } => {
                s.mods = *modifiers;
                true
            }
            egui::Event::WindowFocused(false) => {
                s = VState::default();
                true
            }
            _ => true,
        });
        s.mods = i.modifiers;
        let first: &[_] = if playlist_focus {
            PLAYLIST_BINDINGS
        } else {
            &[]
        };
        let mut actions = Vec::new();
        for (m, k, a) in first.iter().chain(BINDINGS) {
            if take(i, *m, *k).is_some_and(|fresh| fresh || a.repeats()) {
                actions.push(*a);
            }
        }
        actions
    });
    ctx.data_mut(|d| d.insert_temp(id, s));
    if stop_after {
        actions.push(STOP_AFTER_KEY.2);
    }
    actions
}

/// Focus facts of one frame, read in `App::logic` before the panels draw.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FocusFacts {
    /// `ctx.text_edit_focused()`.
    pub text_edit: bool,
    /// `ctx.memory(|m| m.focused()).is_some()`.
    pub focused: bool,
    /// A Key::Tab press, no modifiers or Shift only, in `i.events`.
    pub tab: bool,
    /// `i.pointer.any_pressed()`.
    pub pointer_pressed: bool,
}

pub fn focus_facts(ctx: &egui::Context) -> FocusFacts {
    let tab = ctx.input(|i| {
        i.events.iter().any(|e| {
            matches!(
                e,
                egui::Event::Key {
                    key: Key::Tab,
                    pressed: true,
                    modifiers,
                    ..
                } if !modifiers.any() || modifiers.shift_only()
            )
        })
    });
    FocusFacts {
        text_edit: ctx.text_edit_focused(),
        focused: ctx.memory(|m| m.focused()).is_some(),
        tab,
        pointer_pressed: ctx.input(|i| i.pointer.any_pressed()),
    }
}

/// Whether the global keys apply this frame; updates the key-nav mark.
///
/// The `else` matters: in the Tab frame egui has not yet handed focus to the next widget when
/// `logic` runs, so the missing focus must not clear the mark the Tab just set.
pub fn keys_allowed(f: FocusFacts, key_nav: &mut bool) -> bool {
    if f.pointer_pressed {
        *key_nav = false;
    }
    if f.tab {
        *key_nav = true;
    } else if !f.focused {
        *key_nav = false;
    }
    !f.text_edit && !*key_nav
}

/// One frame of global keys: modal and focus gate, focus surrender, then `collect` or `suspend`.
pub fn frame_actions(
    ctx: &egui::Context,
    modal: bool,
    key_nav: &mut bool,
    playlist_focus: bool,
) -> Vec<Action> {
    if modal {
        *key_nav = false;
        suspend(ctx);
        return Vec::new();
    }
    if !keys_allowed(focus_facts(ctx), key_nav) {
        suspend(ctx);
        return Vec::new();
    }
    if let Some(id) = ctx.memory(|m| m.focused()) {
        ctx.memory_mut(|m| m.surrender_focus(id));
    }
    collect(ctx, playlist_focus)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn press(focus: bool, modifiers: Modifiers, key: Key) -> Vec<Action> {
        frames(
            focus,
            &[vec![
                egui::Event::ModifiersChanged(modifiers),
                key_event(key, true, false, modifiers),
            ]],
        )
    }

    #[test]
    fn key_of_names_the_first_key() {
        assert_eq!(key_of(Action::VolumeDelta(0.02)), "Up");
        assert_eq!(key_of(Action::About), "F1");
        assert_eq!(key_of(Action::ToggleLibrary), "Alt+L");
        assert_eq!(key_of(Action::StopAfterCurrent), "Ctrl+V");
        // Only in PLAYLIST_BINDINGS.
        assert_eq!(key_of(Action::RemoveSelected), "Del");
        assert_eq!(hint("Library", Action::ToggleLibrary), "Library (Alt+L)");
    }

    #[test]
    #[cfg(debug_assertions)]
    #[should_panic(expected = "no key is bound to")]
    fn key_of_an_unbound_action_panics_in_a_debug_build() {
        key_of(Action::SetVolume(0.5));
    }

    #[test]
    #[cfg(not(debug_assertions))]
    fn hint_of_an_unbound_action_is_the_text_alone() {
        assert_eq!(key_of(Action::SetVolume(0.5)), "");
        assert_eq!(hint("Volume", Action::SetVolume(0.5)), "Volume");
    }

    #[test]
    fn alt_v_shows_video() {
        assert_eq!(press(false, Modifiers::ALT, Key::V), [Action::ShowVideo]);
        assert_eq!(press(true, Modifiers::ALT, Key::V), [Action::ShowVideo]);
        assert_eq!(press(false, Modifiers::NONE, Key::V), [Action::Stop]);
    }

    fn release(focus: bool, modifiers: Modifiers, key: Key) -> Vec<Action> {
        let events = vec![
            egui::Event::ModifiersChanged(modifiers),
            key_event(key, false, false, modifiers),
        ];
        frames(focus, &[events])
    }

    fn key_event(key: Key, pressed: bool, repeat: bool, modifiers: Modifiers) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat,
            modifiers,
        }
    }

    /// One frame of `frames`.
    #[derive(Clone)]
    enum Frame {
        /// The global keys are handled: runs `collect`.
        Keys(Vec<egui::Event>),
        /// A text field or a modal has focus, so the global keys are not handled: runs
        /// `suspend`.
        Text(Vec<egui::Event>),
    }

    impl From<Vec<egui::Event>> for Frame {
        fn from(events: Vec<egui::Event>) -> Self {
            Frame::Keys(events)
        }
    }

    /// One context, one frame per entry; actions of all frames concatenated. A `Keys` frame
    /// runs `collect`; a `Text` frame runs `suspend` instead.
    fn frames<F: Clone + Into<Frame>>(focus: bool, frames: &[F]) -> Vec<Action> {
        let ctx = egui::Context::default();
        let mut actions = Vec::new();
        for frame in frames {
            let (events, keys) = match frame.clone().into() {
                Frame::Keys(events) => (events, true),
                Frame::Text(events) => (events, false),
            };
            let input = egui::RawInput {
                events,
                ..Default::default()
            };
            ctx.run_ui(input, |ui| {
                if keys {
                    actions.extend(collect(ui.ctx(), focus));
                } else {
                    suspend(ui.ctx());
                }
            })
            .drop_without_applying_deltas();
        }
        actions
    }

    /// One context; per frame the global-key gate runs first (as `App::logic` does), then
    /// `draw`. Returns every action fired and whether a widget holds focus at the end.
    fn run(
        frames: &[(Vec<egui::Event>, bool)],
        draw: impl Fn(&mut egui::Ui, usize),
    ) -> (Vec<Action>, bool) {
        let ctx = egui::Context::default();
        let mut key_nav = false;
        let mut actions = Vec::new();
        for (index, (events, modal)) in frames.iter().enumerate() {
            let input = egui::RawInput {
                events: events.clone(),
                ..Default::default()
            };
            let mut fired = Vec::new();
            ctx.run_ui(input, |ui| {
                fired = frame_actions(ui.ctx(), *modal, &mut key_nav, false);
                draw(ui, index);
            })
            .drop_without_applying_deltas();
            actions.extend(fired);
        }
        let focused = ctx.memory(|m| m.focused()).is_some();
        (actions, focused)
    }

    #[test]
    fn stop_after_and_sleep_keys() {
        let (c, n) = (Modifiers::CTRL, Modifiers::NONE);
        assert_eq!(release(false, c, Key::V), [Action::StopAfterCurrent]);
        assert_eq!(release(true, c, Key::V), [Action::StopAfterCurrent]);
        assert!(press(false, c, Key::V).is_empty());
        assert_eq!(press(false, n, Key::V), [Action::Stop]);
        assert_eq!(press(false, c, Key::S), [Action::SleepTimer]);
        assert_eq!(press(false, n, Key::S), [Action::ToggleShuffle]);
    }

    #[test]
    fn speed_keys_map_to_actions() {
        let n = Modifiers::NONE;
        for focus in [false, true] {
            assert_eq!(press(focus, n, Key::CloseBracket), [Action::SpeedDelta(1)]);
            assert_eq!(press(focus, n, Key::OpenBracket), [Action::SpeedDelta(-1)]);
            assert_eq!(press(focus, n, Key::Backspace), [Action::SpeedReset]);
            assert_eq!(
                press(focus, Modifiers::SHIFT, Key::Backspace),
                [Action::ToggleSpeedMode]
            );
            let both = Modifiers::CTRL | Modifiers::SHIFT;
            assert!(press(focus, both, Key::Backspace).is_empty());
        }
        assert!(press(false, Modifiers::SHIFT, Key::CloseBracket).is_empty());
        // egui marks only the second press of a held key as a repeat, so send both frames.
        let held = frames(
            false,
            &[
                vec![key_event(Key::CloseBracket, true, false, n)],
                vec![key_event(Key::CloseBracket, true, true, n)],
            ],
        );
        assert_eq!(
            held,
            [Action::SpeedDelta(1)],
            "a held speed key fires once: {held:?}"
        );
    }

    #[test]
    fn ctrl_v_survives_early_ctrl_release() {
        use egui::Event::{ModifiersChanged as MC, Paste, WindowFocused};
        let (c, n) = (Modifiers::CTRL, Modifiers::NONE);
        let paste = || Paste("x".into());
        let vp = || key_event(Key::V, true, false, n);
        let vr = || key_event(Key::V, false, false, n);
        // Ctrl down + V (Paste), Ctrl up, V autorepeat, V up.
        let got = frames(
            false,
            &[
                vec![MC(c), paste()],
                vec![MC(n)],
                vec![vp()],
                vec![vp()],
                vec![vr()],
            ],
        );
        assert_eq!(got, [Action::StopAfterCurrent]);
        // Ctrl down in an earlier frame than the Paste.
        let got = frames(
            false,
            &[
                vec![MC(c)],
                vec![paste()],
                vec![MC(n)],
                vec![vp()],
                vec![vr()],
            ],
        );
        assert_eq!(got, [Action::StopAfterCurrent]);
        // A plain V tap afterwards still stops.
        let got = frames(
            false,
            &[
                vec![MC(c), paste()],
                vec![MC(n)],
                vec![vp()],
                vec![vp()],
                vec![vr()],
                vec![vp()],
                vec![vr()],
            ],
        );
        assert_eq!(got, [Action::StopAfterCurrent, Action::Stop]);
        // A bare Ctrl tap marks nothing: the next plain V still stops.
        let got = frames(false, &[vec![MC(c)], vec![MC(n)], vec![vp()], vec![vr()]]);
        assert_eq!(got, [Action::Stop]);
        // Shift-only paste is not a Ctrl+V.
        let got = frames(
            false,
            &[
                vec![MC(Modifiers::SHIFT), paste()],
                vec![MC(n)],
                vec![vp()],
                vec![vr()],
            ],
        );
        assert_eq!(got, [Action::Stop]);
        // Focus loss forgets the held Ctrl+V.
        let got = frames(
            false,
            &[
                vec![MC(c), paste()],
                vec![WindowFocused(false)],
                vec![vp()],
                vec![vr()],
            ],
        );
        assert_eq!(got, [Action::Stop]);
    }

    #[test]
    fn stop_key_after_ctrl_sequences() {
        use Action::{Stop, StopAfterCurrent};
        use egui::Event::{ModifiersChanged as MC, Paste};
        let (c, n) = (Modifiers::CTRL, Modifiers::NONE);
        let paste = || Paste("x".into());
        let vp = |m| vec![key_event(Key::V, true, false, m)];
        let vr = |m| vec![key_event(Key::V, false, false, m)];
        let v_tap = [vp(n), vr(n)];
        type Case = (&'static str, Vec<Vec<egui::Event>>, Vec<Action>);
        let cases: Vec<Case> = vec![
            ("bare Ctrl tap", vec![vec![MC(c)], vec![MC(n)]], vec![Stop]),
            (
                "bare Ctrl tap, one frame",
                vec![vec![MC(c), MC(n)]],
                vec![Stop],
            ),
            (
                "Ctrl+V, V released first",
                vec![vec![MC(c), paste()], vr(c), vec![MC(n)]],
                vec![StopAfterCurrent, Stop],
            ),
            (
                "Ctrl+V, Ctrl released first, V autorepeat",
                vec![vec![MC(c), paste()], vec![MC(n)], vp(n), vr(n)],
                vec![StopAfterCurrent, Stop],
            ),
            (
                "Ctrl+V with empty clipboard",
                vec![vec![MC(c)], vr(c), vec![MC(n)]],
                vec![StopAfterCurrent, Stop],
            ),
            (
                "two Ctrl+V in a row",
                vec![
                    vec![MC(c), paste()],
                    vec![MC(n)],
                    vp(n),
                    vr(n),
                    vec![MC(c), paste()],
                    vec![MC(n)],
                    vp(n),
                    vr(n),
                ],
                vec![StopAfterCurrent, StopAfterCurrent, Stop],
            ),
        ];
        for (name, prefix, want) in cases {
            let all: Vec<_> = prefix.into_iter().chain(v_tap.clone()).collect();
            for focus in [false, true] {
                assert_eq!(frames(focus, &all), want, "{name}, playlist focus {focus}");
            }
        }
    }

    fn vp(m: Modifiers) -> Frame {
        Frame::Keys(vec![key_event(Key::V, true, false, m)])
    }

    fn vr(m: Modifiers) -> Frame {
        Frame::Keys(vec![key_event(Key::V, false, false, m)])
    }

    fn mc(m: Modifiers) -> Frame {
        Frame::Keys(vec![egui::Event::ModifiersChanged(m)])
    }

    fn paste_with(m: Modifiers) -> Frame {
        Frame::Keys(vec![
            egui::Event::ModifiersChanged(m),
            egui::Event::Paste("x".into()),
        ])
    }

    /// F1: plain V held, Ctrl pressed (the autorepeat arrives as Paste), release; a later
    /// empty-clipboard Ctrl+V still toggles stop-after.
    #[test]
    fn plain_v_held_then_ctrl_v_clears_both_marks() {
        use Action::{Stop, StopAfterCurrent};
        let (c, n) = (Modifiers::CTRL, Modifiers::NONE);
        let got = frames(
            false,
            &[
                vp(n),
                paste_with(c),
                vr(c),
                mc(n),
                mc(c),
                vr(c),
                mc(n),
                vp(n),
                vr(n),
            ],
        );
        assert_eq!(got, [Stop, StopAfterCurrent, StopAfterCurrent, Stop]);
    }

    /// S1: V released while a text field has focus; the next plain V tap stops.
    #[test]
    fn v_released_in_text_field_is_forgotten() {
        let (c, n) = (Modifiers::CTRL, Modifiers::NONE);
        let got = frames(
            false,
            &[
                paste_with(c),
                Frame::Text(vec![key_event(Key::V, false, false, c)]),
                Frame::Text(vec![egui::Event::ModifiersChanged(n)]),
                vp(n),
                vr(n),
            ],
        );
        assert_eq!(got, [Action::Stop]);
    }

    /// S2: Ctrl released while a text field has focus; a paste without a modifier event
    /// afterwards (Shift+Insert) is not a Ctrl+V.
    #[test]
    fn stale_ctrl_is_forgotten_in_text_field() {
        let (c, n) = (Modifiers::CTRL, Modifiers::NONE);
        let got = frames(
            false,
            &[
                mc(c),
                Frame::Text(vec![egui::Event::ModifiersChanged(n)]),
                Frame::Keys(vec![egui::Event::Paste("x".into())]),
                vp(n),
                vr(n),
            ],
        );
        assert_eq!(got, [Action::Stop]);
    }

    /// S4: Ctrl+Shift+V and Ctrl+Alt+V are no Ctrl+V, with or without a clipboard.
    #[test]
    fn ctrl_v_needs_exact_alt_and_shift() {
        let (c, n) = (Modifiers::CTRL, Modifiers::NONE);
        for m in [c | Modifiers::SHIFT, c | Modifiers::ALT] {
            let got = frames(false, &[paste_with(m), vr(m), mc(n)]);
            assert!(got.is_empty(), "with clipboard, {m:?}: {got:?}");
            let got = frames(false, &[mc(m), vr(m), mc(n), vp(n), vr(n)]);
            assert_eq!(got, [Action::Stop], "empty clipboard, {m:?}");
        }
    }

    /// Item 1: Ctrl held while shortcuts are suspended, then the Paste arrives after focus
    /// returns; its release still toggles stop-after once.
    #[test]
    fn suspend_keeps_held_ctrl() {
        let (c, n) = (Modifiers::CTRL, Modifiers::NONE);
        let got = frames(
            false,
            &[
                Frame::Text(vec![egui::Event::ModifiersChanged(c)]),
                Frame::Keys(vec![egui::Event::Paste("x".into())]),
                mc(n),
                vp(n),
                vr(n),
            ],
        );
        assert_eq!(got, [Action::StopAfterCurrent], "Ctrl held across suspend");
    }

    /// Item 2: Ctrl+Shift+V and Ctrl+Alt+V arrive as a Paste and must toggle nothing; only the
    /// plain V tap after their release stops.
    #[test]
    fn modified_paste_mutes_v_until_release() {
        use Action::Stop;
        let (c, n) = (Modifiers::CTRL, Modifiers::NONE);
        for m in [c | Modifiers::SHIFT, c | Modifiers::ALT] {
            let got = frames(false, &[paste_with(m), mc(n), vp(n), vr(n), vp(n), vr(n)]);
            assert_eq!(got, [Stop], "final tap only, {m:?}");
            let got = frames(false, &[paste_with(m), mc(n), vr(n)]);
            assert!(got.is_empty(), "no toggle on release, {m:?}");
        }
    }

    /// Item 3: a V that is pressed or held while shortcuts are suspended is muted until its
    /// release.
    #[test]
    fn v_held_across_suspend_toggles_nothing() {
        let (c, n) = (Modifiers::CTRL, Modifiers::NONE);
        let got = frames(false, &[vp(n), Frame::Text(Vec::new()), vr(n)]);
        assert_eq!(got, [Action::Stop], "held over a suspended frame");

        let got = frames(
            false,
            &[Frame::Text(vec![key_event(Key::V, true, false, n)]), vr(n)],
        );
        assert!(got.is_empty(), "pressed in a suspended frame");

        let got = frames(
            false,
            &[
                Frame::Text(vec![
                    egui::Event::ModifiersChanged(c),
                    egui::Event::Paste("x".into()),
                ]),
                mc(n),
                vp(n),
                vr(n),
                vp(n),
                vr(n),
            ],
        );
        assert_eq!(got, [Action::Stop], "Ctrl+V paste while suspended");
    }

    /// Item 4: a release that does not qualify never lowers a stop-after that a valid Ctrl+V
    /// release queued in the same frame; a plain V tap afterwards still stops.
    #[test]
    fn unmatched_release_keeps_queued_stop_after() {
        use Action::{Stop, StopAfterCurrent};
        use egui::Event::ModifiersChanged;
        let (c, n) = (Modifiers::CTRL, Modifiers::NONE);
        let cs = c | Modifiers::SHIFT;
        type Case = (&'static str, Vec<Frame>, Vec<Action>);
        let cases: Vec<Case> = vec![
            (
                "(a) unmatched release after the valid one",
                vec![
                    paste_with(c),
                    Frame::Keys(vec![
                        key_event(Key::V, false, false, c),
                        ModifiersChanged(cs),
                        key_event(Key::V, false, false, cs),
                    ]),
                    mc(n),
                ],
                vec![StopAfterCurrent, Stop],
            ),
            (
                "(b) muted release after the valid one",
                vec![
                    paste_with(c),
                    Frame::Keys(vec![
                        key_event(Key::V, false, false, c),
                        ModifiersChanged(cs),
                        egui::Event::Paste("x".into()),
                        key_event(Key::V, false, false, cs),
                    ]),
                    mc(n),
                ],
                vec![StopAfterCurrent, Stop],
            ),
            (
                "(c) valid release after the unmatched one",
                vec![
                    Frame::Keys(vec![
                        ModifiersChanged(cs),
                        key_event(Key::V, false, false, cs),
                        ModifiersChanged(c),
                        egui::Event::Paste("x".into()),
                        key_event(Key::V, false, false, c),
                    ]),
                    mc(n),
                ],
                vec![StopAfterCurrent, Stop],
            ),
        ];
        for (name, prefix, want) in cases {
            let all: Vec<_> = prefix.into_iter().chain([vp(n), vr(n)]).collect();
            for focus in [false, true] {
                assert_eq!(frames(focus, &all), want, "{name}, playlist focus {focus}");
            }
        }
    }

    #[test]
    fn modified_keys_need_their_binding() {
        let (n, c, sh, alt) = (
            Modifiers::NONE,
            Modifiers::CTRL,
            Modifiers::SHIFT,
            Modifiers::ALT,
        );
        assert!(press(false, sh, Key::Z).is_empty());
        assert!(press(false, alt, Key::Z).is_empty());
        assert!(press(false, sh, Key::V).is_empty());
        assert!(press(false, c | sh, Key::D).is_empty());
        assert!(press(true, c | sh, Key::ArrowUp).is_empty());
        assert_eq!(press(false, sh, Key::Plus), [Action::VolumeDelta(0.02)]);
        assert_eq!(
            press(true, sh, Key::ArrowDown),
            [Action::Cursor(Move::By(1), true)]
        );
        assert_eq!(press(false, alt, Key::V), [Action::ShowVideo]);
        assert_eq!(press(false, n, Key::Z), [Action::Prev]);
    }

    #[test]
    fn rows_never_overlap() {
        for table in [BINDINGS, PLAYLIST_BINDINGS] {
            for (i, (ma, ka, _)) in table.iter().enumerate() {
                for (j, (mb, kb, _)) in table.iter().enumerate() {
                    assert!(
                        i == j || ka != kb || !binding_matches(*ma, *mb, *kb),
                        "rows {i} ({ma:?} {ka:?}) and {j} ({mb:?} {kb:?}) overlap"
                    );
                }
            }
        }
    }

    /// The spelling of a binding in the docs: README uses arrow glyphs, the man page words.
    fn doc_key(m: Modifiers, k: Key, arrows: bool) -> String {
        let text = key_text(m, k);
        let (word, glyph) = match k {
            Key::ArrowLeft => ("Left", "←"),
            Key::ArrowRight => ("Right", "→"),
            Key::ArrowUp => ("Up", "↑"),
            Key::ArrowDown => ("Down", "↓"),
            _ => return text,
        };
        if arrows {
            text.replace(word, glyph)
        } else {
            text
        }
    }

    /// The backtick spans in the key column (first cell) of the table rows in README's
    /// `## Keyboard` section.
    fn readme_keys(text: &str) -> HashSet<String> {
        text.lines()
            .skip_while(|l| *l != "## Keyboard")
            .skip(1)
            .take_while(|l| !l.starts_with("## "))
            .filter_map(|l| l.strip_prefix('|')?.split('|').next())
            .flat_map(|cell| cell.split('`').skip(1).step_by(2))
            .map(str::to_owned)
            .collect()
    }

    /// The bold words of the man page's KEYS section: the arguments of `.B`, and every other
    /// argument of `.BR`.
    fn man_keys(text: &str) -> HashSet<String> {
        let mut keys = HashSet::new();
        let section = text
            .lines()
            .skip_while(|l| *l != ".SH KEYS")
            .skip(1)
            .take_while(|l| !l.starts_with(".SH "));
        for line in section {
            let (rest, step) = if let Some(rest) = line.strip_prefix(".B ") {
                (rest, 1)
            } else if let Some(rest) = line.strip_prefix(".BR ") {
                (rest, 2)
            } else {
                continue;
            };
            let mut args = Vec::new();
            let mut rest = rest.trim_start();
            while !rest.is_empty() {
                let (arg, tail) = match rest.strip_prefix('"') {
                    Some(quoted) => quoted.split_once('"').unwrap_or((quoted, "")),
                    None => rest.split_once(char::is_whitespace).unwrap_or((rest, "")),
                };
                args.push(arg.replace("\\-", "-"));
                rest = tail.trim_start();
            }
            keys.extend(args.into_iter().step_by(step));
        }
        keys
    }

    #[test]
    fn every_binding_is_in_man_and_readme() {
        let readme = readme_keys(include_str!("../README.md"));
        let man = man_keys(include_str!("../khz-player.1"));
        assert!(!readme.is_empty(), "no keys found in README.md Keyboard");
        assert!(!man.is_empty(), "no keys found in khz-player.1 KEYS");
        let (mut no_readme, mut no_man) = (Vec::new(), Vec::new());
        for (m, k, _) in BINDINGS.iter().chain(PLAYLIST_BINDINGS) {
            let key = doc_key(*m, *k, true);
            if !readme.contains(&key) {
                no_readme.push(key);
            }
            let key = doc_key(*m, *k, false);
            if !man.contains(&key) {
                no_man.push(key);
            }
        }
        assert!(
            no_readme.is_empty() && no_man.is_empty(),
            "missing from README.md Keyboard: {no_readme:?}; missing from khz-player.1 KEYS: {no_man:?}"
        );
    }

    #[test]
    fn f1_opens_about() {
        for focus in [false, true] {
            assert_eq!(press(focus, Modifiers::NONE, Key::F1), [Action::About]);
            for m in [Modifiers::SHIFT, Modifiers::CTRL, Modifiers::ALT] {
                assert!(press(focus, m, Key::F1).is_empty(), "{m:?}");
            }
            let down = vec![key_event(Key::F1, true, false, Modifiers::NONE)];
            let held = vec![key_event(Key::F1, true, true, Modifiers::NONE)];
            assert_eq!(
                frames(focus, &[down, held.clone(), held]),
                [Action::About],
                "held"
            );
        }
    }

    #[test]
    fn shift_f10_asks_for_the_context_menu() {
        let down = |repeat| {
            vec![
                egui::Event::ModifiersChanged(Modifiers::SHIFT),
                key_event(Key::F10, true, repeat, Modifiers::SHIFT),
            ]
        };
        assert_eq!(
            frames(true, &[down(false), down(true), down(true)]),
            [Action::ContextMenu],
            "held"
        );
        assert!(press(false, Modifiers::SHIFT, Key::F10).is_empty());
        for focus in [false, true] {
            assert!(press(focus, Modifiers::NONE, Key::F10).is_empty());
        }
    }

    #[test]
    fn main_keys_come_from_the_tables() {
        for &(actions, text) in MAIN_KEYS {
            for a in actions {
                assert!(
                    BINDINGS
                        .iter()
                        .chain(PLAYLIST_BINDINGS)
                        .any(|(.., b)| b == a),
                    "{text}: {a:?} has no key"
                );
            }
        }
        let rows = main_keys();
        let keys = |a: Action| {
            let at = MAIN_KEYS
                .iter()
                .position(|(actions, _)| actions.contains(&a))
                .unwrap();
            rows[at].0.as_str()
        };
        assert_eq!(keys(Action::Prev), "Z, X, C, V, B");
        assert_eq!(keys(Action::VolumeDelta(0.02)), "Up, +, =");
        assert_eq!(keys(Action::About), "F1");
    }

    #[test]
    fn ctrl_l_downloads() {
        assert_eq!(press(false, Modifiers::CTRL, Key::L), [Action::DownloadUrl]);
        assert_eq!(press(false, Modifiers::NONE, Key::L), [Action::AddFiles]);
    }

    #[test]
    fn keys_map_to_actions() {
        assert_eq!(press(false, Modifiers::NONE, Key::C), [Action::PauseToggle]);
        // Alt+L must not also count as a plain L.
        assert_eq!(
            press(false, Modifiers::ALT, Key::L),
            [Action::ToggleLibrary]
        );
        assert_eq!(press(false, Modifiers::NONE, Key::L), [Action::AddFiles]);
        assert_eq!(press(false, Modifiers::CTRL, Key::P), [Action::Settings]);
    }

    #[test]
    fn ctrl_z_undoes_and_never_goes_back() {
        for focus in [false, true] {
            assert_eq!(press(focus, Modifiers::CTRL, Key::Z), [Action::UndoRemove]);
        }
        assert_eq!(press(false, Modifiers::NONE, Key::Z), [Action::Prev]);
        for m in [
            Modifiers::CTRL | Modifiers::SHIFT,
            Modifiers::CTRL | Modifiers::ALT,
        ] {
            assert!(press(false, m, Key::Z).is_empty(), "{m:?}");
            assert!(press(true, m, Key::Z).is_empty(), "{m:?}");
        }
    }

    #[test]
    fn alt_3_opens_file_info() {
        assert_eq!(press(false, Modifiers::ALT, Key::Num3), [Action::FileInfo]);
        assert_eq!(press(true, Modifiers::ALT, Key::Num3), [Action::FileInfo]);
    }

    #[test]
    fn q_enqueues() {
        assert!(press(false, Modifiers::NONE, Key::Q).is_empty());
        assert_eq!(
            press(true, Modifiers::NONE, Key::Q),
            [Action::EnqueueSelected]
        );
    }

    #[test]
    fn ctrl_t_toggles_time() {
        let c = Modifiers::CTRL;
        assert_eq!(press(false, c, Key::T), [Action::ToggleTimeDisplay]);
        assert_eq!(press(true, c, Key::T), [Action::ToggleTimeDisplay]);
    }

    #[test]
    fn ctrl_d_toggles_double_size() {
        let c = Modifiers::CTRL;
        assert_eq!(press(false, c, Key::D), [Action::ToggleDoubleSize]);
        assert_eq!(press(true, c, Key::D), [Action::ToggleDoubleSize]);
        assert!(press(false, Modifiers::NONE, Key::D).is_empty());
    }

    #[test]
    fn ctrl_0_resets_the_scale() {
        let c = Modifiers::CTRL;
        assert_eq!(press(false, c, Key::Num0), [Action::ResetScale]);
        assert_eq!(press(true, c, Key::Num0), [Action::ResetScale]);
        assert!(press(false, Modifiers::NONE, Key::Num0).is_empty());
        assert!(!Action::ResetScale.repeats());
    }

    #[test]
    fn new_global_bindings() {
        let (n, c) = (Modifiers::NONE, Modifiers::CTRL);
        for focus in [false, true] {
            assert_eq!(press(focus, c, Key::F), [Action::FocusLibrarySearch]);
            assert_eq!(press(focus, c, Key::PageDown), [Action::NextPlaylist]);
            assert_eq!(press(focus, c, Key::PageUp), [Action::PrevPlaylist]);
        }
        assert_eq!(
            press(true, n, Key::PageDown),
            [Action::Cursor(Move::Page(1), false)]
        );
        assert!(press(false, n, Key::PageDown).is_empty());
        assert!(press(false, c | Modifiers::SHIFT, Key::PageDown).is_empty());
        assert!(press(false, n, Key::F).is_empty());
        assert!(press(false, Modifiers::ALT, Key::F).is_empty());
    }

    #[test]
    fn playlist_focus_takes_arrows() {
        let n = Modifiers::NONE;
        assert_eq!(press(false, n, Key::ArrowUp), [Action::VolumeDelta(0.02)]);
        assert_eq!(
            press(true, n, Key::ArrowUp),
            [Action::Cursor(Move::By(-1), false)]
        );
        assert_eq!(
            press(true, Modifiers::SHIFT, Key::ArrowDown),
            [Action::Cursor(Move::By(1), true)]
        );
        assert_eq!(
            press(true, Modifiers::CTRL, Key::ArrowUp),
            [Action::MoveSelected(-1)]
        );
        assert_eq!(
            press(true, n, Key::PageDown),
            [Action::Cursor(Move::Page(1), false)]
        );
        assert_eq!(press(true, n, Key::ArrowLeft), [Action::SeekRel(-5000)]);
        assert!(press(false, n, Key::Home).is_empty());
        assert!(press(false, Modifiers::CTRL, Key::ArrowUp).is_empty());
    }

    #[test]
    fn ctrl_released_before_v() {
        let (c, n) = (Modifiers::CTRL, Modifiers::NONE);
        let up = vec![key_event(Key::V, false, false, n)];
        let with_paste = [
            vec![
                egui::Event::ModifiersChanged(c),
                egui::Event::Paste("x".into()),
            ],
            vec![egui::Event::ModifiersChanged(n)],
            up.clone(),
        ];
        assert_eq!(frames(false, &with_paste), [Action::StopAfterCurrent]);
        let empty_clipboard = [
            vec![egui::Event::ModifiersChanged(c)],
            vec![egui::Event::ModifiersChanged(n)],
            up,
        ];
        assert_eq!(frames(false, &empty_clipboard), [Action::StopAfterCurrent]);
    }

    #[test]
    fn focus_loss_forgets_held_v() {
        let (n, c) = (Modifiers::NONE, Modifiers::CTRL);
        let down = vec![key_event(Key::V, true, false, n)];
        let lost = vec![egui::Event::WindowFocused(false)];
        let up = vec![
            egui::Event::ModifiersChanged(c),
            key_event(Key::V, false, false, c),
        ];
        assert_eq!(
            frames(false, &[down, lost, up]),
            [Action::Stop, Action::StopAfterCurrent]
        );
    }

    #[test]
    fn plain_v_stops_only() {
        let (n, a) = (Modifiers::NONE, Modifiers::ALT);
        let down = |m| vec![key_event(Key::V, true, false, m)];
        let rep = vec![key_event(Key::V, true, true, n)];
        let up = |m| vec![key_event(Key::V, false, false, m)];
        assert_eq!(frames(false, &[down(n), up(n)]), [Action::Stop]);
        assert_eq!(frames(false, &[down(n), rep, up(n)]), [Action::Stop]);
        assert_eq!(frames(false, &[down(a), up(a)]), [Action::ShowVideo]);
    }

    #[test]
    fn playlist_keys_need_focus() {
        let (n, c) = (Modifiers::NONE, Modifiers::CTRL);
        let cases = [
            (n, Key::Delete, Action::RemoveSelected),
            (n, Key::Enter, Action::PlaySelected),
            (n, Key::Q, Action::EnqueueSelected),
            (c, Key::A, Action::SelectAll),
        ];
        for (m, k, a) in cases {
            assert!(press(false, m, k).is_empty(), "{k:?} without focus");
            assert_eq!(press(true, m, k), [a], "{k:?} with focus");
        }
    }

    #[test]
    fn repeat_fires_only_repeating_actions() {
        // egui marks a press as a repeat only when the key is already down, so
        // send the fresh press first and keep the actions of the repeat frame.
        let rep = |focus, m, k| {
            let down = vec![
                egui::Event::ModifiersChanged(m),
                key_event(k, true, false, m),
            ];
            let held = vec![key_event(k, true, true, m)];
            let fresh = frames(focus, std::slice::from_ref(&down)).len();
            frames(focus, &[down, held]).split_off(fresh)
        };
        let (n, c) = (Modifiers::NONE, Modifiers::CTRL);
        assert!(rep(false, c, Key::D).is_empty());
        assert!(rep(false, Modifiers::SHIFT, Key::Backspace).is_empty());
        assert!(rep(false, c, Key::Z).is_empty());
        assert!(rep(true, n, Key::Delete).is_empty());
        assert_eq!(rep(false, n, Key::ArrowUp), [Action::VolumeDelta(0.02)]);
        assert_eq!(
            rep(true, n, Key::ArrowUp),
            [Action::Cursor(Move::By(-1), false)]
        );
        assert_eq!(rep(true, c, Key::ArrowUp), [Action::MoveSelected(-1)]);
        assert!(rep(false, Modifiers::ALT, Key::L).is_empty());
    }

    #[test]
    fn pause_button_matches_c_key() {
        assert_eq!(press(false, Modifiers::NONE, Key::C), [PAUSE_BUTTON]);
    }

    fn presses() -> Vec<egui::Event> {
        let (n, c) = (Modifiers::NONE, Modifiers::CTRL);
        vec![
            egui::Event::ModifiersChanged(c),
            key_event(Key::F, true, false, c),
            key_event(Key::PageDown, true, false, c),
            key_event(Key::PageUp, true, false, c),
            key_event(Key::Z, true, false, c),
            // Released, or egui marks the plain Z below as a repeat.
            key_event(Key::Z, false, false, c),
            egui::Event::ModifiersChanged(Modifiers::SHIFT),
            key_event(Key::Backspace, true, false, Modifiers::SHIFT),
            // Released, or egui marks the plain Backspace below as a repeat.
            key_event(Key::Backspace, false, false, Modifiers::SHIFT),
            egui::Event::ModifiersChanged(n),
            key_event(Key::Space, true, false, n),
            key_event(Key::Z, true, false, n),
            key_event(Key::CloseBracket, true, false, n),
            key_event(Key::OpenBracket, true, false, n),
            key_event(Key::Backspace, true, false, n),
        ]
    }

    /// The invariant: no global key fires while a text field has focus; without focus the
    /// same presses do.
    #[test]
    fn no_key_fires_in_text_field() {
        let text = std::cell::RefCell::new(String::new());
        let (actions, focused) = run(&[(Vec::new(), false), (presses(), false)], |ui, frame| {
            let mut text = text.borrow_mut();
            let resp = ui.add(egui::TextEdit::singleline(&mut *text));
            if frame == 0 {
                resp.request_focus();
            }
        });
        assert!(actions.is_empty(), "keys fired while typing: {actions:?}");
        assert!(focused, "the text field lost focus");

        let (actions, focused) = run(&[(presses(), false)], |ui, _| {
            ui.label("no focus");
        });
        assert!(!focused);
        assert_eq!(
            actions,
            [
                Action::Prev,
                Action::TogglePlay,
                Action::FocusLibrarySearch,
                Action::NextPlaylist,
                Action::PrevPlaylist,
                Action::UndoRemove,
                Action::SpeedDelta(1),
                Action::SpeedDelta(-1),
                Action::SpeedReset,
                Action::ToggleSpeedMode,
            ],
            "the same presses must fire without focus"
        );
    }

    /// Tab focus keeps the keyboard until a pointer press returns it, and key-nav must not be
    /// cleared in the Tab frame before egui hands focus over.
    #[test]
    fn tab_focus_holds_keys_until_click() {
        let tab = vec![key_event(Key::Tab, true, false, Modifiers::NONE)];
        let space = || {
            vec![
                key_event(Key::Space, true, false, Modifiers::NONE),
                key_event(Key::Space, false, false, Modifiers::NONE),
            ]
        };
        let (actions, focused) = run(&[(tab.clone(), false), (space(), false)], |ui, _| {
            let _ = ui.button("a");
        });
        assert!(
            actions.is_empty(),
            "Space fired while Tab held focus: {actions:?}"
        );
        assert!(focused, "Tab focus was surrendered");

        let click = vec![
            egui::Event::PointerButton {
                pos: egui::pos2(500.0, 500.0),
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            },
            key_event(Key::Space, true, false, Modifiers::NONE),
        ];
        let (actions, focused) = run(
            &[(tab, false), (space(), false), (click, false)],
            |ui, _| {
                let _ = ui.button("a");
            },
        );
        assert_eq!(
            actions,
            [Action::TogglePlay],
            "a click must return the keys"
        );
        assert!(!focused, "focus must be surrendered after the click");
    }

    /// A focused widget without Tab does not hold the keys: they fire and focus is given back.
    #[test]
    fn clicked_button_gives_focus_back() {
        let space = vec![key_event(Key::Space, true, false, Modifiers::NONE)];
        let (actions, focused) = run(&[(Vec::new(), false), (space, false)], |ui, frame| {
            let resp = ui.button("b");
            if frame == 0 {
                resp.request_focus();
            }
        });
        assert_eq!(actions, [Action::TogglePlay]);
        assert!(!focused, "focus must be surrendered to the player");
    }

    #[test]
    fn modal_suspends_and_clears_key_nav() {
        let ctx = egui::Context::default();
        let mut key_nav = true;
        let mut actions = Vec::new();
        let input = egui::RawInput {
            events: vec![key_event(Key::Space, true, false, Modifiers::NONE)],
            ..Default::default()
        };
        ctx.run_ui(input, |ui| {
            actions.extend(frame_actions(ui.ctx(), true, &mut key_nav, false));
        })
        .drop_without_applying_deltas();
        assert!(actions.is_empty(), "a modal must suspend the global keys");
        assert!(!key_nav, "a modal clears the key-nav mark");
    }

    #[test]
    fn keys_allowed_table() {
        let mut nav = false;
        assert!(
            !keys_allowed(
                FocusFacts {
                    text_edit: true,
                    focused: true,
                    tab: true,
                    pointer_pressed: false,
                },
                &mut nav,
            ),
            "a text field always blocks the keys"
        );

        let mut nav = false;
        assert!(
            !keys_allowed(
                FocusFacts {
                    tab: true,
                    ..Default::default()
                },
                &mut nav,
            ),
            "the Tab frame is not allowed"
        );
        assert!(nav, "Tab sets the key-nav mark");

        let mut nav = false;
        assert!(
            keys_allowed(
                FocusFacts {
                    focused: true,
                    ..Default::default()
                },
                &mut nav,
            ),
            "focus without Tab leaves the keys on"
        );
        assert!(!nav);

        let mut nav = true;
        assert!(
            keys_allowed(
                FocusFacts {
                    focused: true,
                    pointer_pressed: true,
                    ..Default::default()
                },
                &mut nav,
            ),
            "a pointer press clears the mark in the same frame"
        );
        assert!(!nav, "a pointer press clears the key-nav mark");

        let mut nav = true;
        assert!(
            keys_allowed(FocusFacts::default(), &mut nav),
            "no focus restores the player keys in the same frame"
        );
        assert!(!nav, "no focus and no Tab clears the key-nav mark");
    }
}
