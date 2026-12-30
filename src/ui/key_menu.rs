//! A list row's context menu opened by the keyboard (Shift+F10), and the keys inside it.

use egui::{
    Context, Event, FocusDirection, Id, Key, Popup, Rect, Response, SetOpenCommand, Ui, UiKind,
};

use crate::shortcuts::{Action, key_of};

/// The request for a menu and the menu the keyboard opened. A menu opened with the mouse is
/// not tracked here.
#[derive(Default)]
pub struct KeyMenu {
    asked: bool,
    open: Option<Open>,
}

struct Open {
    popup: Id,
    /// The buttons of the menu as last shown.
    entries: Vec<Id>,
    /// The entry that has the focus.
    at: usize,
}

impl KeyMenu {
    /// Shift+F10 was pressed.
    pub fn ask(&mut self) {
        self.asked = true;
    }

    /// Reads and clears the request.
    pub fn take_ask(&mut self) -> bool {
        std::mem::take(&mut self.asked)
    }

    /// True while the keyboard's menu is open: its keys are handled here, no shortcut may fire.
    pub fn keys(&mut self, ctx: &Context) -> bool {
        let Some(open) = &mut self.open else {
            return false;
        };
        if !Popup::is_id_open(ctx, open.popup) {
            self.open = None;
            return false;
        }
        // egui's own arrows and Tab would leave the menu for the rows behind it.
        ctx.memory_mut(|m| m.move_focus(FocusDirection::None));
        let n = open.entries.len();
        let mut escape = false;
        ctx.input(|i| {
            for event in &i.events {
                let Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } = event
                else {
                    continue;
                };
                // How far down the key moves; going up is going all the way round but one.
                let step = match key {
                    Key::ArrowDown => Some(1),
                    Key::Tab if !modifiers.shift => Some(1),
                    Key::ArrowUp | Key::Tab => Some(n.saturating_sub(1)),
                    Key::Home | Key::End => None,
                    Key::Escape => {
                        escape = true;
                        break;
                    }
                    Key::Enter | Key::Space => break,
                    _ => continue,
                };
                if n == 0 {
                    continue;
                }
                open.at = match step {
                    Some(step) => (open.at + step) % n,
                    None if *key == Key::Home => 0,
                    None => n - 1,
                };
            }
        });
        if !escape && let Some(&id) = open.entries.get(open.at) {
            ctx.memory_mut(|m| {
                if !m.has_focus(id) {
                    m.request_focus(id);
                }
            });
        }
        true
    }

    /// The context menu of the row `resp`. `now`: open it by keyboard, at `rect`.
    pub fn show(
        &mut self,
        resp: &Response,
        rect: Rect,
        now: bool,
        content: impl FnOnce(&mut Ui, &mut Vec<Id>),
    ) {
        let popup = Popup::default_response_id(resp);
        if now {
            self.open = Some(Open {
                popup,
                entries: Vec::new(),
                at: 0,
            });
            // The entries take the focus in the next frame.
            resp.ctx.request_repaint();
        } else if resp.secondary_clicked() {
            self.open = None;
        }
        let ours = self.open.as_mut().filter(|o| o.popup == popup);
        let mut menu = Popup::context_menu(resp);
        if ours.is_some() {
            // In every frame, or the menu goes to the pointer.
            menu = menu.anchor(rect);
            if now {
                menu = menu.open_memory(Some(SetOpenCommand::Bool(true)));
            }
        }
        let mut ids = Vec::new();
        if menu.show(|ui| content(ui, &mut ids)).is_some()
            && let Some(open) = ours
        {
            open.entries = ids;
        }
    }
}

/// A menu entry: `text` at the left, the key of `key` at the right edge.
pub fn menu_button(ui: &Ui, text: &str, key: Option<Action>) -> egui::Button<'static> {
    let button = egui::Button::new(text.to_owned());
    match key {
        // Not `shortcut_text`: its weak colour is hard to read.
        Some(a) => button
            .gap(2.0 * ui.spacing().icon_spacing)
            .right_text(key_of(a)),
        None => button,
    }
}

/// A menu entry that the keyboard can reach; true when clicked.
pub fn entry(ui: &mut Ui, ids: &mut Vec<Id>, text: &str, key: Option<Action>) -> bool {
    let resp = ui.add(menu_button(ui, text, key));
    ids.push(resp.id);
    // A menu higher than the window scrolls. Without a scroll area of its own the request
    // would go to the list behind the menu.
    if resp.gained_focus()
        && ui
            .stack()
            .iter()
            .any(|s| s.kind() == Some(UiKind::ScrollArea))
    {
        resp.scroll_to_me(None);
    }
    resp.clicked()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::{Duration, Instant};

    use egui::{
        Color32, Event, Key, Modifiers, MouseWheelUnit, PointerButton, Pos2, Rect, TouchPhase,
        Vec2, pos2, vec2,
    };

    use crate::app::ScrollMode;
    use crate::app::opener_probe;
    use crate::app::{App, TestPorts};
    use crate::config::Config;
    use crate::library::Track;
    use crate::playlist::{ClickMods, Playlist};
    use crate::shortcuts::Action;
    use crate::theme::{Theme, contrast};
    use crate::ui::library_panel::Row;
    use crate::ui::painted_texts;

    const SIZE: Vec2 = vec2(560.0, 620.0);
    /// What every path of the fixture starts with; only a row menu shows a path.
    const DIR: &str = "/nonexistent/khz/";

    type Texts = Vec<(String, Rect)>;

    struct Rig {
        app: App,
        ctx: egui::Context,
        size: Vec2,
        time: f64,
        /// What `frame_keys` returned in the last frame.
        actions: Vec<Action>,
        /// Shapes of the last frame.
        shapes: Vec<egui::epaint::ClippedShape>,
        /// Every text put on the clipboard.
        copied: Vec<String>,
        _ports: TestPorts,
    }

    fn tracks(n: usize) -> Vec<Track> {
        (0..n)
            .map(|i| Track {
                path: format!("{DIR}t{i:02}.mp3").into(),
                duration_ms: Some(60_000),
                ..Default::default()
            })
            .collect()
    }

    impl Rig {
        /// A focused playlist of `n` tracks with the cursor on no row.
        fn new(n: usize, size: Vec2, cfg: Config) -> Self {
            let (mut app, ports) = App::for_test(cfg, None);
            app.playlists = vec![Playlist::new("A"), Playlist::new("B")];
            app.playlists[0].tracks = tracks(n);
            app.active = 0;
            app.ui.playlist_focus = true;
            let ctx = egui::Context::default();
            app.theme.apply(&ctx);
            let mut rig = Rig {
                app,
                ctx,
                size,
                time: 0.0,
                actions: Vec::new(),
                shapes: Vec::new(),
                copied: Vec::new(),
                _ports: ports,
            };
            rig.settle();
            rig
        }

        /// `n` tracks with the cursor on `row`, which alone is selected.
        fn on(n: usize, row: usize) -> Self {
            let mut rig = Self::new(n, SIZE, Config::default());
            rig.cursor(row);
            rig
        }

        /// A focused library tree of `library`, all groups closed, and an empty playlist.
        fn library(library: Vec<Track>) -> Self {
            let cfg = Config {
                show_library: true,
                // The default is the user's own music folder, which no test may scan.
                library_roots: Vec::new(),
                ..Config::default()
            };
            let mut rig = Self::new(0, vec2(1000.0, 620.0), cfg);
            rig.app.ui.playlist_focus = false;
            rig.app.ui.library_focus = true;
            rig.rescan(library);
            rig
        }

        fn rescan(&mut self, library: Vec<Track>) -> Texts {
            self.app.library = library;
            self.app.library_gen += 1;
            self.settle()
        }

        fn open_all(&mut self) {
            let cache = &mut self.app.ui.library_cache;
            for depth in 0..2 {
                let lines = cache.lines(false).to_vec();
                for line in lines {
                    if line.depth == depth && matches!(line.row, Row::Group(_)) {
                        cache.toggle(line.row, false);
                    }
                }
            }
            self.settle();
        }

        /// A click on the tree's visible line, without the pointer.
        fn click_line(&mut self, line: usize, mods: ClickMods) {
            let cache = &mut self.app.ui.library_cache;
            let keys = cache.line_keys(false);
            cache.sel.click(&keys, line, mods);
        }

        fn lines(&mut self) -> usize {
            self.app.ui.library_cache.lines(false).len()
        }

        /// The file names in the playlist.
        fn added(&self) -> Vec<String> {
            let pl = &self.app.playlists[self.app.active];
            pl.tracks
                .iter()
                .map(|t| t.path.file_stem().unwrap().to_string_lossy().into_owned())
                .collect()
        }

        fn cursor(&mut self, row: usize) {
            let pl = &mut self.app.playlists[self.app.active];
            pl.cursor = Some(row);
            pl.anchor = Some(row);
            pl.selected = [row].into();
        }

        /// One frame as the app runs it: the keys in `logic`, then the panels.
        fn frame(&mut self, events: Vec<Event>) -> Texts {
            self.time += 0.05;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let (app, actions) = (&mut self.app, &mut self.actions);
            let out = self.ctx.run_ui(input, |ui| {
                let ctx = ui.ctx().clone();
                *actions = app.frame_keys(&ctx);
                for &a in actions.iter() {
                    app.route_key(&ctx, a);
                }
                crate::ui::show(app, ui);
            });
            let found = painted_texts(&out);
            self.shapes = out.shapes.clone();
            for command in &out.platform_output.commands {
                if let egui::OutputCommand::CopyText(t) = command {
                    self.copied.push(t.clone());
                }
            }
            out.drop_without_applying_deltas();
            found
        }

        /// The texts once the menu, the scroll and the effects have come to rest.
        fn settle(&mut self) -> Texts {
            for _ in 0..11 {
                self.frame(Vec::new());
            }
            self.frame(Vec::new())
        }

        /// The keys pressed and released, all in one frame.
        fn keys(&mut self, keys: &[(Modifiers, Key)]) -> Texts {
            let events = keys
                .iter()
                .flat_map(|&(m, k)| {
                    let held = Event::ModifiersChanged(m);
                    [held, key(m, k, true), key(m, k, false)]
                })
                .collect();
            self.frame(events)
        }

        fn press(&mut self, k: Key) -> Texts {
            self.keys(&[(Modifiers::NONE, k)]);
            self.settle()
        }

        fn shift_f10(&mut self) -> Texts {
            self.keys(&[(Modifiers::SHIFT, Key::F10)]);
            self.settle()
        }

        fn button(&mut self, pos: Pos2, button: PointerButton) -> Texts {
            let click = |pressed| Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: Modifiers::NONE,
            };
            self.frame(vec![Event::PointerMoved(pos)]);
            self.frame(vec![click(true)]);
            self.frame(vec![click(false)]);
            self.settle()
        }

        fn selected(&self) -> Vec<usize> {
            let pl = &self.app.playlists[self.app.active];
            pl.selected.iter().copied().collect()
        }

        fn cursor_row(&self) -> Option<usize> {
            self.app.playlists[self.app.active].cursor
        }

        fn queued(&self) -> Vec<usize> {
            let pl = &self.app.playlists[self.app.active];
            (0..pl.len())
                .filter(|&i| pl.queue_pos(i).is_some())
                .collect()
        }

        fn len(&self) -> usize {
            self.app.playlists[self.app.active].len()
        }

        fn paths(&self) -> Vec<PathBuf> {
            let pl = &self.app.playlists[self.app.active];
            pl.tracks.iter().map(|t| t.path.clone()).collect()
        }

        /// The pointer moves to `pos` and stays there.
        fn rest_pointer(&mut self, pos: Pos2) {
            self.frame(vec![Event::PointerMoved(pos)]);
            self.settle();
        }
    }

    fn wheel(dy: f32) -> Event {
        Event::MouseWheel {
            unit: MouseWheelUnit::Point,
            delta: vec2(0.0, dy),
            phase: TouchPhase::Move,
            modifiers: Modifiers::NONE,
        }
    }

    fn key(modifiers: Modifiers, key: Key, pressed: bool) -> Event {
        Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers,
        }
    }

    /// The row the open menu is for, told by the path at its bottom.
    fn menu_row(found: &Texts) -> Option<usize> {
        let path = found.iter().find(|(t, _)| t.starts_with(DIR))?;
        let stem = PathBuf::from(&path.0);
        stem.file_stem()?.to_str()?.strip_prefix('t')?.parse().ok()
    }

    fn rect_of(found: &Texts, text: &str) -> Rect {
        found
            .iter()
            .find(|(t, _)| t == text)
            .unwrap_or_else(|| panic!("{text} not painted: {found:?}"))
            .1
    }

    #[test]
    fn down_then_enter_activates_the_second_entry() {
        for together in [false, true] {
            let mut rig = Rig::on(5, 2);
            assert_eq!(menu_row(&rig.shift_f10()), Some(2));
            if together {
                rig.keys(&[
                    (Modifiers::NONE, Key::ArrowDown),
                    (Modifiers::NONE, Key::Enter),
                ]);
            } else {
                rig.press(Key::ArrowDown);
                rig.keys(&[(Modifiers::NONE, Key::Enter)]);
            }
            let found = rig.settle();
            assert_eq!(rig.queued(), [2], "together: {together}");
            assert_eq!(menu_row(&found), None, "the entry closes the menu");
            assert_eq!(rig.cursor_row(), Some(2), "the list did not get Down");
        }
    }

    #[test]
    fn keys_walk_the_entries() {
        let down = (Modifiers::NONE, Key::ArrowDown);
        let up = (Modifiers::NONE, Key::ArrowUp);
        let tab = (Modifiers::NONE, Key::Tab);
        let back = (Modifiers::SHIFT, Key::Tab);
        let home = (Modifiers::NONE, Key::Home);
        let end = (Modifiers::NONE, Key::End);
        // The entries: Play, Queue, File info, Copy path, Open folder, Remove.
        let cases: [(&[(Modifiers, Key)], usize); 11] = [
            (&[down, down, down], 3),
            (&[up, up], 4),
            (&[down], 1),
            (&[tab], 1),
            (&[up], 5),
            (&[back], 5),
            (&[end], 5),
            (&[end, home, down], 1),
            (&[end, down, down], 1),
            (&[down, down, up], 1),
            (&[tab, tab, back], 1),
        ];
        for (walk, entry) in cases {
            for together in [false, true] {
                for activate in [Key::Enter, Key::Space] {
                    let mut rig = Rig::on(5, 2);
                    // "Open folder" needs a folder that exists and an opener that tells.
                    let opener = (entry == 4).then(|| {
                        let folder = crate::config::test_dir("walk-folder");
                        rig.app.playlists[0].tracks[2].path = folder.join("a.mp3");
                        let out = opener_probe::record(&mut rig.app, "walk-probe");
                        (folder, out)
                    });
                    rig.shift_f10();
                    let mut keys = walk.to_vec();
                    keys.push((Modifiers::NONE, activate));
                    if together {
                        rig.keys(&keys);
                    } else {
                        for k in keys {
                            rig.keys(&[k]);
                            rig.frame(Vec::new());
                        }
                    }
                    rig.settle();
                    let did = [
                        rig.app.playlists[0].current == Some(2),
                        rig.queued() == [2],
                        rig.app.ui.modals.info.is_some(),
                        !rig.copied.is_empty(),
                        rig.len() == 4,
                    ];
                    // "Open folder", the fifth entry, shows only in what the opener got.
                    let want: [bool; 5] = std::array::from_fn(|i| [0, 1, 2, 3, 5][i] == entry);
                    assert_eq!(did, want, "{walk:?} {activate:?} together: {together}");
                    if let Some((folder, out)) = opener {
                        assert_eq!(opener_probe::opened(&mut rig.app, &out), folder);
                    }
                }
            }
        }
    }

    /// Rows 1, 2 and 4 selected with the cursor on 2: the menu on 4, then that of the cursor.
    fn row_menus(prepare: impl Fn(&mut Rig, usize)) -> [(Rig, usize); 2] {
        [true, false].map(|mouse| {
            let mut rig = Rig::on(6, 2);
            prepare(&mut rig, if mouse { 4 } else { 2 });
            rig.app.playlists[0].selected = [1, 2, 4].into();
            if mouse {
                let row = rect_of(&rig.settle(), "t04").center();
                rig.button(row, PointerButton::Secondary);
                (rig, 4)
            } else {
                rig.shift_f10();
                (rig, 2)
            }
        })
    }

    #[test]
    fn copy_path_of_the_row_menu_takes_the_menus_row() {
        for (mut rig, row) in row_menus(|_, _| {}) {
            let found = rig.settle();
            assert_eq!(menu_row(&found), Some(row));
            let pos = rect_of(&found, "Copy path").center();
            let found = rig.button(pos, PointerButton::Primary);
            assert_eq!(rig.copied, [format!("{DIR}t{row:02}.mp3")]);
            assert!(has(&found, "Path copied"), "{found:?}");
            assert_eq!(menu_row(&found), None, "the entry closes the menu");
            assert_eq!(rig.selected(), [1, 2, 4]);
        }
    }

    #[test]
    fn open_folder_of_the_row_menu_takes_the_menus_row() {
        // Each row has its own folder, which exists.
        let folders = |row: usize| crate::config::test_dir(&format!("row-menu-folder-{row}"));
        let prepare = |rig: &mut Rig, row: usize| {
            let root = folders(row);
            for (i, track) in rig.app.playlists[0].tracks.iter_mut().enumerate() {
                std::fs::create_dir(root.join(i.to_string())).unwrap();
                track.path = root.join(format!("{i}/a.mp3"));
                track.title = Some(format!("t{i:02}"));
            }
        };
        for (mut rig, row) in row_menus(prepare) {
            let found = rig.settle();
            let out = opener_probe::record(&mut rig.app, &format!("row-menu-probe-{row}"));
            let pos = rect_of(&found, "Open folder").center();
            let found = rig.button(pos, PointerButton::Primary);
            assert!(!has(&found, "Open folder"), "the entry closes the menu");
            let got = opener_probe::opened(&mut rig.app, &out);
            let folder = rig.app.playlists[0].tracks[row].path.parent().unwrap();
            assert_eq!(got, folder, "row {row}");
        }
    }

    #[test]
    fn file_info_copy_path_reads_copied_until_the_dialog_closes() {
        let mut rig = Rig::on(3, 1);
        let track = rig.app.playlists[0].tracks[1].clone();
        rig.app.open_info(track.clone());
        let found = rig.settle();
        let places = |found: &Texts| ["Open folder", "Close"].map(|n| rect_of(found, n));
        let before = places(&found);
        let pos = rect_of(&found, "Copy path").center();
        let found = rig.button(pos, PointerButton::Primary);
        assert_eq!(rig.copied, [format!("{DIR}t01.mp3")]);
        assert!(has(&found, "Copied"), "{found:?}");
        assert!(!has(&found, "Copy path"), "{found:?}");
        assert_eq!(places(&found), before);

        let pos = rect_of(&found, "Close").center();
        rig.button(pos, PointerButton::Primary);
        assert!(rig.app.ui.modals.info.is_none());
        rig.app.open_info(track);
        let found = rig.settle();
        assert!(has(&found, "Copy path"), "{found:?}");
        assert!(!has(&found, "Copied"), "{found:?}");
    }

    #[test]
    fn file_info_open_folder_closes_the_dialog() {
        let mut rig = Rig::on(3, 1);
        let root = crate::config::test_dir("info-folder");
        let track = Track::from_path(root.join("a.mp3"));
        rig.app.open_info(track);
        let found = rig.settle();
        rig.app.link_opener = "false".into();
        let pos = rect_of(&found, "Open folder").center();
        rig.button(pos, PointerButton::Primary);
        assert!(rig.app.ui.modals.info.is_none());
        let deadline = Instant::now() + Duration::from_secs(5);
        while rig.app.ui.toasts.is_empty() {
            assert!(Instant::now() < deadline, "the opener said nothing");
            std::thread::sleep(Duration::from_millis(10));
            rig.app.handle_opener();
        }
    }

    #[test]
    fn file_info_cannot_copy_a_path_that_is_not_text() {
        use std::os::unix::ffi::OsStrExt;

        let mut rig = Rig::on(3, 1);
        let path = std::ffi::OsStr::from_bytes(b"/nonexistent/khz/\xff.mp3");
        rig.app.open_info(Track::from_path(path.into()));
        let found = rig.settle();
        let pos = rect_of(&found, "Copy path").center();
        rig.button(pos, PointerButton::Primary);
        assert_eq!(rig.copied, Vec::<String>::new());
        assert!(rig.app.ui.toasts.is_empty(), "the button is disabled");
        // A click hides tooltips until the pointer moves.
        rig.rest_pointer(pos + vec2(1.0, 0.0));
        rig.time += 2.0;
        let found = rig.settle();
        assert!(has(&found, crate::app::PATH_NOT_TEXT), "{found:?}");
    }

    #[test]
    fn open_menu_fires_no_shortcut() {
        let mut rig = Rig::on(5, 2);
        rig.shift_f10();
        for k in [Key::Space, Key::Delete, Key::Q, Key::ArrowDown] {
            // Space activates an entry, so the menu is opened again for the next key.
            rig.shift_f10();
            rig.keys(&[(Modifiers::NONE, k)]);
            assert_eq!(rig.actions, [], "{k:?}");
            rig.settle();
        }
        assert_eq!(rig.len(), 5);
        assert_eq!(rig.cursor_row(), Some(2));
    }

    #[test]
    fn escape_closes_and_the_list_takes_the_keys_again() {
        let mut rig = Rig::on(5, 2);
        rig.shift_f10();
        rig.keys(&[(Modifiers::NONE, Key::Escape)]);
        assert_eq!(rig.actions, []);
        assert_eq!(menu_row(&rig.settle()), None);
        rig.press(Key::ArrowDown);
        assert_eq!(rig.cursor_row(), Some(3));
    }

    #[test]
    fn row_out_of_view_is_scrolled_in() {
        let mut rig = Rig::on(100, 80);
        let found = rig.frame(Vec::new());
        assert!(!found.iter().any(|(t, _)| t == "t80"), "in view: {found:?}");
        let found = rig.shift_f10();
        assert_eq!(menu_row(&found), Some(80));
        // Scrolled to the bottom edge, so the menu is right above it.
        let row = rect_of(&found, "t80");
        let path = rect_of(&found, &format!("{DIR}t80.mp3"));
        let gap = row.top() - path.bottom();
        assert!((0.0..16.0).contains(&gap), "row {row:?}, menu {path:?}");
    }

    #[test]
    fn selection_follows_the_right_click_rule() {
        // The cursor row is one of several selected: all of them stay.
        let mut rig = Rig::on(6, 2);
        rig.app.playlists[0].selected = [1, 2, 4].into();
        assert_eq!(menu_row(&rig.shift_f10()), Some(2));
        assert_eq!(rig.selected(), [1, 2, 4]);
        rig.keys(&[(Modifiers::NONE, Key::End), (Modifiers::NONE, Key::Enter)]);
        rig.settle();
        assert_eq!(rig.len(), 3);

        // The cursor row is not selected: it alone becomes selected.
        let mut rig = Rig::on(6, 2);
        rig.app.playlists[0].selected = [1, 4].into();
        assert_eq!(menu_row(&rig.shift_f10()), Some(2));
        assert_eq!(rig.selected(), [2]);

        // No cursor: the first selected row.
        let mut rig = Rig::new(6, SIZE, Config::default());
        rig.app.playlists[0].selected = [3, 4].into();
        assert_eq!(menu_row(&rig.shift_f10()), Some(3));
        assert_eq!(rig.selected(), [3, 4]);
    }

    #[test]
    fn nothing_to_open_for_is_forgotten() {
        // An empty list.
        let mut rig = Rig::new(0, SIZE, Config::default());
        assert_eq!(menu_row(&rig.shift_f10()), None);
        rig.app.playlists[0].add(tracks(1));
        rig.cursor(0);
        assert_eq!(menu_row(&rig.settle()), None, "a track was added");

        // Neither a cursor nor a selection.
        let mut rig = Rig::new(3, SIZE, Config::default());
        assert_eq!(menu_row(&rig.shift_f10()), None);
        rig.cursor(1);
        assert_eq!(menu_row(&rig.settle()), None, "a row got the cursor");
    }

    #[test]
    fn hidden_or_unfocused_list_opens_nothing_also_later() {
        let mut rig = Rig::on(3, 1);
        rig.app.update_cfg(|c| c.show_playlist = false);
        rig.settle();
        // The focus flag of a hidden list is cleared, so this is the request left untaken.
        rig.app.ui.key_menu.ask();
        rig.settle();
        assert_eq!(menu_row(&rig.shift_f10()), None);
        rig.app.update_cfg(|c| c.show_playlist = true);
        rig.app.ui.playlist_focus = true;
        assert_eq!(menu_row(&rig.settle()), None, "shown again");

        let mut rig = Rig::on(3, 1);
        rig.app.ui.playlist_focus = false;
        assert_eq!(menu_row(&rig.shift_f10()), None);
        rig.app.ui.playlist_focus = true;
        assert_eq!(menu_row(&rig.settle()), None, "focused again");
    }

    #[test]
    fn focused_library_opens_no_playlist_menu() {
        let cfg = Config {
            show_library: true,
            ..Config::default()
        };
        let mut rig = Rig::new(3, vec2(1000.0, 620.0), cfg);
        rig.cursor(1);
        rig.app.ui.playlist_focus = false;
        rig.app.ui.library_focus = true;
        assert_eq!(menu_row(&rig.shift_f10()), None);
        rig.app.ui.library_focus = false;
        rig.app.ui.playlist_focus = true;
        assert_eq!(menu_row(&rig.settle()), None);
    }

    #[test]
    fn open_dialog_keeps_the_key() {
        let mut rig = Rig::on(3, 1);
        rig.app.open_jump();
        assert_eq!(menu_row(&rig.shift_f10()), None);
        rig.app.ui.modals.jump = None;
        assert_eq!(menu_row(&rig.settle()), None);
    }

    #[test]
    fn second_press_and_held_press_change_nothing() {
        let mut rig = Rig::on(5, 2);
        rig.shift_f10();
        rig.press(Key::ArrowDown);
        assert_eq!(menu_row(&rig.shift_f10()), Some(2));
        let mut held = key(Modifiers::SHIFT, Key::F10, true);
        rig.frame(vec![
            Event::ModifiersChanged(Modifiers::SHIFT),
            held.clone(),
        ]);
        if let Event::Key { repeat, .. } = &mut held {
            *repeat = true;
        }
        rig.frame(vec![held]);
        rig.frame(vec![key(Modifiers::SHIFT, Key::F10, false)]);
        rig.settle();
        rig.press(Key::Enter);
        assert_eq!(rig.queued(), [2], "the focus stayed on the second entry");
    }

    #[test]
    fn replaces_a_mouse_menu() {
        let mut rig = Rig::on(5, 0);
        let row = rect_of(&rig.settle(), "t01").center();
        assert_eq!(
            menu_row(&rig.button(row, PointerButton::Secondary)),
            Some(1)
        );
        // A mouse menu leaves the keys to the list.
        rig.press(Key::ArrowDown);
        assert_eq!(rig.cursor_row(), Some(2));
        let found = rig.shift_f10();
        assert_eq!(menu_row(&found), Some(2));
        assert_eq!(found.iter().filter(|(t, _)| t == "Play").count(), 1);
        rig.press(Key::ArrowDown);
        assert_eq!(rig.cursor_row(), Some(2), "the menu has the keys");
    }

    #[test]
    fn menu_is_for_the_row_the_cursor_ends_on() {
        let mut rig = Rig::on(5, 1);
        rig.keys(&[
            (Modifiers::SHIFT, Key::F10),
            (Modifiers::NONE, Key::ArrowDown),
        ]);
        assert_eq!(menu_row(&rig.settle()), Some(2));

        // Ctrl+Z is routed after Shift+F10 and moves the cursor to the row brought back.
        let mut rig = Rig::on(5, 3);
        rig.app.playlists[0].selected = [0].into();
        rig.app.playlists[0].cursor = Some(0);
        rig.press(Key::Delete);
        rig.cursor(2);
        rig.keys(&[(Modifiers::SHIFT, Key::F10), (Modifiers::CTRL, Key::Z)]);
        let found = rig.settle();
        assert_eq!(rig.cursor_row(), Some(0));
        assert_eq!(menu_row(&found), Some(0));
    }

    #[test]
    fn right_click_on_another_row_gives_its_mouse_menu() {
        let mut rig = Rig::new(12, vec2(SIZE.x, 900.0), Config::default());
        rig.cursor(8);
        let row = rect_of(&rig.settle(), "t01");
        rig.shift_f10();
        let at = pos2(row.left() + 1.0, row.center().y);
        assert_eq!(menu_row(&rig.button(at, PointerButton::Secondary)), Some(1));
        rig.press(Key::ArrowDown);
        assert_eq!(rig.cursor_row(), Some(2), "the list has the keys");
    }

    #[test]
    fn sliding_row_has_its_menu_at_the_resting_place() {
        let mut rig = Rig::on(10, 0);
        rig.keys(&[(Modifiers::NONE, Key::Delete)]);
        rig.cursor(3);
        rig.keys(&[(Modifiers::SHIFT, Key::F10)]);
        assert!(rig.app.ui.row_motion.fade.is_some(), "no effect runs");
        // The second frame of the menu, the first one shown where it stays.
        let early = rect_of(&rig.frame(Vec::new()), "Play");
        assert!(rig.app.ui.row_motion.fade.is_some(), "the effect is over");
        let found = rig.settle();
        assert_eq!(menu_row(&found), Some(4));
        assert_eq!(rect_of(&found, "Play"), early);
    }

    #[test]
    fn menu_goes_above_a_row_at_the_bottom() {
        let mut rig = Rig::on(100, 99);
        let found = rig.shift_f10();
        assert_eq!(menu_row(&found), Some(99));
        let row = rect_of(&found, "t99");
        let path = rect_of(&found, &format!("{DIR}t99.mp3"));
        assert!(path.bottom() <= row.top(), "row {row:?}, menu {path:?}");
    }

    #[test]
    fn menu_higher_than_the_window_scrolls_to_the_focused_entry() {
        let cfg = Config {
            playlist_text_size: 24.0,
            show_eq: false,
            ..Config::default()
        };
        let mut rig = Rig::new(3, vec2(560.0, 140.0), cfg);
        rig.cursor(0);
        let found = rig.shift_f10();
        assert!(found.iter().any(|(t, _)| t == "Play"), "{found:?}");
        assert!(
            !found.iter().any(|(t, _)| t == "Remove selected"),
            "the whole menu fits: {found:?}"
        );
        let found = rig.press(Key::End);
        let last = rect_of(&found, "Remove selected");
        assert!(last.top() >= 0.0 && last.bottom() <= 140.0, "{last:?}");
    }

    #[test]
    fn menu_of_a_row_no_longer_shown_closes() {
        let closed = |rig: &mut Rig, what: &str| {
            let found = rig.settle();
            assert_eq!(menu_row(&found), None, "{what}");
            rig.keys(&[(Modifiers::NONE, Key::Space)]);
            assert_eq!(rig.actions, [Action::TogglePlay], "{what}");
        };

        let mut rig = Rig::on(100, 1);
        let over = rect_of(&rig.settle(), "t01").left_center();
        rig.shift_f10();
        rig.frame(vec![Event::PointerMoved(over)]);
        rig.frame(vec![wheel(-600.0)]);
        for _ in 0..3 {
            rig.settle();
        }
        closed(&mut rig, "scrolled away");

        let mut rig = Rig::on(5, 1);
        rig.shift_f10();
        rig.app.active = 1;
        closed(&mut rig, "another tab");

        let mut rig = Rig::on(5, 1);
        rig.shift_f10();
        rig.app.update_cfg(|c| c.show_playlist = false);
        closed(&mut rig, "list hidden");
    }

    #[test]
    fn file_info_dialog_takes_the_keys() {
        let mut rig = Rig::on(5, 2);
        rig.shift_f10();
        rig.keys(&[
            (Modifiers::NONE, Key::ArrowDown),
            (Modifiers::NONE, Key::ArrowDown),
            (Modifiers::NONE, Key::Enter),
        ]);
        rig.settle();
        let info = rig.app.ui.modals.info.as_ref().expect("the dialog is open");
        assert_eq!(info.path, PathBuf::from(format!("{DIR}t02.mp3")));
        rig.keys(&[(Modifiers::NONE, Key::Delete)]);
        assert_eq!(rig.actions, []);
        assert_eq!(rig.len(), 5);
    }

    fn album(artist: &str, names: &[&str]) -> Vec<Track> {
        names
            .iter()
            .map(|name| Track {
                path: format!("{DIR}{name}.mp3").into(),
                artist: Some(artist.into()),
                album: Some(format!("{artist} album")),
                ..Default::default()
            })
            .collect()
    }

    /// Two artists with one album each. Open, the lines are: 0 Aaa, 1 its album, 2 a1, 3 a2,
    /// 4 Bbb, 5 its album, 6 b1, 7 b2.
    fn two_groups() -> Vec<Track> {
        [album("Aaa", &["a1", "a2"]), album("Bbb", &["b1", "b2"])].concat()
    }

    fn one() -> ClickMods {
        ClickMods::default()
    }

    fn ctrl() -> ClickMods {
        ClickMods {
            ctrl: true,
            shift: false,
        }
    }

    fn has(found: &Texts, text: &str) -> bool {
        found.iter().any(|(t, _)| t == text)
    }

    /// Whether a menu of the tree is open.
    fn tree_menu(found: &Texts) -> bool {
        has(found, "Add to playlist") || has(found, "Add selection to playlist")
    }

    #[test]
    fn tree_group_has_its_menu_and_does_not_toggle() {
        for open in [false, true] {
            let mut rig = Rig::library(two_groups());
            if open {
                rig.open_all();
            }
            let lines = rig.lines();
            rig.click_line(if open { 4 } else { 1 }, one());
            let found = rig.shift_f10();
            assert!(has(&found, "Add to playlist"), "{found:?}");
            assert!(!has(&found, "File info"), "{found:?}");
            assert_eq!(rig.lines(), lines, "open: {open}");
            rig.press(Key::Enter);
            assert_eq!(rig.added(), ["b1", "b2"], "open: {open}");
            assert_eq!(rig.lines(), lines, "open: {open}");
        }
    }

    #[test]
    fn edit_tags_is_offered_for_a_group_and_for_several_rows() {
        let files = |names: &[&str]| -> Vec<PathBuf> {
            names
                .iter()
                .map(|n| format!("{DIR}{n}.mp3").into())
                .collect()
        };
        let edit = |rig: &mut Rig| {
            let found = rig.shift_f10();
            assert!(has(&found, "Edit tags…"), "{found:?}");
            rig.press(Key::End);
            rig.press(Key::Enter);
            let dialog = rig.app.ui.modals.tags.as_ref().expect("the window is open");
            dialog.paths().to_vec()
        };
        // A group, of one selected line.
        let mut rig = Rig::library(two_groups());
        rig.open_all();
        rig.click_line(4, one());
        assert_eq!(edit(&mut rig), files(&["b1", "b2"]));

        // Several rows: all of them, not only the menu's.
        let mut rig = Rig::library(two_groups());
        rig.open_all();
        rig.click_line(2, one());
        rig.click_line(6, ctrl());
        assert_eq!(edit(&mut rig), files(&["a1", "b1"]));

        // One track is edited in File info.
        let mut rig = Rig::library(two_groups());
        rig.open_all();
        rig.click_line(3, one());
        let found = rig.shift_f10();
        assert!(has(&found, "File info"), "{found:?}");
        assert!(!has(&found, "Edit tags…"), "{found:?}");
    }

    #[test]
    fn tree_track_menu_has_file_info() {
        let mut rig = Rig::library(two_groups());
        rig.open_all();
        rig.click_line(3, one());
        let found = rig.shift_f10();
        assert!(has(&found, "File info"), "{found:?}");
        rig.press(Key::End);
        rig.press(Key::Enter);
        let info = rig.app.ui.modals.info.as_ref().expect("the dialog is open");
        assert_eq!(info.path, PathBuf::from(format!("{DIR}a2.mp3")));
    }

    #[test]
    fn tree_menu_names_the_keys_of_the_tree() {
        let enter = crate::shortcuts::key_of(Action::PlaySelected);
        let q = crate::shortcuts::key_of(Action::EnqueueSelected);
        let info = crate::shortcuts::key_of(Action::FileInfo);
        let track = || {
            let mut rig = Rig::library(two_groups());
            rig.open_all();
            rig.click_line(3, one());
            rig
        };
        for multi in [false, true] {
            let mut rig = track();
            if multi {
                rig.click_line(6, ctrl());
            }
            let found = rig.shift_f10();
            let names = if multi {
                ["Add selection to playlist", "Enqueue selection"]
            } else {
                ["Add to playlist", "Enqueue"]
            };
            for (name, key) in names.into_iter().zip([&enter, &q]) {
                let (name, key) = (rect_of(&found, name), rect_of(&found, key));
                assert!((name.center().y - key.center().y).abs() < 3.0, "{found:?}");
                assert!(key.left() > name.right(), "{found:?}");
            }
            assert!(!found.iter().any(|(t, _)| t.contains(&info)), "{found:?}");
        }

        // The keys do on the focused tree what their entries do.
        for (at, key) in [Key::Enter, Key::Q].into_iter().enumerate() {
            let mut by_menu = track();
            by_menu.shift_f10();
            for _ in 0..at {
                by_menu.press(Key::ArrowDown);
            }
            by_menu.press(Key::Enter);
            let mut by_key = track();
            by_key.press(key);
            assert_eq!(by_key.added(), ["a2"], "{key:?}");
            assert_eq!(by_key.added(), by_menu.added(), "{key:?}");
            assert_eq!(by_key.queued(), by_menu.queued(), "{key:?}");
        }
    }

    /// `shape` and the shapes nested in it, in paint order: a frame nests its fill.
    fn leaves<'a>(shape: &'a egui::Shape, out: &mut Vec<&'a egui::Shape>) {
        match shape {
            egui::Shape::Vec(all) => all.iter().for_each(|s| leaves(s, out)),
            one => out.push(one),
        }
    }

    /// The colour of the text `text` and the fill it is painted on.
    fn colours(rig: &Rig, text: &str) -> (Color32, Color32) {
        let mut shapes = Vec::new();
        for c in &rig.shapes {
            leaves(&c.shape, &mut shapes);
        }
        let (at, shape) = shapes
            .iter()
            .enumerate()
            .find_map(|(i, s)| match s {
                egui::Shape::Text(t) if t.galley.text() == text => Some((i, t)),
                _ => None,
            })
            .unwrap_or_else(|| panic!("{text} not painted"));
        let own = shape.galley.job.sections[0].format.color;
        let colour = shape.override_text_color.unwrap_or(match own {
            Color32::PLACEHOLDER => shape.fallback_color,
            own => own,
        });
        let pos = shape.galley.rect.translate(shape.pos.to_vec2()).center();
        let ground = shapes[..at]
            .iter()
            .filter_map(|s| match s {
                egui::Shape::Rect(r) if r.rect.contains(pos) => Some(r.fill),
                _ => None,
            })
            .fold(Color32::TRANSPARENT, |below, fill| below.blend(fill));
        (colour, ground)
    }

    #[test]
    fn menu_keys_are_readable() {
        let info = crate::shortcuts::key_of(Action::FileInfo);
        let palettes = Theme::test_palettes();
        // A menu of its own, opened in `theme`.
        let open = |theme: &Theme| {
            let mut rig = Rig::on(5, 2);
            theme.apply(&rig.ctx);
            rig.app.theme = theme.clone();
            let found = rig.shift_f10();
            (rig, found)
        };
        for (i, theme) in palettes.iter().enumerate() {
            let (mut rig, found) = open(theme);
            let readable = |rig: &Rig, state: &str| {
                let (name, ground) = colours(rig, "File info");
                let (key, under) = colours(rig, &info);
                assert_eq!((key, under), (name, ground), "{state}");
                let ratio = contrast(key, ground);
                assert!(ratio >= Theme::TEXT_CONTRAST, "{state}: {ratio}");
                ground
            };
            let rest = readable(&rig, "at rest");
            rig.rest_pointer(rect_of(&found, "File info").center());
            assert_ne!(readable(&rig, "hovered"), rest);
            rig.frame(vec![Event::PointerGone]);
            rig.press(Key::ArrowDown);
            rig.press(Key::ArrowDown);
            assert_ne!(readable(&rig, "focused"), rest);

            // The theme changes with the menu open: it looks as one opened in the new theme.
            let next = &palettes[(i + 1) % palettes.len()];
            let (mut rig, _) = open(theme);
            next.apply(&rig.ctx);
            rig.app.theme = next.clone();
            rig.settle();
            readable(&rig, "theme changed");
            assert_eq!(colours(&rig, &info), colours(&open(next).0, &info));
        }
    }

    #[test]
    fn tree_menu_follows_the_right_click_rule() {
        // The cursor line is one of several selected.
        let mut rig = Rig::library(two_groups());
        rig.open_all();
        rig.click_line(2, one());
        rig.click_line(6, ctrl());
        let found = rig.shift_f10();
        assert!(has(&found, "Add selection to playlist"), "{found:?}");
        assert!(!has(&found, "File info"), "{found:?}");
        rig.press(Key::Enter);
        assert_eq!(rig.added(), ["a1", "b1"]);

        // The cursor line was taken out of the selection: it alone becomes selected.
        let mut rig = Rig::library(two_groups());
        rig.open_all();
        rig.click_line(2, one());
        rig.click_line(6, ctrl());
        rig.click_line(3, ctrl());
        rig.click_line(3, ctrl());
        let found = rig.shift_f10();
        assert!(has(&found, "Add to playlist"), "{found:?}");
        assert!(has(&found, "File info"), "{found:?}");
        let cache = &rig.app.ui.library_cache;
        assert_eq!(cache.sel.len(), 1);
        rig.press(Key::Enter);
        assert_eq!(rig.added(), ["a2"]);
    }

    #[test]
    fn tree_line_out_of_view_is_scrolled_in() {
        let names: Vec<String> = (0..100).map(|i| format!("t{i:02}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut rig = Rig::library(album("Aaa", &names));
        rig.open_all();
        rig.click_line(82, one());
        assert!(!has(&rig.settle(), "t80"), "in view");
        let found = rig.shift_f10();
        let row = rect_of(&found, "t80");
        let last = rect_of(&found, "File info");
        let gap = row.top() - last.bottom();
        assert!((0.0..16.0).contains(&gap), "row {row:?}, menu {last:?}");
        rig.press(Key::Enter);
        assert_eq!(rig.added(), ["t80"]);
    }

    #[test]
    fn tree_with_no_cursor_line_opens_nothing_also_later() {
        // An empty library.
        let mut rig = Rig::library(Vec::new());
        assert!(!tree_menu(&rig.shift_f10()));
        assert!(!tree_menu(&rig.rescan(two_groups())), "tracks were found");

        // No cursor.
        assert!(!tree_menu(&rig.shift_f10()));
        rig.click_line(0, one());
        assert!(!tree_menu(&rig.settle()), "a line got the cursor");

        // The cursor line's group is closed.
        rig.open_all();
        rig.click_line(2, one());
        let artist = rig.app.ui.library_cache.lines(false)[0].row;
        rig.app.ui.library_cache.toggle(artist, false);
        assert!(!tree_menu(&rig.shift_f10()));
        rig.app.ui.library_cache.toggle(artist, false);
        assert!(!tree_menu(&rig.settle()), "the group was opened");

        // The search filters the cursor line out.
        rig.app.ui.library_search = "b1".into();
        rig.settle();
        assert!(!tree_menu(&rig.shift_f10()));
        rig.app.ui.library_search.clear();
        assert!(!tree_menu(&rig.settle()), "the search was cleared");
    }

    #[test]
    fn library_search_field_keeps_the_key() {
        let mut rig = Rig::library(two_groups());
        rig.click_line(0, one());
        rig.app.ui.library_search_focus = true;
        rig.settle();
        rig.keys(&[(Modifiers::SHIFT, Key::F10)]);
        assert_eq!(rig.actions, []);
        assert!(!tree_menu(&rig.settle()));
    }

    #[test]
    fn focused_playlist_has_its_menu_beside_a_shown_library() {
        let mut rig = Rig::library(two_groups());
        rig.click_line(0, one());
        rig.app.playlists[0].tracks = tracks(3);
        rig.cursor(1);
        rig.app.ui.library_focus = false;
        rig.app.ui.playlist_focus = true;
        let found = rig.shift_f10();
        assert_eq!(menu_row(&found), Some(1));
        assert!(!tree_menu(&found), "{found:?}");
    }

    #[test]
    fn rescan_keeps_the_menu_with_its_row() {
        let mut rig = Rig::library(two_groups());
        rig.open_all();
        rig.click_line(6, one());
        let before = rect_of(&rig.shift_f10(), "Add to playlist");

        // A new artist above pushes the row down by one line.
        let mut more = two_groups();
        more.extend(album("0", &["new"]));
        let found = rig.rescan(more);
        let after = rect_of(&found, "Add to playlist");
        assert!(after.top() > before.top(), "{before:?} {after:?}");
        rig.press(Key::Enter);
        assert_eq!(rig.added(), ["b1"]);

        rig.click_line(7, one());
        assert!(tree_menu(&rig.shift_f10()));
        let found = rig.rescan(album("Aaa", &["a1"]));
        assert!(!tree_menu(&found), "{found:?}");
        rig.keys(&[(Modifiers::NONE, Key::Space)]);
        assert_eq!(rig.actions, [Action::TogglePlay]);
    }

    /// Tracks are told by their number in the fixture, which a removal above does not change.
    struct State {
        name: &'static str,
        len: usize,
        cursor: usize,
        selected: &'static [usize],
        /// Rows removed from the top with Del just before the menu is asked for.
        removed_above: usize,
        /// Shift+F10 again while the menu is open.
        again: bool,
        /// What "Remove selected" of the menu must take.
        hit: &'static [usize],
    }

    #[test]
    fn keyboard_menu_hits_the_cursor_row() {
        let plain = State {
            name: "pointer on another row",
            len: 6,
            cursor: 3,
            selected: &[3],
            removed_above: 0,
            again: false,
            hit: &[3],
        };
        let states = [
            State {
                name: "cursor row out of view",
                len: 100,
                cursor: 80,
                selected: &[80],
                hit: &[80],
                ..plain
            },
            State {
                name: "one of several selected",
                selected: &[2, 3, 5],
                hit: &[2, 3, 5],
                ..plain
            },
            State {
                name: "outside the selection",
                selected: &[0, 5],
                ..plain
            },
            State {
                name: "rows above just removed",
                len: 10,
                cursor: 5,
                selected: &[5],
                removed_above: 2,
                hit: &[5],
                ..plain
            },
            State {
                name: "second Shift+F10",
                again: true,
                ..plain
            },
            plain,
        ];
        let down = (Modifiers::NONE, Key::ArrowDown);
        let shift_f10 = (Modifiers::SHIFT, Key::F10);
        for s in states {
            let mut rig = Rig::on(s.len, s.cursor);
            // The second row, which is never the cursor row.
            let over = rect_of(&rig.settle(), "t01").center();
            rig.rest_pointer(over);
            if s.removed_above > 0 {
                rig.app.playlists[0].selected = (0..s.removed_above).collect();
                rig.keys(&[(Modifiers::NONE, Key::Delete)]);
            }
            rig.cursor(s.cursor - s.removed_above);
            rig.app.playlists[0].selected =
                s.selected.iter().map(|&t| t - s.removed_above).collect();

            rig.keys(&[shift_f10]);
            let fading = rig.app.ui.row_motion.fade.is_some();
            assert_eq!(fading, s.removed_above > 0, "{}", s.name);
            let found = rig.frame(Vec::new());
            assert_eq!(menu_row(&found), Some(s.cursor), "{}", s.name);

            // Five times Down from "Play" is "Remove selected".
            rig.keys(&[down]);
            if s.again {
                rig.keys(&[shift_f10]);
            }
            rig.keys(&[down, down, down, down, (Modifiers::NONE, Key::Enter)]);
            rig.settle();
            let left: Vec<PathBuf> = tracks(s.len)
                .into_iter()
                .enumerate()
                .filter(|(t, _)| *t >= s.removed_above && !s.hit.contains(t))
                .map(|(_, track)| track.path)
                .collect();
            assert_eq!(rig.paths(), left, "{}", s.name);
        }
    }

    #[test]
    fn keyboard_menu_hits_the_tree_cursor() {
        // Twelve artists with one album of three tracks each: five lines per artist once open.
        let library: Vec<Track> = (0..12)
            .flat_map(|a| {
                let names = [1, 2, 3].map(|t| format!("a{a:02}_{t}"));
                album(&format!("A{a:02}"), &names.each_ref().map(String::as_str))
            })
            .collect();
        let cases: [(usize, &[&str]); 3] = [
            // The artist, the album and the second track of the third artist.
            (10, &["a02_1", "a02_2", "a02_3"]),
            (11, &["a02_1", "a02_2", "a02_3"]),
            (13, &["a02_2"]),
        ];
        for (line, names) in cases {
            let mut rig = Rig::library(library.clone());
            rig.open_all();
            // A short scroll, so the cursor line's number is also that of another line in view.
            let found = rig.settle();
            rig.rest_pointer(rect_of(&found, "a04_1").center());
            rig.frame(vec![wheel(-100.0)]);
            for _ in 0..3 {
                rig.settle();
            }
            let found = rig.settle();
            assert!(!has(&found, "a00_1"), "the tree did not scroll");
            rig.rest_pointer(rect_of(&found, "a04_1").center());
            rig.click_line(line, one());

            let found = rig.shift_f10();
            // Without a menu, Enter would add the cursor line's tracks all the same.
            assert!(has(&found, "Add to playlist"), "line {line}: {found:?}");
            // The first entry is "Add to playlist".
            rig.press(Key::Enter);
            let want: Vec<PathBuf> = names
                .iter()
                .map(|n| format!("{DIR}{n}.mp3").into())
                .collect();
            assert_eq!(rig.paths(), want, "line {line}");
        }
    }

    /// The menu of a row near the bottom of a low list goes above it, over the list's top.
    #[test]
    fn menu_above_a_row_of_a_low_list_does_not_scroll_it() {
        for height in [330.0, 360.0] {
            let cfg = Config {
                show_eq: false,
                ..Config::default()
            };
            let mut rig = Rig::new(100, vec2(560.0, height), cfg);
            rig.cursor(50);
            rig.app.ui.scroll_to = Some((50, ScrollMode::Nearest));
            let row = rect_of(&rig.settle(), "t50");
            let found = rig.shift_f10();
            assert_eq!(menu_row(&found), Some(50), "height {height}");
            assert_eq!(rect_of(&found, "t50"), row, "height {height}");
            assert!(rect_of(&found, "Play").bottom() < row.top());
        }
    }

    #[test]
    fn menu_above_a_line_of_a_low_tree_does_not_scroll_it() {
        let names: Vec<String> = (0..100).map(|i| format!("t{i:02}")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        for height in [150.0, 170.0] {
            let mut rig = Rig::library(album("Aaa", &names));
            rig.size.y = height;
            rig.open_all();
            // Line 52 is the fifty-first track; a move of the cursor brings it into view.
            rig.click_line(51, one());
            rig.press(Key::ArrowDown);
            let row = rect_of(&rig.settle(), "t50");
            let found = rig.shift_f10();
            assert!(tree_menu(&found), "height {height}: {found:?}");
            assert_eq!(rect_of(&found, "t50"), row, "height {height}");
            assert!(rect_of(&found, "Add to playlist").bottom() < row.top());
        }
    }

    /// What "remove missing files" does to the list while a menu is open.
    fn remove_row(rig: &mut Rig, row: usize) {
        rig.app.playlists[0].remove(&[row].into());
    }

    #[test]
    fn keyboard_menu_closes_when_its_row_leaves_the_selection() {
        let mut rig = Rig::on(10, 3);
        assert_eq!(menu_row(&rig.shift_f10()), Some(3));
        rig.press(Key::End);
        remove_row(&mut rig, 7);
        rig.frame(Vec::new());
        // "Remove selected" had the focus, and would take the row now at 7.
        rig.keys(&[(Modifiers::NONE, Key::Enter)]);
        assert_eq!(menu_row(&rig.settle()), None);
        assert_eq!(rig.len(), 9);

        let mut rig = Rig::on(10, 3);
        rig.shift_f10();
        remove_row(&mut rig, 7);
        rig.frame(Vec::new());
        rig.keys(&[(Modifiers::NONE, Key::Space)]);
        assert_eq!(rig.actions, [Action::TogglePlay], "the app has the keys");
    }

    #[test]
    fn mouse_menu_closes_when_its_row_leaves_the_selection() {
        let mut rig = Rig::on(10, 0);
        let row = rect_of(&rig.settle(), "t03").center();
        assert_eq!(
            menu_row(&rig.button(row, PointerButton::Secondary)),
            Some(3)
        );
        remove_row(&mut rig, 7);
        assert_eq!(menu_row(&rig.settle()), None);
    }

    #[test]
    fn menu_closes_when_another_row_is_dragged() {
        // High enough for the menu to open below row 3, which leaves row 1 free.
        let mut rig = Rig::new(10, vec2(SIZE.x, 720.0), Config::default());
        rig.cursor(3);
        let from = rect_of(&rig.settle(), "t01").center();
        rig.shift_f10();
        let to = from + vec2(20.0, 0.0);
        let press = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        rig.frame(vec![Event::PointerMoved(from)]);
        rig.frame(vec![press(from, true)]);
        rig.frame(vec![Event::PointerMoved(to)]);
        rig.frame(vec![press(to, false)]);
        let found = rig.settle();
        assert_eq!(rig.selected(), [1], "the row was not dragged");
        assert_eq!(menu_row(&found), None);
    }

    #[test]
    fn menu_on_one_of_several_selected_rows_stays_open() {
        let mut rig = Rig::on(10, 0);
        rig.app.playlists[0].selected = [3, 5].into();
        let row = rect_of(&rig.settle(), "t03").center();
        assert_eq!(
            menu_row(&rig.button(row, PointerButton::Secondary)),
            Some(3)
        );
        remove_row(&mut rig, 9);
        rig.app.playlists[0].selected = [3, 5].into();
        assert_eq!(menu_row(&rig.settle()), Some(3));
    }

    /// A selected line the search hid comes back while the menu is open: the "selection"
    /// entries must not take it.
    #[test]
    fn tree_menu_does_not_take_a_line_the_search_brings_back() {
        let mut rig = Rig::library(two_groups());
        rig.open_all();
        rig.click_line(2, one());
        rig.click_line(3, ctrl());
        rig.click_line(6, ctrl());
        rig.app.ui.library_search = "Aaa".into();
        let found = rig.settle();
        let row = rect_of(&found, "a1").center();
        let found = rig.button(row, PointerButton::Secondary);
        assert!(has(&found, "Add selection to playlist"), "{found:?}");
        rig.keys(&[(Modifiers::CTRL, Key::F)]);
        rig.settle();
        rig.keys(&[(Modifiers::COMMAND, Key::A)]);
        rig.keys(&[(Modifiers::NONE, Key::Backspace)]);
        let found = rig.settle();
        assert_eq!(rig.app.ui.library_search, "");
        if has(&found, "Add selection to playlist") {
            let entry = rect_of(&found, "Add selection to playlist").center();
            rig.button(entry, PointerButton::Primary);
        }
        assert!(
            !rig.added().contains(&"b1".to_string()),
            "{:?}",
            rig.added()
        );
        assert!(!tree_menu(&rig.settle()));
    }

    const NO_FOLDERS: &str = "No music folders yet. Add one, and its music shows here.";
    const NO_TRACKS: &str = "No tracks found in your music folders. If a folder is on a drive \
                             that is not connected, connect it, then rescan.";
    const NO_MATCH: &str = "Nothing matches.";

    /// An empty library with a music folder that holds nothing.
    fn empty_with_folder(name: &str) -> Rig {
        let mut rig = Rig::library(Vec::new());
        let dir = crate::config::test_dir(name);
        rig.app.update_cfg(|c| c.library_roots = vec![dir]);
        rig.settle();
        rig
    }

    /// The lowest `text`: the hint's button, not the one of the same name in the header.
    fn lowest(found: &Texts, text: &str) -> Rect {
        found
            .iter()
            .filter(|(t, _)| t == text)
            .map(|(_, r)| *r)
            .max_by(|a, b| a.top().total_cmp(&b.top()))
            .unwrap_or_else(|| panic!("{text} not painted: {found:?}"))
    }

    fn count(found: &Texts, text: &str) -> usize {
        found.iter().filter(|(t, _)| t == text).count()
    }

    /// Settings is open at Library; closes it.
    #[track_caller]
    fn settings_at_library(rig: &mut Rig) {
        assert!(rig.app.ui.modals.settings_open);
        let found = rig.settle();
        assert!(has(&found, "Add folder…"), "{found:?}");
        rig.app.ui.modals.settings_open = false;
        rig.settle();
    }

    #[test]
    fn empty_library_says_what_to_do() {
        let mut rig = Rig::library(Vec::new());
        let found = rig.settle();
        assert!(has(&found, NO_FOLDERS), "{found:?}");
        let at = rect_of(&found, "Add music folder…").center();
        rig.button(at, PointerButton::Primary);
        settings_at_library(&mut rig);

        let mut rig = empty_with_folder("hint-no-tracks");
        let found = rig.settle();
        assert!(has(&found, NO_TRACKS), "{found:?}");
        let at = rect_of(&found, "Music folders…").center();
        rig.button(at, PointerButton::Primary);
        settings_at_library(&mut rig);
        let at = lowest(&rig.settle(), "Rescan").center();
        assert!(rig.app.scan_progress.is_none());
        let found = rig.button(at, PointerButton::Primary);
        assert!(rig.app.scan_progress.is_some());
        assert!(!has(&found, NO_TRACKS), "{found:?}");
        assert!(!has(&found, "Music folders…"), "{found:?}");
        assert_eq!(count(&found, "Rescan"), 1, "only the header's: {found:?}");
        rig.app.scan_progress = None;
        let found = rig.settle();
        assert!(has(&found, NO_TRACKS), "the scan ended: {found:?}");
    }

    #[test]
    fn a_quiet_scan_leaves_the_panel_as_it_is() {
        let mut rig = empty_with_folder("hint-quiet-scan");
        let dir = crate::config::test_dir("hint-quiet-scan-db");
        rig.app.db_path = dir.join("library.db");
        let request = crate::library::scanner::ScanRequest::Full { force: false };
        rig.app.request_scan(request, true);
        let found = rig.settle();
        assert!(
            !found.iter().any(|(t, _)| t.starts_with("Scanning")),
            "{found:?}"
        );
        assert!(has(&found, NO_TRACKS), "{found:?}");
        let queued = |rig: &Rig| {
            let toasts = rig.app.ui.toasts.iter();
            toasts.filter(|t| t.0 == "Library scan queued").count()
        };
        assert_eq!(queued(&rig), 0);

        let header = found
            .iter()
            .filter(|(t, _)| t == "Rescan")
            .map(|(_, r)| *r)
            .min_by(|a, b| a.top().total_cmp(&b.top()))
            .expect("the header's Rescan");
        rig.button(header.center(), PointerButton::Primary);
        assert_eq!(queued(&rig), 1);

        let at = rect_of(&rig.settle(), "Music folders…").center();
        rig.button(at, PointerButton::Primary);
        let at = rect_of(&rig.settle(), "Rescan now").center();
        rig.button(at, PointerButton::Primary);
        assert_eq!(queued(&rig), 2);

        // It writes into the test directory, so it ends before that is removed.
        assert!(rig.app.wait_for_scan());
    }

    #[test]
    fn search_without_hits_offers_to_clear_it() {
        let mut rig = Rig::library(two_groups());
        rig.open_all();
        let lines = rig.lines();
        rig.app.ui.library_search = "   ".into();
        let found = rig.settle();
        assert!(!has(&found, NO_MATCH), "blanks are no search: {found:?}");

        rig.app.ui.library_search = "no such thing".into();
        let found = rig.settle();
        assert!(has(&found, NO_MATCH), "{found:?}");
        rig.app.scan_progress = Some((0, 0));
        let found = rig.settle();
        assert!(has(&found, NO_MATCH), "also during a scan: {found:?}");
        rig.app.scan_progress = None;

        let at = rect_of(&rig.settle(), "Clear search").center();
        let found = rig.button(at, PointerButton::Primary);
        assert_eq!(rig.app.ui.library_search, "");
        assert!(!has(&found, NO_MATCH), "{found:?}");
        assert_eq!(rig.lines(), lines, "the open groups stay");
        rig.frame(vec![Event::Text("a".into())]);
        assert_eq!(rig.app.ui.library_search, "a", "the field has the focus");

        // Removed folders whose tracks remain: the tree.
        let mut rig = Rig::library(two_groups());
        assert!(rig.app.cfg.library_roots.is_empty());
        let found = rig.settle();
        assert!(!has(&found, NO_FOLDERS), "{found:?}");
    }

    /// Presses Tab until the focus is on the widget painted around `text`.
    #[track_caller]
    fn tab_to(rig: &mut Rig, text: &str) {
        for _ in 0..30 {
            let found = rig.press(Key::Tab);
            let at = lowest(&found, text).center();
            let focused = rig.ctx.memory(|m| m.focused());
            let focused = focused.and_then(|id| rig.ctx.read_response(id));
            if focused.is_some_and(|r| r.rect.contains(at)) {
                return;
            }
        }
        panic!("Tab does not reach {text}");
    }

    #[test]
    fn hint_buttons_work_by_keyboard() {
        let mut rig = Rig::library(Vec::new());
        tab_to(&mut rig, "Add music folder…");
        rig.press(Key::Enter);
        settings_at_library(&mut rig);

        let mut rig = empty_with_folder("hint-keys-folders");
        tab_to(&mut rig, "Music folders…");
        rig.press(Key::Enter);
        settings_at_library(&mut rig);

        let mut rig = empty_with_folder("hint-keys-rescan");
        tab_to(&mut rig, "Rescan");
        rig.press(Key::Enter);
        assert!(rig.app.scan_progress.is_some());
        let found = rig.settle();
        assert!(!has(&found, NO_TRACKS), "{found:?}");
        rig.keys(&[(Modifiers::NONE, Key::Space)]);
        assert_eq!(rig.actions, [Action::TogglePlay]);

        let mut rig = Rig::library(two_groups());
        rig.app.ui.library_search = "no such thing".into();
        rig.settle();
        tab_to(&mut rig, "Clear search");
        rig.press(Key::Enter);
        assert_eq!(rig.app.ui.library_search, "");
    }

    #[test]
    fn empty_tree_takes_no_key_and_opens_no_menu() {
        let mut rig = empty_with_folder("hint-tree-keys");
        assert!(rig.app.ui.library_focus);
        for key in [Key::ArrowDown, Key::ArrowUp, Key::ArrowRight, Key::Enter] {
            rig.press(key);
        }
        let found = rig.shift_f10();
        assert!(!tree_menu(&found), "{found:?}");
        assert!(has(&found, NO_TRACKS), "{found:?}");
        assert!(rig.added().is_empty());
        assert!(rig.app.scan_progress.is_none(), "Enter pressed no button");
    }

    #[test]
    fn rescan_tooltip_names_the_folders_or_says_there_are_none() {
        let dir = crate::config::test_dir("hint-tooltip");
        for (roots, tip) in [
            (Vec::new(), "No music folders yet".to_owned()),
            (vec![dir.clone()], dir.display().to_string()),
        ] {
            let mut rig = Rig::library(two_groups());
            rig.app.update_cfg(|c| c.library_roots = roots);
            let at = rect_of(&rig.settle(), "Rescan").center();
            rig.frame(vec![Event::PointerMoved(at)]);
            rig.time += 2.0;
            let found = rig.settle();
            assert!(has(&found, &tip), "{tip}: {found:?}");
        }
    }

    /// Wide enough for the library beside the player.
    const WIDE: Vec2 = vec2(1000.0, 706.0);
    /// The library takes the playlist's place.
    const NARROW: Vec2 = vec2(400.0, 706.0);

    fn resized(rig: &mut Rig, size: Vec2) -> Texts {
        rig.size = size;
        rig.settle()
    }

    /// Three playlist rows, the second under the cursor, beside a library of two albums.
    fn both_panels(size: Vec2) -> Rig {
        let mut rig = Rig::library(two_groups());
        rig.app.playlists[0].tracks = tracks(3);
        rig.cursor(1);
        rig.app.ui.library_focus = false;
        rig.app.ui.playlist_focus = true;
        resized(&mut rig, size);
        rig
    }

    fn tree_at(rig: &mut Rig) -> Vec<usize> {
        let cache = &rig.app.ui.library_cache;
        cache.sel.tracks(cache)
    }

    #[test]
    fn search_typing_goes_on_across_the_two_places() {
        let mut rig = both_panels(WIDE);
        rig.keys(&[(Modifiers::CTRL, Key::F)]);
        rig.settle();
        let shuffle = rig.app.cfg.shuffle;
        for (n, size) in [NARROW, WIDE, NARROW].into_iter().enumerate() {
            rig.size = size;
            for k in 0..3 {
                rig.frame(vec![
                    Event::ModifiersChanged(Modifiers::NONE),
                    key(Modifiers::NONE, Key::S, true),
                    Event::Text("s".into()),
                    key(Modifiers::NONE, Key::S, false),
                ]);
                assert_eq!(rig.app.ui.library_search, "s".repeat(3 * n + k + 1));
                assert_eq!(rig.actions, [], "no shortcut fires");
            }
        }
        assert_eq!(rig.app.cfg.shuffle, shuffle);
    }

    #[test]
    fn removal_while_the_library_is_in_place_runs_no_effect() {
        for narrowed in [false, true] {
            let mut rig = both_panels(WIDE);
            if narrowed {
                resized(&mut rig, NARROW);
            }
            rig.app.dispatch(&rig.ctx.clone(), Action::RemoveSelected);
            rig.frame(Vec::new());
            rig.size = WIDE;
            rig.frame(Vec::new());
            assert_eq!(rig.len(), 2);
            assert_eq!(rig.app.ui.row_motion.fade.is_none(), narrowed);
        }
    }

    #[test]
    fn unseen_playlist_takes_no_row_key() {
        let mut rig = both_panels(WIDE);
        resized(&mut rig, NARROW);
        let volume = rig.app.cfg.volume;
        rig.press(Key::ArrowDown);
        assert!(rig.app.cfg.volume < volume, "Down is the volume's");
        rig.press(Key::Delete);
        assert_eq!(rig.len(), 3);
        assert_eq!(rig.cursor_row(), Some(1));
        assert!(rig.app.ui.playlist_focus, "kept for the wide window");
        resized(&mut rig, WIDE);
        rig.press(Key::ArrowDown);
        assert_eq!(rig.cursor_row(), Some(2));
    }

    #[test]
    fn click_on_the_library_in_place_gives_it_the_keys() {
        let mut rig = both_panels(NARROW);
        assert_eq!(rig.shift_f10().iter().find(|(t, _)| t == "Play"), None);
        assert!(!tree_menu(&rig.settle()), "not focused");

        let at = rect_of(&rig.settle(), "4 tracks").center();
        assert!(at.y > crate::ui::MAIN_H + crate::ui::EQ_H);
        rig.button(at, PointerButton::Primary);
        assert!(rig.app.ui.library_focus);
        assert!(!rig.app.ui.playlist_focus);
        let accent = rig.app.theme.accent;
        let bordered = rig.shapes.iter().any(|c| {
            matches!(&c.shape, egui::Shape::Rect(r) if r.stroke.color == accent
                && r.rect.width() > 390.0 && r.rect.top() >= 405.0)
        });
        assert!(bordered, "no accent border around the library");

        rig.press(Key::ArrowDown);
        assert!(!tree_at(&mut rig).is_empty());
        assert_eq!(rig.cursor_row(), Some(1));
        assert!(tree_menu(&rig.shift_f10()));
    }

    #[test]
    fn playlist_menu_closes_when_the_window_narrows() {
        let mut rig = both_panels(WIDE);
        assert_eq!(menu_row(&rig.shift_f10()), Some(1));
        rig.size = NARROW;
        rig.frame(Vec::new());
        let found = rig.frame(Vec::new());
        assert_eq!(menu_row(&found), None);
        assert!(!rig.app.ui.key_menu.keys(&rig.ctx.clone()));
    }

    #[test]
    fn row_drag_across_the_narrowing_moves_nothing() {
        for narrowed in [false, true] {
            let mut rig = both_panels(WIDE);
            let found = rig.settle();
            let from = rect_of(&found, "t00").center();
            let row = rect_of(&found, "t01").center().y - from.y;
            let to = pos2(from.x, from.y + 2.0 * row);
            let button = |pos, pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            let before = rig.paths();
            rig.frame(vec![Event::PointerMoved(from)]);
            rig.frame(vec![button(from, true)]);
            rig.frame(vec![Event::PointerMoved(to)]);
            if narrowed {
                resized(&mut rig, NARROW);
            }
            rig.frame(vec![button(to, false)]);
            rig.settle();
            resized(&mut rig, WIDE);
            assert_eq!(rig.paths() == before, narrowed);

            let kept = rig.paths();
            rig.frame(vec![Event::PointerMoved(from)]);
            rig.frame(vec![button(from, true)]);
            rig.frame(vec![button(from, false)]);
            rig.settle();
            assert_eq!(rig.paths(), kept, "a press and release moved a row");

            rig.frame(vec![button(from, true)]);
            rig.frame(vec![Event::PointerMoved(to)]);
            rig.frame(vec![button(to, false)]);
            rig.settle();
            assert_ne!(rig.paths(), kept, "a fresh drag moved nothing");
        }
    }

    #[test]
    fn tree_keeps_keys_and_cursor_across_the_two_places() {
        let mut rig = both_panels(NARROW);
        rig.app.ui.playlist_focus = false;
        rig.app.ui.library_focus = true;
        rig.press(Key::ArrowDown);
        rig.press(Key::ArrowDown);
        let at = tree_at(&mut rig);
        assert!(!at.is_empty());
        for size in [WIDE, NARROW] {
            resized(&mut rig, size);
            assert!(rig.app.ui.library_focus);
            assert_eq!(tree_at(&mut rig), at);
        }
        rig.press(Key::ArrowUp);
        assert_ne!(tree_at(&mut rig), at);
        assert_eq!(rig.cursor_row(), Some(1));
    }

    #[test]
    fn jump_in_place_plays_and_the_list_shows_the_row_later() {
        let mut rig = both_panels(NARROW);
        rig.app.playlists[0].tracks = tracks(60);
        rig.app.open_jump();
        rig.settle();
        rig.keys(&[(Modifiers::CTRL, Key::End)]);
        rig.press(Key::Enter);
        assert!(rig.app.ui.modals.jump.is_none());
        assert_eq!(rig.app.playlists[0].current, Some(59));
        let found = resized(&mut rig, WIDE);
        assert!(has(&found, "t59"), "{found:?}");
    }
}
