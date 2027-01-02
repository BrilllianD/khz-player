use super::*;

/// Shown after a scale change, and in Settings while it holds.
pub(crate) const TOO_SMALL: &str =
    "The window is too small to show everything at this scale. Ctrl+0 returns to 1.";

const SAVE_DEBOUNCE: Duration = Duration::from_secs(1);
/// Save anyway after this long of continuous changes (a long slider drag).
const SAVE_CAP: Duration = Duration::from_secs(10);

impl App {
    /// Applies a config change and marks it dirty, so the debounced save writes it.
    pub fn update_cfg(&mut self, f: impl FnOnce(&mut Config)) {
        f(&mut self.cfg);
        self.mark_cfg();
    }

    pub(super) fn save_now(&mut self) {
        let (saved, error) = save_lists(
            self.db.as_mut(),
            self.playlists_writable,
            &mut self.playlists,
        );
        if let Some(m) = failure_toast(&mut self.save_failed, error, saved) {
            self.toast(m);
        }
        // Remember the list that is playing, so the next start resumes it.
        // A pick stopped while it opened has `now_track` only, and is still the one to resume.
        let (list, playing) = resume_source(
            self.now.is_some() || self.now_track.is_some(),
            self.state,
            self.playing_list,
            self.active,
        );
        if self.now.is_some() {
            self.unrestored = None;
        }
        if let Some(s) = session_keys(
            self.db.is_some() && self.playlists_writable,
            self.playlists.get(list),
            self.now.as_ref().map(|n| n.path.as_path()),
            playing.then(|| self.position().as_millis() as u64),
        ) {
            let kept = self.unrestored.as_ref().and_then(|(path, ms)| {
                let pl = self.playlists.get(list)?;
                let i = pl.current?;
                (pl.tracks.get(i)?.path == *path).then_some(*ms)
            });
            self.cfg.last_playlist = s.playlist;
            self.cfg.last_track_index = s.track_index;
            self.cfg.last_position_ms = s.position_ms.or(kept);
        }
        let r = self
            .cfg
            .save()
            .err()
            .map(|e| format!("Could not save settings: {e}"));
        let ok = r.is_none();
        if let Some(m) = failure_toast(&mut self.cfg_save_failed, r, ok) {
            self.toast(m);
        }
        self.cfg_changed = None;
        self.cfg_first_change = None;
    }

    /// A change waits for the debounced save.
    #[cfg(test)]
    pub(crate) fn cfg_unsaved(&self) -> bool {
        self.cfg_changed.is_some()
    }

    /// Applies the configured zoom to the window, then saves a size the user chose. The only
    /// place a zoom change is applied; sizes are sent in points.
    pub(crate) fn sync_zoom(&mut self, ctx: &egui::Context, now: Instant) {
        let have = ctx.zoom_factor();
        // egui-winit computed monitor_size with the zoom of the previous frame.
        if have == self.last_zoom {
            self.monitor = ctx
                .input(|i| i.viewport().monitor_size)
                .filter(|m| m.x > 0.0 && m.y > 0.0)
                .map(|m| m * have);
        }
        self.last_zoom = have;

        let want = zoom(&self.cfg);
        if have != want {
            ctx.set_zoom_factor(want);
            self.zoom_pending = true;
            self.held = [None; 2];
            self.narrow_w = None;
        } else if self.zoom_pending {
            self.zoom_pending = false;
            self.zoom_changed = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(self.min_size()));
            self.request_size(ctx);
            self.zoom_settle = Some(now + ZOOM_SETTLE);
            self.settle_pins = true;
        }
        self.remember_window(ctx, now);
    }

    fn remember_window(&mut self, ctx: &egui::Context, now: Instant) {
        self.start_hold = self.start_hold.filter(|end| now < *end);
        if self.zoom_pending {
            return;
        }
        let content = ctx.content_rect().size();
        if let Some(deadline) = self.zoom_settle {
            if zoom_settled(content, self.target_size(), now, deadline) {
                self.zoom_settle = None;
                // Tiled, clamped or rounded to whole pixels: not the user's choice.
                self.held = [Some(content.x), Some(content.y)];
                // The monitor may have been unknown when the minimum was set.
                ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(self.min_size()));
                if std::mem::take(&mut self.zoom_changed) && self.window_too_small(ctx) {
                    self.notice(TOO_SMALL);
                }
            }
            return;
        }
        for (held, size) in self.held.iter_mut().zip([content.x, content.y]) {
            // A tile may come after the requested size was met. `None` is an edge just dragged.
            if self.start_hold.is_some() && held.is_some() {
                *held = Some(size);
            }
            if held.is_some_and(|h| (size - h).abs() > 2.0) {
                *held = None;
            }
        }
        let h = content.y.round();
        // Tiled or squeezed heights would reopen a floating window with no room
        // for the playlist; window_size() clamps too, this keeps config sane.
        if self.held[1].is_none()
            && self.cfg.show_playlist
            && self.cfg.window.h != Some(h)
            && h >= ui::MAIN_H + ui::playlist_panel::min_height(self.cfg.playlist_text_size)
        {
            self.cfg.window.h = Some(h);
            self.mark_cfg();
        }
        let total = content.x.round();
        let window = &self.cfg.window;
        let (w, shown) = if self.cfg.show_library {
            let chosen = ui::library_w(&self.cfg);
            let shown = chosen.min((total - ui::MAIN_W).max(ui::LIBRARY_MIN_W));
            (total - shown, (shown < chosen).then_some(shown))
        } else {
            // Only another width makes the library's own one stale.
            (
                total,
                window.library_shown.filter(|_| window.w == Some(total)),
            )
        };
        // `w` is under `MAIN_W` wherever the library stands in the playlist's place, so nothing
        // is saved there.
        if self.held[0].is_none()
            && w >= ui::MAIN_W
            && (window.w != Some(w) || window.library_shown != shown)
        {
            self.cfg.window.w = Some(w);
            self.cfg.window.library_shown = shown;
            self.mark_cfg();
        }
        // A drag has saved its own frame; the size of a tile after it is held again.
        if self.start_hold.is_some() {
            self.held = [Some(content.x), Some(content.y)];
        }
    }

    /// True while the window width is one it took by itself, not one the user chose.
    #[cfg(test)]
    pub(crate) fn width_held(&self) -> bool {
        self.held[0].is_some()
    }

    /// The user chose the layout across the width: it is saved again.
    pub(crate) fn release_held_width(&mut self) {
        self.held[0] = None;
    }

    /// True at a zoom above 1 when the content is too small for the shown panels.
    pub(crate) fn window_too_small(&self, ctx: &egui::Context) -> bool {
        // The same 2 points of tolerance as `zoom_settled`.
        let room = ctx.content_rect().size() + egui::Vec2::splat(2.0);
        let mut need = needed_size(&self.cfg);
        // In the playlist's place the library needs no width beside the player.
        if !self.cfg.show_playlist && self.library_in_place(ctx) {
            need.x = ui::MAIN_W;
        }
        zoom(&self.cfg) > 1.0 && (room.x < need.x || room.y < need.y)
    }

    /// True while a zoom change is applied or the window is still taking a requested size.
    pub fn window_settling(&self) -> bool {
        self.zoom_pending || self.zoom_settle.is_some()
    }

    /// True while a zoom change is applied, or while the window settles after a start or a zoom
    /// change. A wait that a panel switch began does not count.
    pub(crate) fn zoom_settling(&self) -> bool {
        self.zoom_pending || (self.settle_pins && self.zoom_settle.is_some())
    }
}

/// After a zoom change or a resize request the window may still be mid-resize: settled once its
/// content size is within 2 px of the wanted size on both axes, or at `deadline`.
pub(super) fn zoom_settled(
    content: egui::Vec2,
    wanted: egui::Vec2,
    now: Instant,
    deadline: Instant,
) -> bool {
    now >= deadline || ((content.x - wanted.x).abs() <= 2.0 && (content.y - wanted.y).abs() <= 2.0)
}

/// Debounce: save once changes stop for `SAVE_DEBOUNCE`, or after
/// `SAVE_CAP` of continuous changes.
pub(super) fn should_save(first: Option<Instant>, last: Option<Instant>, now: Instant) -> bool {
    match (first, last) {
        (Some(first), Some(last)) => {
            now.duration_since(last) >= SAVE_DEBOUNCE || now.duration_since(first) >= SAVE_CAP
        }
        _ => false,
    }
}

#[derive(Debug, PartialEq)]
pub(super) struct SessionKeys {
    pub playlist: Option<String>,
    pub track_index: Option<usize>,
    pub position_ms: Option<u64>,
}

/// G3.3. None: leave the config's session keys alone (no database).
/// `position_ms` is Some only while a track is loaded and not stopped, and
/// only when the list's current row is that track.
pub(super) fn session_keys(
    db_open: bool,
    list: Option<&Playlist>,
    now: Option<&Path>,
    position_ms: Option<u64>,
) -> Option<SessionKeys> {
    if !db_open {
        return None;
    }
    let track_index = list.and_then(|p| p.current);
    let same = match (list, track_index, now) {
        (Some(p), Some(i), Some(now)) => p.tracks.get(i).is_some_and(|t| t.path == now),
        _ => false,
    };
    Some(SessionKeys {
        playlist: list.map(|p| p.name.clone()),
        track_index,
        position_ms: position_ms.filter(|_| same),
    })
}

/// Start-up restore: (active list, its `current`). An unknown list name gives
/// list 0 with no `current`.
pub(super) fn restore_point(
    playlists: &[Playlist],
    name: Option<&str>,
    index: Option<usize>,
) -> (usize, Option<usize>) {
    let found = name.and_then(|n| playlists.iter().position(|p| p.name == n));
    let current = found.and_then(|a| index.filter(|&i| i < playlists[a].len()));
    (found.unwrap_or(0), current)
}

/// Saves dirty lists when a database is open and playlists are writable.
/// Returns (any saved, last error text); calls nothing otherwise.
pub(super) fn save_lists(
    db: Option<&mut Connection>,
    writable: bool,
    playlists: &mut [Playlist],
) -> (bool, Option<String>) {
    match db {
        Some(db) if writable => save_dirty(playlists, |p, i| db::save_playlist(db, p, i)),
        _ => (false, None),
    }
}

/// Saves dirty lists; `dirty` is cleared only on Ok. Returns (any saved, last error text).
///
/// Names are unique in the database, so a list can fail only because the row of a list saved
/// after it still holds its new name. The failed lists are tried again while a pass saves any,
/// and only the error of the last pass is returned.
pub(super) fn save_dirty<E: std::fmt::Display>(
    playlists: &mut [Playlist],
    mut save: impl FnMut(&mut Playlist, usize) -> Result<(), E>,
) -> (bool, Option<String>) {
    let mut saved = false;
    loop {
        let mut progress = false;
        let mut error = None;
        for (i, p) in playlists.iter_mut().enumerate() {
            if !p.dirty {
                continue;
            }
            match save(p, i) {
                Ok(()) => {
                    p.dirty = false;
                    progress = true;
                }
                Err(e) => error = Some(format!("Could not save playlist {}: {e}", p.name)),
            }
        }
        saved |= progress;
        if error.is_none() || !progress {
            return (saved, error);
        }
    }
}

/// The message to toast once per failure streak, or None (success, nothing to
/// report, or already reported: then it is logged). Updates `failed`.
pub(super) fn failure_toast(
    failed: &mut bool,
    error: Option<String>,
    succeeded: bool,
) -> Option<String> {
    match error {
        Some(msg) if !*failed => {
            *failed = true;
            Some(msg)
        }
        Some(msg) => {
            tracing::warn!("{msg}");
            None
        }
        None => {
            if succeeded {
                *failed = false;
            }
            None
        }
    }
}

/// The list to remember for the next start, and whether a position is saved.
fn resume_source(
    loaded: bool,
    state: PlayerState,
    playing_list: usize,
    active: usize,
) -> (usize, bool) {
    let list = if loaded { playing_list } else { active };
    (list, loaded && state != PlayerState::Stopped)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{BANDS, Config, test_dir};
    use crate::eq_presets::{Preset, load_user_from, save_user_to};
    use crate::m3u;

    /// Direct writes to `app.cfg` in `src`, each as a short excerpt.
    fn cfg_writes(src: &str) -> Vec<String> {
        const IN_PLACE: [&str; 28] = [
            "remove",
            "push",
            "insert",
            "clear",
            "retain",
            "truncate",
            "extend",
            "extend_from_slice",
            "sort",
            "sort_unstable",
            "sort_by",
            "dedup",
            "pop",
            "drain",
            "append",
            "swap_remove",
            "get_or_insert",
            "get_or_insert_with",
            "take",
            "replace",
            "iter_mut",
            "as_mut",
            "get_mut",
            "first_mut",
            "last_mut",
            "reverse",
            "fill",
            "resize",
        ];
        fn skip_ws(s: &str, mut i: usize) -> usize {
            while let Some(c) = s[i..].chars().next() {
                if !c.is_whitespace() {
                    break;
                }
                i += c.len_utf8();
            }
            i
        }
        /// End of the balanced `[...]` group starting at `i` (which holds `[`).
        fn skip_brackets(s: &str, mut i: usize) -> usize {
            let mut depth = 0;
            while let Some(c) = s[i..].chars().next() {
                i += c.len_utf8();
                match c {
                    '[' => depth += 1,
                    ']' => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
            }
            i
        }
        let mut hits = Vec::new();
        for (at, _) in src.match_indices("app") {
            // `app\n    .cfg`: rustfmt may split the chain before `.cfg`.
            let cfg = skip_ws(src, at + "app".len());
            if !src[cfg..].starts_with(".cfg") {
                continue;
            }
            let after = cfg + ".cfg".len();
            if src[after..]
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                continue;
            }
            let borrowed = at.checked_sub(5).and_then(|start| src.get(start..at)) == Some("&mut ");
            // The path: `.ident` parts and `[expr]` groups, with whitespace (newlines too) between.
            let rest = &src[after..];
            let mut end = 0;
            let mut last = "";
            loop {
                let dot = skip_ws(rest, end);
                if rest[dot..].starts_with('.') {
                    let start = dot + 1;
                    let len = rest[start..]
                        .bytes()
                        .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
                        .count();
                    last = &rest[start..start + len];
                    end = start + len;
                } else if rest[dot..].starts_with('[') {
                    end = skip_brackets(rest, dot);
                } else {
                    end = dot;
                    break;
                }
            }
            let tail = &rest[end..];
            let write = if borrowed {
                true
            } else if tail.starts_with("==") || tail.starts_with("=>") {
                false
            } else if tail.starts_with('=')
                || ["+=", "-=", "*=", "/=", "|=", "&=", "^=", "%="]
                    .iter()
                    .any(|op| tail.starts_with(op))
            {
                true
            } else {
                tail.starts_with('(') && IN_PLACE.contains(&last)
            };
            if write {
                let op_len = if borrowed || tail.starts_with("==") || tail.starts_with("=>") {
                    0
                } else if tail.starts_with('=') || tail.starts_with('(') {
                    1
                } else {
                    2
                };
                let stop = (after + end + op_len).min(src.len());
                hits.push(src[at..stop].to_string());
            }
        }
        hits
    }

    #[test]
    fn cfg_writes_detects_direct_writes() {
        for src in [
            "app.cfg.gapless = v;",
            "row_check(ui, \"x\", &mut app.cfg.gapless)",
            "app.cfg.sleep_minutes += 1;",
            "app.cfg.library_roots.remove(i);",
            "app.cfg\n    .window\n    .library_w = Some(w);",
            "app\n    .cfg\n    .gapless = v;",
            "row_check(ui, \"x\", &mut app\n    .cfg\n    .gapless)",
            "app.cfg.eq.bands[i] = v;",
            "app.cfg.eq.bands[i] += 1.0;",
            "app.cfg.library_roots.iter_mut()",
        ] {
            assert_eq!(cfg_writes(src).len(), 1, "{src:?}");
        }
        for src in [
            "if app.cfg.x == y {}",
            "app.cfg.x != y",
            "app.cfg.x <= y",
            "window_size(&app.cfg)",
            "app.cfg.window.library_w.unwrap_or(LIBRARY_W)",
            "app.cfg\n    .library_roots\n    .iter()",
            "app.update_cfg(|c| c.gapless = v);",
        ] {
            assert!(cfg_writes(src).is_empty(), "{src:?}: {:?}", cfg_writes(src));
        }
    }

    #[test]
    fn ui_never_writes_cfg_directly() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/src/ui");
        let mut files = 0;
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if !path.extension().is_some_and(|e| e == "rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            let hits = cfg_writes(&text);
            assert!(hits.is_empty(), "{}: {hits:?}", path.display());
            files += 1;
        }
        assert!(files >= 10, "read only {files} UI files");
    }

    #[test]
    fn update_cfg_marks_dirty() {
        let mut cfg = Config::default();
        cfg.video.enabled = false;
        let (mut app, _ports) = crate::app::App::for_test(cfg, None);
        assert!(app.cfg_changed.is_none());
        assert!(app.cfg_first_change.is_none());
        app.update_cfg(|c| c.volume = 0.3);
        assert_eq!(app.cfg.volume, 0.3);
        assert!(app.cfg_changed.is_some());
        assert!(app.cfg_first_change.is_some());
    }

    #[test]
    pub(super) fn debounce_waits_and_caps() {
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        assert!(!should_save(None, None, ms(5000)));
        // Waits for a quiet second after the last change.
        assert!(!should_save(Some(t0), Some(ms(900)), ms(1500)));
        assert!(should_save(Some(t0), Some(ms(900)), ms(1900)));
        // Changes every 500 ms never go quiet, but the cap saves at 10 s.
        assert!(!should_save(Some(t0), Some(ms(9500)), ms(9900)));
        assert!(should_save(Some(t0), Some(ms(9500)), ms(10_000)));
    }

    /// The window as eframe and a compositor treat it: sizes in physical pixels.
    struct FakeWindow {
        px: egui::Vec2,
        min: egui::Vec2,
        monitor: Option<egui::Vec2>,
        tiled: bool,
    }

    impl FakeWindow {
        /// One frame; every text it painted, with the rect of its glyphs.
        fn frame(
            &mut self,
            app: &mut App,
            ctx: &egui::Context,
            now: Instant,
            events: Vec<egui::Event>,
        ) -> Vec<(String, egui::Rect)> {
            let zoom = ctx.zoom_factor();
            let mut input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, self.px / zoom)),
                events,
                ..Default::default()
            };
            input
                .viewports
                .entry(egui::ViewportId::ROOT)
                .or_default()
                .monitor_size = self.monitor.map(|m| m / zoom);
            let out = ctx.run_ui(input, |ui| {
                // Keys before the zoom, as `App::logic` orders them.
                for a in app.frame_keys(ui.ctx()) {
                    app.dispatch(ui.ctx(), a);
                }
                app.sync_zoom(ui.ctx(), now);
                crate::ui::show(app, ui);
            });
            let zoom = ctx.zoom_factor();
            for cmd in &out.viewport_output[&egui::ViewportId::ROOT].commands {
                match cmd {
                    egui::ViewportCommand::MinInnerSize(s) => self.min = (*s * zoom).round(),
                    egui::ViewportCommand::InnerSize(s) if !self.tiled => {
                        self.px = (*s * zoom).round();
                    }
                    _ => {}
                }
            }
            let painted = crate::ui::painted_texts(&out);
            out.drop_without_applying_deltas();
            painted
        }

        /// Enough frames for a zoom change to reach the window, all at `now`.
        fn run(&mut self, app: &mut App, ctx: &egui::Context, now: Instant) {
            for _ in 0..4 {
                self.frame(app, ctx, now, Vec::new());
            }
        }

        /// A start as `App::new` and eframe make it: the window first, the zoom after.
        fn start(
            app: &mut App,
            monitor: Option<egui::Vec2>,
            tile: Option<egui::Vec2>,
        ) -> (FakeWindow, egui::Context) {
            let (size, min) = crate::app::initial_viewport(&app.cfg);
            let size = monitor.map_or(size, |m| size.min(m)).round();
            let ctx = egui::Context::default();
            app.theme.apply(&ctx);
            crate::app::init_zoom(&ctx, &app.cfg);
            let window = FakeWindow {
                px: tile.unwrap_or(size),
                min,
                monitor,
                tiled: tile.is_some(),
            };
            (window, ctx)
        }
    }

    fn saved_size(app: &App) -> (Option<f32>, Option<f32>) {
        (app.cfg.window.w, app.cfg.window.h)
    }

    /// Longer than any settle wait.
    const LATER: Duration = Duration::from_secs(3);

    #[test]
    fn zoom_change_keeps_saved_size() {
        let screen = Some(egui::vec2(1920.0, 1080.0));
        let windows = [
            ("floating, no monitor", None, None),
            ("floating", screen, None),
            ("tiled", screen, Some(egui::vec2(950.0, 1040.0))),
        ];
        for (name, monitor, tile) in windows {
            for start_double in [false, true] {
                let state = format!("{name}, double size at start: {start_double}");
                let mut cfg = Config {
                    double_size: start_double,
                    show_library: false,
                    ..Default::default()
                };
                cfg.window.w = Some(611.0);
                cfg.window.h = Some(734.0);
                let original = (cfg.window.w, cfg.window.h);
                let (mut app, _ports) = App::for_test(cfg, None);
                let (mut window, ctx) = FakeWindow::start(&mut app, monitor, tile);
                let mut now = Instant::now();
                let stage = |app: &mut App, window: &mut FakeWindow, now: &mut Instant, what| {
                    window.run(app, &ctx, *now);
                    assert_eq!(saved_size(app), original, "{state}: {what}, settling");
                    *now += LATER;
                    window.run(app, &ctx, *now);
                    assert!(!app.window_settling(), "{state}: {what}");
                    assert_eq!(saved_size(app), original, "{state}: {what}, settled");
                };
                stage(&mut app, &mut window, &mut now, "start");
                app.cfg.double_size = !start_double;
                stage(&mut app, &mut window, &mut now, "change");
                app.cfg.double_size = start_double;
                stage(&mut app, &mut window, &mut now, "change back");
                // A second change while the first still settles: two frames apply the first.
                app.cfg.double_size = !start_double;
                window.frame(&mut app, &ctx, now, Vec::new());
                window.frame(&mut app, &ctx, now, Vec::new());
                assert!(app.window_settling(), "{state}");
                app.cfg.double_size = start_double;
                stage(
                    &mut app,
                    &mut window,
                    &mut now,
                    "second change while settling",
                );
                // The user resizes at zoom 1, where the window is wide enough for its width.
                app.cfg.double_size = false;
                stage(&mut app, &mut window, &mut now, "double size off");

                window.px += egui::vec2(100.0, 100.0);
                window.run(&mut app, &ctx, now + LATER * 10);
                assert_eq!(
                    saved_size(&app),
                    (Some(window.px.x), Some(window.px.y)),
                    "{state}"
                );
            }
        }
    }

    #[test]
    fn panel_toggle_keeps_saved_size() {
        let screen = Some(egui::vec2(1920.0, 1080.0));
        let windows = [
            ("floating", None),
            ("tiled", Some(egui::vec2(950.0, 1040.0))),
        ];
        let panels = [
            ("playlist", egui::Key::E),
            ("equalizer", egui::Key::G),
            ("library", egui::Key::L),
        ];
        for (name, tile) in windows {
            for (panel, key) in panels {
                let state = format!("{name}, {panel}");
                let mut cfg = config_with_saved_window();
                cfg.show_library = false;
                let (mut app, _ports) = App::for_test(cfg, None);
                let original = saved_window(&app);
                let (mut window, ctx) = FakeWindow::start(&mut app, screen, tile);
                let start_px = window.px;
                // Settles on the real clock: a toggle's wait does not start from a test's `now`.
                let stage = |app: &mut App, window: &mut FakeWindow, events, what| {
                    let now = Instant::now();
                    window.frame(app, &ctx, now, events);
                    window.run(app, &ctx, now);
                    window.run(app, &ctx, now + LATER);
                    assert!(!app.window_settling(), "{state}: {what}");
                    assert_eq!(saved_window(app), original, "{state}: {what}");
                };
                let toggle = || {
                    let mut release = key_press(key, egui::Modifiers::ALT);
                    if let egui::Event::Key { pressed, .. } = &mut release {
                        *pressed = false;
                    }
                    vec![
                        egui::Event::ModifiersChanged(egui::Modifiers::ALT),
                        key_press(key, egui::Modifiers::ALT),
                        release,
                        egui::Event::ModifiersChanged(egui::Modifiers::NONE),
                    ]
                };
                let shown =
                    |app: &App| (app.cfg.show_eq, app.cfg.show_playlist, app.cfg.show_library);
                let at_start = shown(&app);
                stage(&mut app, &mut window, Vec::new(), "start");
                app.cfg.double_size = true;
                stage(&mut app, &mut window, Vec::new(), "double size");
                stage(&mut app, &mut window, toggle(), "toggle");
                assert_ne!(shown(&app), at_start, "{state}");
                stage(&mut app, &mut window, toggle(), "toggle back");
                assert_eq!(shown(&app), at_start, "{state}");
                app.cfg.double_size = false;
                stage(&mut app, &mut window, Vec::new(), "double size off");
                if tile.is_some() {
                    continue;
                }
                stage(&mut app, &mut window, toggle(), "toggle at scale 1");
                stage(&mut app, &mut window, toggle(), "toggle back at scale 1");
                assert_eq!(window.px, start_px, "{state}");
                window.px += egui::vec2(100.0, 100.0);
                window.run(&mut app, &ctx, Instant::now() + LATER);
                assert_eq!(
                    saved_size(&app),
                    (Some(window.px.x), Some(window.px.y)),
                    "{state}: user resize"
                );
            }
        }
    }

    #[test]
    fn text_size_keeps_saved_height() {
        let screen = Some(egui::vec2(1920.0, 1080.0));
        let above = crate::ui::MAIN_H + crate::ui::EQ_H;
        let low = |size| {
            let mut cfg = Config {
                show_library: false,
                playlist_text_size: size,
                ..Default::default()
            };
            cfg.window.h = Some(above + 200.0);
            cfg
        };
        // Settles on the real clock, as a resize request does.
        let settle = |app: &mut App, window: &mut FakeWindow, ctx: &egui::Context| {
            let now = Instant::now();
            window.run(app, ctx, now);
            window.run(app, ctx, now + LATER);
            assert!(!app.window_settling());
        };

        let (mut app, _ports) = App::for_test(low(12.0), None);
        let (mut window, ctx) = FakeWindow::start(&mut app, screen, None);
        settle(&mut app, &mut window, &ctx);
        for (size, playlist) in [(24.0, 312.0), (12.0, 200.0)] {
            app.set_playlist_text_size(&ctx, size);
            settle(&mut app, &mut window, &ctx);
            assert_eq!(window.px.y, above + playlist, "size {size}");
            assert_eq!(app.cfg.window.h, Some(above + 200.0), "size {size}");
        }

        // The default height and a hidden playlist have room already: no resize.
        for show_playlist in [true, false] {
            let mut cfg = low(12.0);
            cfg.show_playlist = show_playlist;
            if show_playlist {
                cfg.window.h = None;
            }
            let (mut app, _ports) = App::for_test(cfg, None);
            let (mut window, ctx) = FakeWindow::start(&mut app, screen, None);
            settle(&mut app, &mut window, &ctx);
            let before = (window.px, app.cfg.window.h);
            app.set_playlist_text_size(&ctx, 24.0);
            assert!(!app.window_settling(), "shown: {show_playlist}");
            settle(&mut app, &mut window, &ctx);
            assert_eq!((window.px, app.cfg.window.h), before);
        }

        // A restart at the large size, then a resize by the user.
        let (mut app, _ports) = App::for_test(low(24.0), None);
        let (mut window, ctx) = FakeWindow::start(&mut app, screen, None);
        settle(&mut app, &mut window, &ctx);
        assert_eq!(window.px.y, above + 312.0);
        assert_eq!(app.cfg.window.h, Some(above + 200.0));
        window.px.y += 50.0;
        window.run(&mut app, &ctx, Instant::now() + LATER);
        assert_eq!(app.cfg.window.h, Some(above + 362.0));
    }

    #[test]
    fn requests_fit_the_monitor() {
        let screen = egui::vec2(1000.0, 900.0);
        for monitor in [Some(screen), None] {
            let cfg = Config {
                show_library: false,
                ..Default::default()
            };
            let wanted = crate::app::window_size(&cfg);
            let (mut app, _ports) = App::for_test(cfg, None);
            let (mut window, ctx) = FakeWindow::start(&mut app, monitor, None);
            let mut now = Instant::now();
            window.run(&mut app, &ctx, now);
            now += LATER;
            window.run(&mut app, &ctx, now);
            app.cfg.double_size = true;
            window.run(&mut app, &ctx, now);
            now += LATER;
            window.run(&mut app, &ctx, now);
            if monitor.is_some() {
                for size in [window.px, window.min] {
                    assert!(size.x <= screen.x && size.y <= screen.y, "{size:?}");
                }
            } else {
                assert_eq!(window.px, wanted * 2.0);
            }
        }
    }

    /// The saved sizes: main width, height and library width.
    fn saved_window(app: &App) -> (Option<f32>, Option<f32>, Option<f32>) {
        let w = &app.cfg.window;
        (w.w, w.h, w.library_w)
    }

    fn config_with_saved_window() -> Config {
        let mut cfg = Config {
            show_library: true,
            ..Default::default()
        };
        cfg.window.w = Some(611.0);
        cfg.window.h = Some(734.0);
        cfg.window.library_w = Some(600.0);
        cfg
    }

    #[test]
    fn scale_restart_scale_back_keeps_size() {
        let file = test_dir("persist-scale-restart").join("config.toml");
        let small = Some(egui::vec2(1920.0, 1080.0));
        let large = Some(egui::vec2(2560.0, 1440.0));
        let windows = [
            ("floating, no monitor", None, None),
            ("floating 1920x1080", small, None),
            ("floating 2560x1440", large, None),
            ("tiled", small, Some(egui::vec2(950.0, 1040.0))),
        ];
        let original = saved_window(&App::for_test(config_with_saved_window(), None).0);
        let mut cases = Vec::new();
        for scale in [0.75, 0.85, 1.25, 2.0] {
            for double in [false, true] {
                for window in windows {
                    for early in [false, true] {
                        cases.push((scale, double, window, early));
                    }
                }
            }
        }
        for (scale, double, (name, monitor, tile), early) in cases {
            let state = format!("{name}, scale {scale}, double {double}, early restart {early}");
            let mut cfg = config_with_saved_window();
            cfg.double_size = double;
            let (mut app, mut _ports) = App::for_test(cfg, None);
            let (mut window, mut ctx) = FakeWindow::start(&mut app, monitor, tile);
            let start_px = window.px;
            let mut now = Instant::now();
            // Frames with the zoom applied, then, with `wait`, past the settle deadline.
            macro_rules! stage {
                ($what:literal, $wait:expr) => {
                    window.run(&mut app, &ctx, now);
                    assert_eq!(saved_window(&app), original, "{state}: {}", $what);
                    if $wait {
                        now += LATER;
                        window.run(&mut app, &ctx, now);
                        assert!(!app.window_settling(), "{state}: {}", $what);
                        assert_eq!(saved_window(&app), original, "{state}: {}", $what);
                    }
                };
            }
            macro_rules! restart {
                () => {
                    app.cfg.save_to(&file).unwrap();
                    let (cfg, error) = Config::load_from(&file);
                    assert_eq!(error, None, "{state}");
                    (app, _ports) = App::for_test(cfg, None);
                    (window, ctx) = FakeWindow::start(&mut app, monitor, tile);
                    now = Instant::now();
                };
            }
            stage!("start", true);
            app.cfg.ui_scale = scale;
            stage!("change", !early);
            restart!();
            stage!("restart at the scale", true);
            app.cfg.ui_scale = 1.0;
            stage!("change back", !early);
            // Checked on both sides of the restart: the start sizes the window anew, which would
            // hide a wrong size request.
            let fits =
                tile.is_none() && monitor.is_none_or(|m| start_px.x <= m.x && start_px.y <= m.y);
            if fits {
                assert_eq!(window.px, start_px, "{state}: change back");
            }
            restart!();
            stage!("restart after the change back", true);
            assert_eq!(ctx.zoom_factor(), zoom(&app.cfg), "{state}");
            if fits {
                assert_eq!(window.px, start_px, "{state}: at the end");
            }
            // The user resizes at zoom 1. A width is saved only from `MAIN_W` beside the library,
            // so the tile has to grow by more than 210 points.
            app.cfg.double_size = false;
            stage!("double size off", true);
            window.px += egui::vec2(300.0, 300.0);
            window.run(&mut app, &ctx, now + LATER);
            assert_eq!(
                saved_window(&app),
                (Some(window.px.x - 600.0), Some(window.px.y), Some(600.0)),
                "{state}: user resize"
            );
        }
    }

    #[test]
    fn ctrl_0_returns_from_zoom_4() {
        let ctrl_0 = || {
            vec![
                egui::Event::ModifiersChanged(egui::Modifiers::CTRL),
                key_press(egui::Key::Num0, egui::Modifiers::CTRL),
            ]
        };
        for screen in [egui::vec2(1920.0, 1080.0), egui::vec2(2560.0, 1440.0)] {
            for settings_open in [false, true] {
                let state = format!("{screen:?}, settings open: {settings_open}");
                let cfg = config_with_saved_window();
                let (mut app, _ports) = App::for_test(cfg, None);
                let original = saved_window(&app);
                let (mut window, ctx) = FakeWindow::start(&mut app, Some(screen), None);
                let original_px = window.px;
                let mut now = Instant::now();
                window.run(&mut app, &ctx, now);
                app.cfg.ui_scale = 2.0;
                app.cfg.double_size = true;
                window.run(&mut app, &ctx, now);
                now += LATER;
                window.run(&mut app, &ctx, now);
                assert_eq!(ctx.zoom_factor(), 4.0, "{state}");
                assert_ne!(window.px, original_px, "{state}");

                if settings_open {
                    app.ui.modals.settings_open = true;
                    window.run(&mut app, &ctx, now);
                    let esc = key_press(egui::Key::Escape, egui::Modifiers::NONE);
                    window.frame(&mut app, &ctx, now, vec![esc]);
                    window.run(&mut app, &ctx, now);
                    assert!(!app.ui.modals.settings_open, "{state}");
                }
                window.frame(&mut app, &ctx, now, ctrl_0());
                window.run(&mut app, &ctx, now);
                now += LATER;
                window.run(&mut app, &ctx, now);
                assert_eq!(ctx.zoom_factor(), 1.0, "{state}");
                assert_eq!(window.px, original_px.min(screen), "{state}");
                assert_eq!(saved_window(&app), original, "{state}");
            }
        }
    }

    fn key_press(key: egui::Key, modifiers: egui::Modifiers) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    /// The notices about a too small window after a change to `scale` has settled.
    fn too_small_notices(
        scale: f32,
        monitor: Option<egui::Vec2>,
        tile: Option<egui::Vec2>,
        start_at_scale: bool,
    ) -> usize {
        let cfg = Config {
            ui_scale: if start_at_scale { scale } else { 1.0 },
            ..Default::default()
        };
        let (mut app, _ports) = App::for_test(cfg, None);
        let (mut window, ctx) = FakeWindow::start(&mut app, monitor, tile);
        let mut now = Instant::now();
        window.run(&mut app, &ctx, now);
        now += LATER;
        window.run(&mut app, &ctx, now);
        app.cfg.ui_scale = scale;
        window.run(&mut app, &ctx, now);
        let early = app.ui.toasts.iter().any(|t| t.0 == TOO_SMALL);
        assert!(start_at_scale || !early, "before the window settled");
        for _ in 0..2 {
            now += LATER;
            window.run(&mut app, &ctx, now);
        }
        app.ui.toasts.iter().filter(|t| t.0 == TOO_SMALL).count()
    }

    #[test]
    fn a_window_too_small_for_the_scale_is_announced_once() {
        let screen = Some(egui::vec2(1920.0, 1080.0));
        let tile = Some(egui::vec2(950.0, 1040.0));
        assert_eq!(too_small_notices(2.0, screen, tile, false), 1);
        assert_eq!(too_small_notices(2.0, None, None, false), 0);
        assert_eq!(too_small_notices(2.0, screen, tile, true), 0, "at a start");
        assert_eq!(too_small_notices(0.75, screen, tile, false), 0);
    }

    #[test]
    fn only_a_scale_above_1_is_too_small() {
        let (mut app, _ports) = App::for_test(Config::default(), None);
        let ctx = egui::Context::default();
        let need = crate::app::needed_size(&app.cfg);
        let small_app = |app: &mut App, size: egui::Vec2, scale: f32| {
            app.cfg.ui_scale = scale;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                ..Default::default()
            };
            let mut out = false;
            ctx.run_ui(input, |ui| out = app.window_too_small(ui.ctx()))
                .drop_without_applying_deltas();
            out
        };
        let mut small = |size, scale| small_app(&mut app, size, scale);
        assert!(!small(egui::vec2(200.0, 100.0), 1.0), "made small by hand");
        assert!(!small(need - egui::vec2(2.0, 2.0), 1.5));
        assert!(small(need - egui::vec2(3.0, 0.0), 1.5));
        assert!(small(need - egui::vec2(0.0, 3.0), 1.5));

        // The library in the playlist's place: only the playlist, if on, still needs width.
        app.cfg.show_library = true;
        let narrow = egui::vec2(700.0, crate::ui::in_place_h(&app.cfg));
        for (show_playlist, too_small) in [(false, false), (true, true)] {
            app.cfg.show_playlist = show_playlist;
            assert_eq!(
                small_app(&mut app, narrow, 1.5),
                too_small,
                "playlist shown: {show_playlist}"
            );
        }
    }

    /// Settles a window after a request, which waits on the real clock. The frames at `now` come
    /// first: past the deadline at once, the settle would end at the old size and save it.
    fn settled(app: &mut App, window: &mut FakeWindow, ctx: &egui::Context) {
        let now = Instant::now();
        window.run(app, ctx, now);
        window.run(app, ctx, now + LATER);
        assert!(!app.window_settling());
    }

    /// A tiled window of `size`, which ignores size requests, settled, and the saved sizes set.
    fn tiled(
        show_playlist: bool,
        show_library: bool,
        size: egui::Vec2,
    ) -> (App, FakeWindow, egui::Context) {
        let cfg = Config {
            show_playlist,
            show_library,
            ..config_with_saved_window()
        };
        let (mut app, _ports) = App::for_test(cfg, None);
        let monitor = Some(egui::vec2(1920.0, 1080.0));
        let (mut window, ctx) = FakeWindow::start(&mut app, monitor, Some(size));
        settled(&mut app, &mut window, &ctx);
        (app, window, ctx)
    }

    /// Whether the playlist and the library are painted.
    fn painted_panels(app: &mut App, window: &mut FakeWindow, ctx: &egui::Context) -> (bool, bool) {
        let found = window.frame(app, ctx, Instant::now(), Vec::new());
        let has = |text: &str| found.iter().any(|(t, _)| t == text);
        (has("LIST"), has("Rescan"))
    }

    #[test]
    fn switches_act_on_what_is_on_the_screen() {
        use crate::shortcuts::Action::{
            FocusLibrarySearch as Search, ToggleLibrary as Lib, TogglePlaylist as Pl,
        };
        let h = crate::ui::in_place_h(&Config::default());
        let wide = egui::vec2(1000.0, h);
        let narrow = egui::vec2(400.0, h);
        let low = egui::vec2(600.0, h - 1.0);
        let t = true;
        let f = false;
        // Window, (playlist, library) at the start, switches, flags after, painted after.
        let rows: &[(_, _, &[_], _, _)] = &[
            (wide, (t, t), &[Pl], (f, t), (f, t)),
            (wide, (t, t), &[Lib], (t, f), (t, f)),
            (wide, (t, f), &[Pl], (f, f), (f, f)),
            (wide, (f, t), &[Lib], (f, f), (f, f)),
            (narrow, (t, t), &[Pl], (t, f), (t, f)),
            (narrow, (t, t), &[Lib], (t, f), (t, f)),
            (narrow, (f, t), &[Pl], (t, f), (t, f)),
            (narrow, (f, t), &[Lib], (f, f), (f, f)),
            (narrow, (t, f), &[Pl], (f, f), (f, f)),
            (narrow, (f, f), &[Pl], (t, f), (t, f)),
            (narrow, (t, f), &[Lib], (t, t), (f, t)),
            (narrow, (t, f), &[Search], (t, t), (f, t)),
            (narrow, (t, t), &[Pl, Pl], (f, f), (f, f)),
            (low, (t, t), &[Pl], (f, t), (f, t)),
            (low, (t, t), &[Lib], (t, f), (t, f)),
        ];
        for &(size, start, switches, flags, painted) in rows {
            let state = format!("{size:?}, {start:?}, {switches:?}");
            let (mut app, mut window, ctx) = tiled(start.0, start.1, size);
            let saved = format!("{:?}", app.cfg.window);
            for &a in switches {
                app.dispatch(&ctx, a);
                settled(&mut app, &mut window, &ctx);
            }
            assert_eq!(
                (app.cfg.show_playlist, app.cfg.show_library),
                flags,
                "{state}"
            );
            assert_eq!(
                painted_panels(&mut app, &mut window, &ctx),
                painted,
                "{state}"
            );
            assert_eq!(format!("{:?}", app.cfg.window), saved, "{state}");
        }
    }

    #[test]
    fn switches_in_a_low_narrow_window() {
        let tile = |w: f32, h: f32, show_eq: bool, show_playlist: bool, show_library: bool| {
            let cfg = Config {
                show_eq,
                show_playlist,
                show_library,
                ..config_with_saved_window()
            };
            let (mut app, _ports) = App::for_test(cfg, None);
            let monitor = Some(egui::vec2(1920.0, 1080.0));
            let (mut window, ctx) = FakeWindow::start(&mut app, monitor, Some(egui::vec2(w, h)));
            settled(&mut app, &mut window, &ctx);
            (app, window, ctx)
        };
        // Equalizer ("AUTO"), playlist ("LIST") and library ("Rescan") painted.
        let painted = |app: &mut App, window: &mut FakeWindow, ctx: &egui::Context| {
            let found = window.frame(app, ctx, Instant::now(), Vec::new());
            let has = |text: &str| found.iter().any(|(t, _)| t == text);
            (has("AUTO"), has("LIST"), has("Rescan"))
        };
        let alt_key = |k: egui::Key| {
            let mut release = key_press(k, egui::Modifiers::ALT);
            if let egui::Event::Key { pressed, .. } = &mut release {
                *pressed = false;
            }
            vec![
                egui::Event::ModifiersChanged(egui::Modifiers::ALT),
                key_press(k, egui::Modifiers::ALT),
                release,
                egui::Event::ModifiersChanged(egui::Modifiers::NONE),
            ]
        };
        let press = |app: &mut App, window: &mut FakeWindow, ctx: &egui::Context, k, what: &str| {
            let saved = format!("{:?}", app.cfg.window);
            window.frame(app, ctx, Instant::now(), alt_key(k));
            settled(app, window, ctx);
            assert_eq!(format!("{:?}", app.cfg.window), saved, "{what}: saved");
        };

        // Alt+G with the equalizer off: the library closes and the equalizer shows.
        let (mut app, mut window, ctx) = tile(400.0, 500.0, false, false, true);
        press(&mut app, &mut window, &ctx, egui::Key::G, "eq off");
        assert_eq!((app.cfg.show_eq, app.cfg.show_library), (true, false));
        assert_eq!(painted(&mut app, &mut window, &ctx), (true, false, false));

        // Alt+G twice: first closes the library to show the equalizer, then turns it off.
        let (mut app, mut window, ctx) = tile(400.0, 605.0, true, false, true);
        press(&mut app, &mut window, &ctx, egui::Key::G, "first Alt+G");
        assert_eq!((app.cfg.show_eq, app.cfg.show_library), (true, false));
        assert_eq!(painted(&mut app, &mut window, &ctx), (true, false, false));
        press(&mut app, &mut window, &ctx, egui::Key::G, "second Alt+G");
        assert_eq!((app.cfg.show_eq, app.cfg.show_library), (false, false));
        assert_eq!(painted(&mut app, &mut window, &ctx), (false, false, false));

        // Alt+E closes the library and shows the playlist, whichever way the flag was.
        for show_playlist in [true, false] {
            let state = format!("playlist flag {show_playlist}");
            let (mut app, mut window, ctx) = tile(400.0, 605.0, true, show_playlist, true);
            press(&mut app, &mut window, &ctx, egui::Key::E, &state);
            assert_eq!(
                (app.cfg.show_playlist, app.cfg.show_library),
                (true, false),
                "{state}"
            );
            assert_eq!(
                painted(&mut app, &mut window, &ctx),
                (true, true, false),
                "{state}"
            );
        }

        // Alt+L closes the library to show the equalizer, and opens it in its place.
        let (mut app, mut window, ctx) = tile(400.0, 605.0, true, false, true);
        press(&mut app, &mut window, &ctx, egui::Key::L, "close library");
        assert_eq!((app.cfg.show_library, app.cfg.show_eq), (false, true));
        assert_eq!(painted(&mut app, &mut window, &ctx), (true, false, false));
        let (mut app, mut window, ctx) = tile(400.0, 605.0, true, false, false);
        press(&mut app, &mut window, &ctx, egui::Key::L, "open library");
        assert_eq!((app.cfg.show_library, app.cfg.show_eq), (true, true));
        assert_eq!(painted(&mut app, &mut window, &ctx), (false, false, true));

        // EQ clicked while the search field has the keyboard: the library closes and the keys
        // go back to the player.
        let (mut app, mut window, ctx) = tile(400.0, 605.0, false, false, true);
        app.dispatch(&ctx, crate::shortcuts::Action::FocusLibrarySearch);
        settled(&mut app, &mut window, &ctx);
        assert!(app.ui.library_focus && ctx.egui_wants_keyboard_input());
        let found = window.frame(&mut app, &ctx, Instant::now(), Vec::new());
        let eq = found
            .iter()
            .find(|(t, _)| t == "EQ")
            .expect("EQ")
            .1
            .center();
        let button = |pressed| egui::Event::PointerButton {
            pos: eq,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        for events in [
            vec![egui::Event::PointerMoved(eq)],
            vec![button(true)],
            vec![button(false)],
        ] {
            window.frame(&mut app, &ctx, Instant::now(), events);
        }
        settled(&mut app, &mut window, &ctx);
        assert_eq!((app.cfg.show_eq, app.cfg.show_library), (true, false));
        assert!(!app.ui.library_focus && !ctx.egui_wants_keyboard_input());
        assert_eq!(painted(&mut app, &mut window, &ctx), (true, false, false));
        let shuffle = app.cfg.shuffle;
        let key = key_press(egui::Key::S, egui::Modifiers::NONE);
        window.frame(&mut app, &ctx, Instant::now(), vec![key]);
        assert_ne!(app.cfg.shuffle, shuffle);

        // A wider window brings the equalizer and the playlist back by themselves.
        let (mut app, mut window, ctx) = tile(400.0, 605.0, true, true, true);
        let shown = (app.cfg.show_eq, app.cfg.show_playlist, app.cfg.show_library);
        assert_eq!(painted(&mut app, &mut window, &ctx), (false, false, true));
        window.px = egui::vec2(1000.0, 606.0);
        window.run(&mut app, &ctx, Instant::now());
        assert_eq!(
            (app.cfg.show_eq, app.cfg.show_playlist, app.cfg.show_library),
            shown
        );
        assert_eq!(painted(&mut app, &mut window, &ctx), (true, true, true));
    }

    /// No panel switch, double size or restart changes a saved size, from 400, 560 and 1000
    /// points; a restart opens the saved window and never 400 points.
    #[test]
    fn key_check_switches_keep_the_saved_window() {
        use crate::shortcuts::Action::{
            FocusLibrarySearch, ToggleEq, ToggleLibrary, TogglePlaylist,
        };
        let monitor = Some(egui::vec2(5000.0, 3000.0));
        let file = test_dir("persist-key-check").join("config.toml");
        let switches = [ToggleEq, TogglePlaylist, ToggleLibrary];
        for double in [false, true] {
            let z = if double { 2.0 } else { 1.0 };
            for show_library in [false, true] {
                for width in [400.0, 560.0, 1000.0] {
                    let state = format!("zoom {z}, library {show_library}, width {width}");
                    let saved: [Option<f32>; 4] = match (show_library, width) {
                        (false, 400.0) => [Some(1200.0), Some(706.0), None, None],
                        (false, 560.0) => [Some(560.0), Some(706.0), None, None],
                        (false, 1000.0) => [Some(1000.0), Some(706.0), None, None],
                        (true, 400.0) | (true, 560.0) => [Some(780.0), Some(706.0), None, None],
                        (true, 1000.0) => [Some(580.0), Some(706.0), None, None],
                        _ => unreachable!(),
                    };
                    let cfg = Config {
                        show_library,
                        double_size: double,
                        ..Default::default()
                    };
                    let (mut app, _ports) = App::for_test(cfg, None);
                    let (mut window, ctx) = FakeWindow::start(&mut app, monitor, None);
                    settled(&mut app, &mut window, &ctx);
                    // The user makes the window 1200x800, then W x 706 points.
                    for (w, h) in [(1200.0, 800.0), (width, 706.0)] {
                        window.px = egui::vec2(w, h) * z;
                        window.run(&mut app, &ctx, Instant::now());
                    }
                    assert_eq!(saved_all(&app), saved, "{state}: dragged");
                    let check = |app: &App, window: &FakeWindow, what: &str| {
                        assert_eq!(saved_all(app), saved, "{state}: {what}");
                        let want = if width == 400.0 {
                            400.0 * z
                        } else {
                            crate::app::window_size(&app.cfg).x * z
                        };
                        assert_eq!(window.px.x, want, "{state}: {what}, px.x");
                    };
                    let press = |app: &mut App, window: &mut FakeWindow| {
                        for &switch in &switches {
                            for turn in 1..=2 {
                                app.dispatch(&ctx, switch);
                                settled(app, window, &ctx);
                                check(app, window, &format!("{switch:?} {turn}"));
                            }
                        }
                        app.dispatch(&ctx, FocusLibrarySearch);
                        settled(app, window, &ctx);
                        check(app, window, "Ctrl+F");
                    };
                    press(&mut app, &mut window);

                    // Double size over and back: the saved sizes stay, the window takes the saved
                    // width at the new zoom.
                    for to in [!double, double] {
                        app.cfg.double_size = to;
                        settled(&mut app, &mut window, &ctx);
                        assert_eq!(saved_all(&app), saved, "{state}: double size {to}");
                        let want = crate::app::window_size(&app.cfg).x * zoom(&app.cfg);
                        assert_eq!(window.px.x, want, "{state}: double size {to}, px.x");
                    }

                    // A restart opens the saved window, never 400 points.
                    let (mut app, _ports) = restarted(&app, &file);
                    let (mut window, ctx) = FakeWindow::start(&mut app, monitor, None);
                    settled(&mut app, &mut window, &ctx);
                    assert_eq!(saved_all(&app), saved, "{state}: restart");
                    let want = crate::app::window_size(&app.cfg) * z;
                    assert_eq!(window.px, want, "{state}: restart, px");
                    assert!(
                        window.px.x >= crate::ui::MAIN_W * z,
                        "{state}: restart width"
                    );
                    for &switch in &switches {
                        for turn in 1..=2 {
                            app.dispatch(&ctx, switch);
                            settled(&mut app, &mut window, &ctx);
                            assert_eq!(
                                saved_all(&app),
                                saved,
                                "{state}: restart {switch:?} {turn}"
                            );
                            let want = crate::app::window_size(&app.cfg).x * z;
                            assert_eq!(
                                window.px.x, want,
                                "{state}: restart {switch:?} {turn}, px.x"
                            );
                        }
                    }
                    app.dispatch(&ctx, FocusLibrarySearch);
                    settled(&mut app, &mut window, &ctx);
                    assert_eq!(saved_all(&app), saved, "{state}: restart Ctrl+F");
                    let want = crate::app::window_size(&app.cfg).x * z;
                    assert_eq!(window.px.x, want, "{state}: restart Ctrl+F, px.x");
                }
            }
        }

        // First starts after an update: a config without saved sizes, and one with all four set.
        // A start and the next start open the same window and keep the same saved sizes.
        for double in [false, true] {
            let z = if double { 2.0 } else { 1.0 };
            for all_set in [false, true] {
                let state = format!("zoom {z}, first start, all four set: {all_set}");
                let mut cfg = if all_set {
                    config_with_saved_window()
                } else {
                    Config::default()
                };
                cfg.double_size = double;
                if all_set {
                    cfg.window.library_shown = Some(300.0);
                }
                let before = {
                    let w = &cfg.window;
                    [w.w, w.h, w.library_w, w.library_shown]
                };
                let (mut app, _ports) = App::for_test(cfg, None);
                let (mut window, ctx) = FakeWindow::start(&mut app, monitor, None);
                settled(&mut app, &mut window, &ctx);
                assert_eq!(saved_all(&app), before, "{state}: first start");
                let px = window.px;
                assert!(px.x / z >= crate::ui::MAIN_W, "{state}: width");
                let (mut app, _ports) = restarted(&app, &file);
                let (mut window, ctx) = FakeWindow::start(&mut app, monitor, None);
                settled(&mut app, &mut window, &ctx);
                assert_eq!(saved_all(&app), before, "{state}: saved");
                assert_eq!(window.px, px, "{state}: px");
            }
        }
    }

    /// A floating window on a wide monitor, started and settled, then made 1200x800 and
    /// 400x706 points.
    fn narrow_floating(
        zoom: f32,
        show_library: bool,
    ) -> (App, FakeWindow, egui::Context, [Option<f32>; 4]) {
        let cfg = Config {
            ui_scale: zoom,
            show_library,
            ..Default::default()
        };
        let (mut app, _ports) = App::for_test(cfg, None);
        let monitor = Some(egui::vec2(5000.0, 3000.0));
        let (mut window, ctx) = FakeWindow::start(&mut app, monitor, None);
        settled(&mut app, &mut window, &ctx);
        for (w, h) in [(1200.0, 800.0), (400.0, 706.0)] {
            window.px = egui::vec2(w, h) * zoom;
            window.run(&mut app, &ctx, Instant::now());
        }
        let saved = saved_all(&app);
        (app, window, ctx, saved)
    }

    #[test]
    fn a_switch_keeps_the_width_of_a_narrow_window() {
        use crate::shortcuts::Action::{
            FocusLibrarySearch, ToggleEq, ToggleLibrary, TogglePlaylist,
        };
        let switches = [
            TogglePlaylist,
            TogglePlaylist,
            ToggleLibrary,
            ToggleEq,
            FocusLibrarySearch,
        ];
        for zoom in [0.75, 1.0, 2.0] {
            for show_library in [true, false] {
                let state = format!("zoom {zoom}, library {show_library}");
                let (mut app, mut window, ctx, saved) = narrow_floating(zoom, show_library);
                for (i, &action) in switches.iter().enumerate() {
                    app.dispatch(&ctx, action);
                    settled(&mut app, &mut window, &ctx);
                    assert_eq!(window.px.x, 400.0 * zoom, "{state}: {action:?} {}", i + 1);
                    assert_eq!(saved_all(&app), saved, "{state}: {action:?} {}", i + 1);
                    if i == 0 && show_library {
                        assert_eq!(
                            painted_panels(&mut app, &mut window, &ctx),
                            (true, false),
                            "{state}: first Alt+E"
                        );
                    }
                }
                // Two fast switches at 400 points.
                app.dispatch(&ctx, TogglePlaylist);
                app.dispatch(&ctx, TogglePlaylist);
                settled(&mut app, &mut window, &ctx);
                assert_eq!(window.px.x, 400.0 * zoom, "{state}: fast switches");
                assert_eq!(saved_all(&app), saved, "{state}: fast switches");

                // 559.5 and 560 points count as 560: a switch asks for the saved width.
                for width in [559.5, 560.0] {
                    let (mut app, mut window, ctx, _) = narrow_floating(zoom, show_library);
                    window.px = egui::vec2(width, 706.0) * zoom;
                    window.run(&mut app, &ctx, Instant::now());
                    let saved = saved_all(&app);
                    app.dispatch(&ctx, ToggleEq);
                    settled(&mut app, &mut window, &ctx);
                    let want = crate::app::window_size(&app.cfg).x * zoom;
                    assert_eq!(window.px.x, want, "{state}: width {width}");
                    assert_eq!(saved_all(&app), saved, "{state}: width {width}");
                }

                // A switch after a drag to 700 saves and keeps 700, with the library off.
                let (mut app, mut window, ctx, _) = narrow_floating(zoom, show_library);
                app.dispatch(&ctx, TogglePlaylist);
                settled(&mut app, &mut window, &ctx);
                assert_eq!(window.px.x, 400.0 * zoom, "{state}: before the drag");
                window.px.x = 700.0 * zoom;
                window.run(&mut app, &ctx, Instant::now());
                assert_eq!(app.cfg.window.w, Some(700.0), "{state}: 700 saved");
                let saved = saved_all(&app);
                app.dispatch(&ctx, ToggleEq);
                settled(&mut app, &mut window, &ctx);
                assert_eq!(window.px.x, 700.0 * zoom, "{state}: drag kept");
                assert_eq!(saved_all(&app), saved, "{state}: drag kept");
            }

            // The playlist text size asks for a new height and keeps the width.
            for show_library in [true, false] {
                let state = format!("zoom {zoom}, library {show_library}, text size");
                let mut cfg = Config {
                    ui_scale: zoom,
                    show_library,
                    playlist_text_size: 12.0,
                    ..Default::default()
                };
                cfg.window.h = Some(crate::ui::MAIN_H + crate::ui::EQ_H + 200.0);
                let (mut app, _ports) = App::for_test(cfg, None);
                let monitor = Some(egui::vec2(5000.0, 3000.0));
                let (mut window, ctx) = FakeWindow::start(&mut app, monitor, None);
                settled(&mut app, &mut window, &ctx);
                window.px = egui::vec2(400.0, 606.0) * zoom;
                window.run(&mut app, &ctx, Instant::now());
                let saved = saved_all(&app);
                app.set_playlist_text_size(&ctx, 24.0);
                settled(&mut app, &mut window, &ctx);
                let want = (egui::vec2(400.0, 718.0) * zoom).round();
                assert_eq!(window.px, want, "{state}");
                assert_eq!(saved_all(&app), saved, "{state}");
            }

            // A low window grows for the playlist when it opens, width kept.
            for show_library in [true, false] {
                let state = format!("zoom {zoom}, library {show_library}, low window");
                let mut cfg = Config {
                    ui_scale: zoom,
                    show_library,
                    show_playlist: false,
                    ..Default::default()
                };
                cfg.window.h = Some(crate::ui::MAIN_H + crate::ui::EQ_H);
                let (mut app, _ports) = App::for_test(cfg, None);
                let monitor = Some(egui::vec2(5000.0, 3000.0));
                let (mut window, ctx) = FakeWindow::start(&mut app, monitor, None);
                settled(&mut app, &mut window, &ctx);
                window.px = egui::vec2(400.0, 406.0) * zoom;
                window.run(&mut app, &ctx, Instant::now());
                let saved = saved_all(&app);
                app.dispatch(&ctx, TogglePlaylist);
                settled(&mut app, &mut window, &ctx);
                let want = (egui::vec2(400.0, 606.0) * zoom).round();
                assert_eq!(window.px, want, "{state}");
                assert_eq!(saved_all(&app), saved, "{state}");
            }
        }
    }

    #[test]
    fn a_zoom_change_forgets_the_narrow_width() {
        use crate::shortcuts::Action::TogglePlaylist;
        let file = test_dir("persist-narrow-width-zoom").join("config.toml");
        let monitor = Some(egui::vec2(5000.0, 3000.0));
        let (mut app, _ports) = App::for_test(config_with_saved_window(), None);
        let (mut window, ctx) = FakeWindow::start(&mut app, monitor, None);
        settled(&mut app, &mut window, &ctx);
        let saved = saved_all(&app);
        // At 400 points a switch keeps the width.
        window.px = egui::vec2(400.0, 734.0);
        window.run(&mut app, &ctx, Instant::now());
        app.dispatch(&ctx, TogglePlaylist);
        settled(&mut app, &mut window, &ctx);
        assert_eq!(window.px.x, 400.0);
        assert_eq!(saved_all(&app), saved);
        // A zoom change asks for the saved width again.
        for double in [true, false] {
            app.cfg.double_size = double;
            settled(&mut app, &mut window, &ctx);
            let want = (crate::app::window_size(&app.cfg) * zoom(&app.cfg)).round();
            assert_eq!(window.px, want, "double size {double}");
            assert_eq!(saved_all(&app), saved, "double size {double}");
        }
        // A restart opens at the saved width.
        let (mut app, _ports) = restarted(&app, &file);
        let (mut window, ctx) = FakeWindow::start(&mut app, monitor, None);
        settled(&mut app, &mut window, &ctx);
        let want = (crate::app::window_size(&app.cfg) * zoom(&app.cfg)).round();
        assert_eq!(window.px, want, "restart");
        assert_eq!(saved_all(&app), saved, "restart");

        // From 1000 points, a zoom change in a tile: the 500-point content that passes while
        // the window settles is not taken.
        window.px = egui::vec2(1000.0, 734.0);
        window.run(&mut app, &ctx, Instant::now());
        let saved = saved_all(&app);
        window.tiled = true;
        app.cfg.double_size = true;
        window.run(&mut app, &ctx, Instant::now());
        assert_eq!(ctx.content_rect().width(), 500.0, "content while settling");
        assert!(app.window_settling(), "still settling");
        app.dispatch(&ctx, TogglePlaylist);
        window.tiled = false;
        app.dispatch(&ctx, TogglePlaylist);
        settled(&mut app, &mut window, &ctx);
        let want = (crate::app::window_size(&app.cfg) * zoom(&app.cfg)).round();
        assert_eq!(window.px, want, "tile and zoom");
        assert_eq!(saved_all(&app), saved, "tile and zoom");
    }

    #[test]
    fn a_settling_width_of_560_or_more_clears_the_narrow_width() {
        let (mut app, mut window, ctx) = tiled(true, true, egui::vec2(400.0, 400.0));
        let saved = saved_all(&app);
        // In a 400x400 tile Alt+E closes the library and takes the 400 points.
        app.dispatch(&ctx, crate::shortcuts::Action::TogglePlaylist);
        assert!(app.window_settling());
        // Before the settle wait ends the window is floating at 1200 points.
        window.tiled = false;
        window.px.x = 1200.0;
        window.frame(&mut app, &ctx, Instant::now(), Vec::new());
        assert_eq!(ctx.content_rect().width(), 1200.0);
        app.dispatch(&ctx, crate::shortcuts::Action::TogglePlaylist);
        settled(&mut app, &mut window, &ctx);
        let want = crate::app::window_size(&app.cfg).x;
        assert_eq!(window.px.x, want, "asks for the saved width");
        assert_ne!(window.px.x, 400.0);
        assert_eq!(saved_all(&app), saved, "saved sizes");
    }

    #[test]
    fn a_switch_keeps_a_fractional_pixel_width() {
        use crate::shortcuts::Action::ToggleEq;
        for (zoom, px_x) in [(0.75, 301.0), (2.0, 801.0)] {
            let state = format!("zoom {zoom}, {px_x} px");
            let (mut app, mut window, ctx, saved) = narrow_floating(zoom, true);
            window.px = egui::vec2(px_x, 706.0 * zoom);
            window.run(&mut app, &ctx, Instant::now());
            assert_eq!(window.px.x, px_x, "{state}: made");
            for turn in 1..=2 {
                app.dispatch(&ctx, ToggleEq);
                settled(&mut app, &mut window, &ctx);
                assert_eq!(window.px.x, px_x, "{state}: switch {turn}");
                assert_eq!(saved_all(&app), saved, "{state}: switch {turn}");
            }
        }
    }

    #[test]
    fn a_switch_at_the_start_ends_at_the_saved_width() {
        use crate::shortcuts::Action::ToggleEq;
        let monitor = Some(egui::vec2(5000.0, 3000.0));
        for zoom in [1.0, 2.0] {
            let state = format!("zoom {zoom}");
            let mut cfg = config_with_saved_window();
            cfg.ui_scale = zoom;
            let saved = {
                let w = &cfg.window;
                [w.w, w.h, w.library_w, w.library_shown]
            };
            let (mut app, _ports) = App::for_test(cfg, None);
            let (mut window, ctx) = FakeWindow::start(&mut app, monitor, None);
            let px = window.px.x;
            app.dispatch(&ctx, ToggleEq);
            settled(&mut app, &mut window, &ctx);
            let want = (crate::app::window_size(&app.cfg).x * zoom).round();
            assert_eq!(px, want, "{state}: initial width");
            assert_eq!(window.px.x, want, "{state}: after the switch");
            assert_eq!(saved_all(&app), saved, "{state}: saved sizes");
        }
    }

    #[test]
    fn a_switch_while_the_window_settles_goes_by_its_size() {
        let h = crate::ui::in_place_h(&Config::default());
        let (mut app, mut window, ctx) = tiled(true, true, egui::vec2(1000.0, h));
        app.dispatch(&ctx, crate::shortcuts::Action::ToggleEq);
        window.px.x = 400.0;
        window.frame(&mut app, &ctx, Instant::now(), Vec::new());
        assert!(app.window_settling());
        app.dispatch(&ctx, crate::shortcuts::Action::TogglePlaylist);
        assert_eq!((app.cfg.show_playlist, app.cfg.show_library), (true, false));
    }

    #[test]
    fn closing_the_library_in_place_gives_the_keys_back() {
        let h = crate::ui::in_place_h(&Config::default());
        let narrow = egui::vec2(400.0, h);

        // The playlist keeps its focus under the library.
        let (mut app, mut window, ctx) = tiled(true, false, narrow);
        app.ui.playlist_focus = true;
        for _ in 0..2 {
            app.dispatch(&ctx, crate::shortcuts::Action::ToggleLibrary);
            settled(&mut app, &mut window, &ctx);
        }
        assert!(!app.cfg.show_library && app.ui.playlist_focus);

        // PL clicked while the search field has the keyboard.
        let (mut app, mut window, ctx) = tiled(true, false, narrow);
        app.dispatch(&ctx, crate::shortcuts::Action::FocusLibrarySearch);
        settled(&mut app, &mut window, &ctx);
        assert!(app.ui.library_focus && ctx.egui_wants_keyboard_input());
        let found = window.frame(&mut app, &ctx, Instant::now(), Vec::new());
        let pl = found
            .iter()
            .find(|(t, _)| t == "PL")
            .expect("PL")
            .1
            .center();
        let button = |pressed| egui::Event::PointerButton {
            pos: pl,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        for events in [
            vec![egui::Event::PointerMoved(pl)],
            vec![button(true)],
            vec![button(false)],
        ] {
            window.frame(&mut app, &ctx, Instant::now(), events);
        }
        settled(&mut app, &mut window, &ctx);
        assert!(!app.cfg.show_library && !app.ui.library_focus);
        assert!(!ctx.egui_wants_keyboard_input());
        let shuffle = app.cfg.shuffle;
        let key = key_press(egui::Key::S, egui::Modifiers::NONE);
        window.frame(&mut app, &ctx, Instant::now(), vec![key]);
        assert_ne!(app.cfg.shuffle, shuffle);
    }

    #[test]
    fn a_narrow_monitor_gets_the_height_for_the_library() {
        let in_place_h = crate::ui::in_place_h(&Config::default());
        // Monitor, playlist on, the window after the library opens, in place.
        for (monitor, show_playlist, size, in_place) in [
            ((1920.0, 1080.0), true, Some((980.0, 734.0)), false),
            ((768.0, 1366.0), false, Some((768.0, in_place_h)), true),
            ((768.0, 380.0), false, Some((768.0, 380.0)), false),
        ] {
            let state = format!("{monitor:?}");
            let mut cfg = Config {
                show_playlist,
                ..Default::default()
            };
            cfg.window.h = Some(734.0);
            let (mut app, _ports) = App::for_test(cfg, None);
            let monitor = Some(egui::Vec2::from(monitor));
            let (mut window, ctx) = FakeWindow::start(&mut app, monitor, None);
            settled(&mut app, &mut window, &ctx);
            app.dispatch(&ctx, crate::shortcuts::Action::ToggleLibrary);
            settled(&mut app, &mut window, &ctx);
            assert_eq!(Some(window.px.into()), size, "{state}");
            assert_eq!(app.library_in_place(&ctx), in_place, "{state}");
            app.dispatch(&ctx, crate::shortcuts::Action::ToggleLibrary);
            settled(&mut app, &mut window, &ctx);
            assert_eq!(app.cfg.window.h, Some(734.0), "{state}");
        }
    }

    #[test]
    fn library_in_place_at_every_width() {
        const HEIGHT: f32 = 706.0;
        let mut down: Vec<f32> = (0..27).map(|i| 1400.0 - 20.0 * i as f32).collect();
        down.extend((780..=860).rev().map(|w| w as f32));
        down.extend((0..25).map(|i| 760.0 - 20.0 * i as f32));
        // The window starts at 1400 and holds that width until it changes.
        let mut widths = down[1..].to_vec();
        widths.extend(down.iter().rev().skip(1));
        widths.extend([819.0, 819.4, 819.5, 819.75, 820.0, 820.25, 1400.0]);

        let states = (0..48).map(|i| {
            let on = [i & 1 != 0, i & 2 != 0, i & 4 != 0];
            (on, [None, Some(300.0), Some(700.0)][i / 8 % 3], 1 + i / 24)
        });
        for ([show_eq, show_playlist, show_library], library_w, zoom) in states {
            let state = format!(
                "eq {show_eq}, playlist {show_playlist}, library {show_library} \
                 {library_w:?}, zoom {zoom}"
            );
            let mut cfg = Config {
                show_eq,
                show_playlist,
                show_library,
                ui_scale: zoom as f32,
                ..Default::default()
            };
            cfg.window.library_w = library_w;
            let (mut app, _ports) = App::for_test(cfg, None);
            app.playlists = vec![list("A", 9)];
            app.active = 0;
            // An empty library paints a second "Rescan", under its hint.
            app.library = vec![Track::from_path(PathBuf::from("/m/0.mp3"))];
            let size = |w: f32| egui::vec2(w, HEIGHT) * zoom as f32;
            let monitor = Some(egui::vec2(3000.0, 1600.0));
            let (mut window, ctx) = FakeWindow::start(&mut app, monitor, Some(size(1400.0)));
            settled(&mut app, &mut window, &ctx);
            let now = Instant::now() + LATER;
            let player_h = crate::ui::MAIN_H + if show_eq { crate::ui::EQ_H } else { 0.0 };

            for &width in &widths {
                let state = format!("{state}, width {width}");
                let in_place = show_library && width.round() < 820.0;
                let seen = show_playlist && !in_place;
                window.px = size(width);
                app.ui.playlist_focus = show_playlist;
                app.ui.library_focus = false;
                app.playlists[0].cursor = Some(4);
                let before = format!("{:?}", app.cfg.window);
                let saved_w = app.cfg.window.w;
                let up = key_press(egui::Key::ArrowUp, egui::Modifiers::NONE);
                let found = window.frame(&mut app, &ctx, now, vec![up]);

                let main = egui::PanelState::load(&ctx, egui::Id::new("main")).expect("the player");
                let main_w = main.outer_rect.width();
                if in_place || !show_library {
                    assert!((main_w - width).abs() <= 0.6, "{state}: player {main_w}");
                } else {
                    assert!(main_w >= 560.0 - 0.6, "{state}: player {main_w}");
                }
                let rescan: Vec<f32> = found
                    .iter()
                    .filter(|(t, _)| t == "Rescan")
                    .map(|(_, r)| r.top())
                    .collect();
                assert_eq!(
                    rescan.len(),
                    usize::from(show_library),
                    "{state}: library painted"
                );
                if let Some(&top) = rescan.first() {
                    let place = if in_place {
                        top >= player_h
                    } else {
                        top < crate::ui::MAIN_H
                    };
                    assert!(place, "{state}: library at {top}");
                }
                assert_eq!(
                    found.iter().any(|(t, _)| t == "LIST"),
                    seen,
                    "{state}: playlist painted"
                );
                assert_eq!(
                    app.playlists[0].cursor,
                    Some(if seen { 3 } else { 4 }),
                    "{state}: cursor"
                );
                assert_eq!(
                    (app.cfg.show_eq, app.cfg.show_playlist, app.cfg.show_library),
                    (show_eq, show_playlist, show_library),
                    "{state}: switches"
                );
                assert_eq!(
                    app.cfg.window.library_w, library_w,
                    "{state}: library width"
                );
                let after = format!("{:?}", app.cfg.window);
                if in_place {
                    assert_eq!(after, before, "{state}: saved window");
                } else if !show_library && width.round() >= 560.0 {
                    assert_eq!(
                        app.cfg.window.w,
                        Some(width.round()),
                        "{state}: saved width"
                    );
                } else if !show_library {
                    assert_eq!(app.cfg.window.w, saved_w, "{state}: last valid width");
                }
            }

            if show_library {
                window.run(&mut app, &ctx, now);
                let library =
                    egui::PanelState::load(&ctx, egui::Id::new("library")).expect("the library");
                assert_eq!(
                    library.outer_rect.width().round(),
                    library_w.unwrap_or(420.0_f32).min(840.0),
                    "{state}: library after the sweep"
                );
            }
        }
    }

    /// A library saved at 600 points in a tiled window of 950 points at scale 2, settled: shown 390
    /// wide, which leaves the main panel 560.
    fn squeezed_library() -> (App, FakeWindow, egui::Context, Instant) {
        let mut cfg = Config {
            ui_scale: 2.0,
            show_library: true,
            ..Default::default()
        };
        cfg.window.library_w = Some(600.0);
        let (mut app, _ports) = App::for_test(cfg, None);
        let monitor = Some(egui::vec2(1920.0, 1080.0));
        let tile = Some(egui::vec2(1900.0, 1040.0));
        let (mut window, ctx) = FakeWindow::start(&mut app, monitor, tile);
        let mut now = Instant::now();
        window.run(&mut app, &ctx, now);
        now += LATER;
        window.run(&mut app, &ctx, now);
        window.run(&mut app, &ctx, now);
        assert!(!app.window_settling() && app.width_held());
        (app, window, ctx, now)
    }

    #[test]
    fn a_squeezed_library_keeps_its_saved_width() {
        let (app, _, ctx, _) = squeezed_library();
        assert_eq!(app.cfg.window.library_w, Some(600.0));
        let shown = egui::PanelState::load(&ctx, egui::Id::new("library")).expect("the library");
        assert_eq!(shown.size().x.round(), 390.0);
    }

    /// The frames of a drag of the library's edge from `from` to `to`, both in points from the
    /// left.
    fn drag_frames(from: f32, to: f32) -> [Vec<egui::Event>; 6] {
        let at = |x| egui::pos2(x, 400.0);
        let button = |x, pressed| egui::Event::PointerButton {
            pos: at(x),
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        [
            vec![egui::Event::PointerMoved(at(from))],
            vec![button(from, true)],
            vec![egui::Event::PointerMoved(at((from + to) / 2.0))],
            vec![egui::Event::PointerMoved(at(to))],
            Vec::new(),
            vec![button(to, false)],
        ]
    }

    /// Drags the library's edge, with all its frames at `now`.
    fn drag_edge(
        app: &mut App,
        window: &mut FakeWindow,
        ctx: &egui::Context,
        now: Instant,
        from: f32,
        to: f32,
    ) {
        for events in drag_frames(from, to) {
            window.frame(app, ctx, now, events);
        }
    }

    #[test]
    fn a_drag_of_the_library_edge_is_saved_while_the_width_is_held() {
        let (mut app, mut window, ctx, now) = squeezed_library();
        // The library's edge is 390 points from the right.
        drag_edge(&mut app, &mut window, &ctx, now, 561.0, 625.0);
        assert!(!app.width_held());
        assert_eq!(app.cfg.window.library_w, Some(325.0));
    }

    /// The saved sizes: main width, height, library width and the width it was shown with.
    fn saved_all(app: &App) -> [Option<f32>; 4] {
        let w = &app.cfg.window;
        [w.w, w.h, w.library_w, w.library_shown]
    }

    #[test]
    fn the_width_is_saved_as_shown() {
        let monitor = Some(egui::vec2(1920.0, 1080.0));
        let cfg = Config {
            show_library: true,
            ..Default::default()
        };
        let (mut app, _ports) = App::for_test(cfg, None);
        let (mut window, ctx) = FakeWindow::start(&mut app, monitor, None);
        settled(&mut app, &mut window, &ctx);
        let now = Instant::now();
        let width = |app: &App| (app.cfg.window.w, app.cfg.window.library_shown);
        for (x, w, shown) in [
            (1100.0, 680.0, None),
            (820.0, 560.0, Some(260.0)),
            (900.0, 560.0, Some(340.0)),
            (979.0, 560.0, Some(419.0)),
            (980.0, 560.0, None),
            (981.0, 561.0, None),
            (900.0, 560.0, Some(340.0)),
        ] {
            window.px = egui::vec2(x, 700.0);
            window.run(&mut app, &ctx, now);
            assert_eq!(width(&app), (Some(w), shown), "window {x}");
        }
        for (x, y, in_place) in [
            (819.0, 700.0, true),
            (600.0, 700.0, true),
            (700.0, 500.0, false),
        ] {
            window.px = egui::vec2(x, y);
            window.run(&mut app, &ctx, now);
            assert_eq!(app.library_in_place(&ctx), in_place, "window {x}x{y}");
            assert_eq!(width(&app), (Some(560.0), Some(340.0)), "window {x}x{y}");
        }

        let mut cfg = Config {
            show_library: false,
            ..Default::default()
        };
        cfg.window.w = Some(560.0);
        cfg.window.library_shown = Some(260.0);
        let (mut app, _ports) = App::for_test(cfg, None);
        let (mut window, ctx) = FakeWindow::start(&mut app, monitor, None);
        settled(&mut app, &mut window, &ctx);
        app.release_held_width();
        window.px.y = 700.0;
        window.run(&mut app, &ctx, now);
        assert_eq!(app.cfg.window.h, Some(700.0));
        assert_eq!(width(&app), (Some(560.0), Some(260.0)), "height alone");
        window.px.x = 640.0;
        window.run(&mut app, &ctx, now);
        assert_eq!(width(&app), (Some(640.0), None), "another width");
    }

    #[test]
    fn a_squeezed_window_comes_back() {
        use crate::shortcuts::Action::{ToggleEq, ToggleLibrary, TogglePlaylist};
        let file = test_dir("persist-squeezed-window").join("config.toml");
        let monitor = Some(egui::vec2(4000.0, 2000.0));
        for scale in [1.0, 1.25, 2.0] {
            for library_w in [None, Some(700.0_f32)] {
                for width in [820.0, 900.0] {
                    let state = format!("scale {scale}, library {library_w:?}, width {width}");
                    let mut cfg = Config {
                        ui_scale: scale,
                        show_library: true,
                        ..Default::default()
                    };
                    cfg.window.library_w = library_w;
                    let (mut app, _ports) = App::for_test(cfg, None);
                    let (mut window, ctx) = FakeWindow::start(&mut app, monitor, None);
                    settled(&mut app, &mut window, &ctx);
                    for x in [1100.0, width] {
                        window.px = (egui::vec2(x, 736.0) * scale).round();
                        window.run(&mut app, &ctx, Instant::now());
                    }
                    let px = window.px;
                    let saved = saved_all(&app);
                    let library = library_width(&ctx);

                    for switch in [ToggleEq, TogglePlaylist, ToggleLibrary] {
                        for _ in 0..2 {
                            app.dispatch(&ctx, switch);
                            settled(&mut app, &mut window, &ctx);
                            assert_eq!(saved_all(&app), saved, "{state}: {switch:?}");
                        }
                        assert_eq!(window.px, px, "{state}: {switch:?}");
                    }
                    for to in [1.5, scale] {
                        app.cfg.ui_scale = to;
                        settled(&mut app, &mut window, &ctx);
                        assert_eq!(saved_all(&app), saved, "{state}: scale {to}");
                    }
                    assert_eq!(window.px, px, "{state}: scale and back");

                    app.cfg.save_to(&file).unwrap();
                    let (cfg, error) = Config::load_from(&file);
                    assert_eq!(error, None, "{state}");
                    let (mut app, _ports) = App::for_test(cfg, None);
                    let (mut window, ctx) = FakeWindow::start(&mut app, monitor, None);
                    settled(&mut app, &mut window, &ctx);
                    assert_eq!(window.px, px, "{state}: restart");
                    assert_eq!(saved_all(&app), saved, "{state}: restart");
                    assert_eq!(library_width(&ctx), library, "{state}: restart");

                    window.px.x = (1400.0 * scale).round();
                    window.run(&mut app, &ctx, Instant::now());
                    let chosen = library_w.unwrap_or(420.0);
                    assert_eq!(library_width(&ctx), chosen, "{state}: widened");
                }
            }
        }
    }

    /// The library's width in the last frame.
    fn library_width(ctx: &egui::Context) -> f32 {
        let state = egui::PanelState::load(ctx, egui::Id::new("library"));
        state.expect("the library").outer_rect.width().round()
    }

    /// A tile in which a library saved at 600 points is shown 390 wide, its edge at 560.
    fn tiled_library() -> (App, FakeWindow, egui::Context) {
        tiled(true, true, egui::vec2(950.0, 1040.0))
    }

    #[test]
    fn the_library_edge_can_be_dragged_after_a_switch() {
        use crate::shortcuts::Action::{ToggleEq, ToggleLibrary, TogglePlaylist};
        let cases: [(&str, &[_]); 4] = [
            ("EQ", &[ToggleEq]),
            ("PL", &[TogglePlaylist]),
            ("LIB off and on", &[ToggleLibrary, ToggleLibrary]),
            ("playlist text size", &[]),
        ];
        for (state, switches) in cases {
            let (mut app, mut window, ctx) = tiled_library();
            app.cfg.window.library_shown = Some(300.0);
            for &switch in switches {
                app.dispatch(&ctx, switch);
                window.run(&mut app, &ctx, Instant::now());
            }
            if switches.is_empty() {
                // At this saved height the larger text needs a higher window.
                app.cfg.window.h = Some(606.0);
                app.set_playlist_text_size(&ctx, 24.0);
                window.run(&mut app, &ctx, Instant::now());
            }
            let [w, h, ..] = saved_all(&app);
            assert!(app.window_settling(), "{state}");
            assert_eq!(library_width(&ctx), 390.0, "{state}");
            drag_edge(&mut app, &mut window, &ctx, Instant::now(), 561.0, 625.0);
            assert!(app.window_settling(), "{state}");
            assert_eq!(library_width(&ctx), 325.0, "{state}");
            assert_eq!(app.cfg.window.library_w, Some(325.0), "{state}");
            settled(&mut app, &mut window, &ctx);
            assert_eq!(saved_all(&app), [w, h, Some(325.0), None], "{state}");
        }
    }

    #[test]
    fn a_pull_at_the_librarys_limit_keeps_the_saved_width() {
        let file = test_dir("persist-pull-at-limit").join("config.toml");
        let floating = |app: &App| {
            let (mut app, _ports) = restarted(app, &file);
            let monitor = Some(egui::vec2(1920.0, 1080.0));
            let (mut window, ctx) = FakeWindow::start(&mut app, monitor, None);
            settled(&mut app, &mut window, &ctx);
            window.px
        };
        let (mut app, mut window, ctx) = tiled_library();
        let saved = saved_all(&app);
        let size = floating(&app);

        // The library is at its limit, 390 of the chosen 600: the pull outwards changes nothing.
        for (frame, events) in drag_frames(561.0, 500.0).into_iter().enumerate() {
            window.frame(&mut app, &ctx, Instant::now(), events);
            assert_eq!(saved_all(&app), saved, "frame {frame}");
        }
        settled(&mut app, &mut window, &ctx);
        assert_eq!(library_width(&ctx), 390.0);
        assert_eq!(saved_all(&app), saved);
        assert_eq!(floating(&app), size);

        drag_edge(&mut app, &mut window, &ctx, Instant::now(), 561.0, 625.0);
        let inwards = [Some(625.0), Some(734.0), Some(325.0), None];
        assert_eq!(saved_all(&app), inwards);
    }

    #[test]
    fn only_a_start_and_a_zoom_change_pin_the_library() {
        use crate::shortcuts::Action::ToggleEq;
        let drag = |app: &mut App, window: &mut FakeWindow, ctx: &egui::Context| {
            drag_edge(app, window, ctx, Instant::now(), 561.0, 625.0);
            assert!(app.window_settling());
            (library_width(ctx), app.cfg.window.library_w)
        };
        let starting = || {
            let (mut app, _ports) = App::for_test(config_with_saved_window(), None);
            let monitor = Some(egui::vec2(1920.0, 1080.0));
            let tile = Some(egui::vec2(950.0, 1040.0));
            let (mut window, ctx) = FakeWindow::start(&mut app, monitor, tile);
            window.run(&mut app, &ctx, Instant::now());
            (app, window, ctx)
        };
        let (mut app, mut window, ctx) = starting();
        assert_eq!(drag(&mut app, &mut window, &ctx), (390.0, Some(600.0)));

        for switch_first in [false, true] {
            let (mut app, mut window, ctx) = tiled_library();
            if switch_first {
                app.dispatch(&ctx, ToggleEq);
                window.run(&mut app, &ctx, Instant::now());
            }
            app.cfg.ui_scale = 0.95;
            window.run(&mut app, &ctx, Instant::now());
            let got = drag(&mut app, &mut window, &ctx);
            assert_eq!(got, (440.0, Some(600.0)), "switch first: {switch_first}");
        }

        let (mut app, mut window, ctx) = starting();
        app.dispatch(&ctx, ToggleEq);
        window.run(&mut app, &ctx, Instant::now());
        assert_eq!(drag(&mut app, &mut window, &ctx), (325.0, Some(325.0)));
    }

    #[test]
    fn a_library_opened_by_a_switch_has_its_width() {
        use crate::shortcuts::Action::ToggleLibrary;
        for panels in [true, false] {
            let cfg = Config {
                show_library: false,
                show_playlist: panels,
                show_eq: panels,
                ..config_with_saved_window()
            };
            let (mut app, _ports) = App::for_test(cfg, None);
            let saved = saved_all(&app);
            let monitor = Some(egui::vec2(1920.0, 1080.0));
            let (mut window, ctx) = FakeWindow::start(&mut app, monitor, None);
            settled(&mut app, &mut window, &ctx);
            for open in 0..2 {
                let state = format!("playlist and equalizer: {panels}, opening {open}");
                app.dispatch(&ctx, ToggleLibrary);
                window.run(&mut app, &ctx, Instant::now());
                assert_eq!(library_width(&ctx), 600.0, "{state}");
                settled(&mut app, &mut window, &ctx);
                assert_eq!(library_width(&ctx), 600.0, "{state}: settled");
                assert_eq!(saved_all(&app), saved, "{state}");
                app.dispatch(&ctx, ToggleLibrary);
                settled(&mut app, &mut window, &ctx);
            }
        }
    }

    /// Each switch twice, then the other zoom and back. None of it is a choice of a size, so the
    /// saved ones stay.
    fn go_through(app: &mut App, window: &mut FakeWindow, ctx: &egui::Context, state: &str) {
        use crate::shortcuts::Action::{ToggleEq, ToggleLibrary, TogglePlaylist};
        let saved = saved_all(app);
        for switch in [ToggleEq, ToggleLibrary, TogglePlaylist] {
            for turn in 1..=2 {
                app.dispatch(ctx, switch);
                settled(app, window, ctx);
                assert_eq!(saved_all(app), saved, "{state}: {switch:?} {turn}");
            }
        }
        let zoom = app.cfg.ui_scale;
        for to in [3.0 - zoom, zoom] {
            app.cfg.ui_scale = to;
            settled(app, window, ctx);
            assert_eq!(saved_all(app), saved, "{state}: zoom {to}");
        }
    }

    /// The app as the next start finds it: from the file that `app` saved.
    fn restarted(app: &App, file: &Path) -> (App, crate::app::TestPorts) {
        app.cfg.save_to(file).unwrap();
        let (cfg, error) = Config::load_from(file);
        assert_eq!(error, None);
        App::for_test(cfg, None)
    }

    #[test]
    fn only_a_chosen_size_is_saved_floating() {
        let file = test_dir("persist-chosen-floating").join("config.toml");
        let monitor = Some(egui::vec2(5000.0, 2000.0));
        const CHOSEN: [Option<f32>; 3] = [None, Some(300.0), Some(700.0)];
        // The window's width, then `w` and `library_shown` for each of `CHOSEN`. Under 820 points
        // the library is in place and the values are those of the 1100 points before.
        type Saved = (f32, Option<f32>);
        let in_place: [Saved; 3] = [(680.0, None), (800.0, None), (560.0, Some(540.0))];
        let s = |w, shown: f32| (w, Some(shown));
        let n = |w| (w, None);
        let table: [(f32, [Saved; 3]); 9] = [
            (560.0, in_place),
            (700.0, in_place),
            (819.0, in_place),
            (820.0, [s(560.0, 260.0); 3]),
            (859.0, [s(560.0, 299.0); 3]),
            (860.0, [s(560.0, 300.0), n(560.0), s(560.0, 300.0)]),
            (980.0, [n(560.0), n(680.0), s(560.0, 420.0)]),
            (1260.0, [n(840.0), n(960.0), n(560.0)]),
            (1400.0, [n(980.0), n(1100.0), n(700.0)]),
        ];
        for zoom in [1.0, 2.0] {
            for show_library in [true, false] {
                for (width, row) in table {
                    // Left out at zoom 2 to keep the test short.
                    if zoom == 2.0 && [859.0, 1260.0].contains(&width) {
                        continue;
                    }
                    for (library_w, beside) in CHOSEN.into_iter().zip(row) {
                        let state = format!(
                            "zoom {zoom}, library {show_library} {library_w:?}, width {width}"
                        );
                        let (w, shown) = if show_library { beside } else { (width, None) };
                        let expected = [Some(w), Some(734.0), library_w, shown];
                        let mut cfg = Config {
                            ui_scale: zoom,
                            show_library,
                            ..Default::default()
                        };
                        cfg.window.library_w = library_w;
                        let (mut app, _ports) = App::for_test(cfg, None);
                        let (mut window, ctx) = FakeWindow::start(&mut app, monitor, None);
                        settled(&mut app, &mut window, &ctx);
                        for size in [egui::vec2(1100.0, 800.0), egui::vec2(width, 734.0)] {
                            window.px = size * zoom;
                            window.run(&mut app, &ctx, Instant::now());
                        }
                        let px = window.px;
                        // In place, the first switch moves the window to its saved width.
                        let keeps_px = !show_library || width >= 820.0;
                        assert_eq!(saved_all(&app), expected, "{state}");
                        // No restart yet: nothing is held, the wait alone protects the values.
                        go_through(&mut app, &mut window, &ctx, &state);
                        if keeps_px {
                            assert_eq!(window.px, px, "{state}");
                        }

                        let (mut app, _ports) = restarted(&app, &file);
                        let (mut window, ctx) = FakeWindow::start(&mut app, monitor, None);
                        settled(&mut app, &mut window, &ctx);
                        assert_eq!(saved_all(&app), expected, "{state}: restart");
                        if keeps_px {
                            assert_eq!(window.px, px, "{state}: restart");
                        }
                        go_through(&mut app, &mut window, &ctx, &state);
                        if keeps_px {
                            assert_eq!(window.px, px, "{state}: after the restart");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn only_a_chosen_size_is_saved_tiled() {
        let file = test_dir("persist-chosen-tiled").join("config.toml");
        // Width of a tile 1040 points high, or None for a floating window on a small monitor.
        let windows = [400.0, 560.0, 819.0, 820.0, 900.0, 980.0, 1211.0, 1400.0]
            .map(Some)
            .into_iter()
            .chain([None]);
        for width in windows {
            for show_library in [true, false] {
                // The one choice has a run of its own, so that the other one takes the saved values
                // of this tile through the switches and the restart too.
                let drags: &[bool] = if width == Some(900.0) && show_library {
                    &[false, true]
                } else {
                    &[false]
                };
                for (zoom, &drag) in [1.0, 2.0]
                    .into_iter()
                    .flat_map(|zoom| drags.iter().map(move |drag| (zoom, drag)))
                {
                    let state =
                        format!("tile {width:?}, library {show_library}, zoom {zoom}, drag {drag}");
                    let monitor = Some(match width {
                        Some(_) => egui::vec2(5000.0, 2200.0),
                        None => egui::vec2(1000.0, 900.0),
                    });
                    let tile = width.map(|w| egui::vec2(w, 1040.0) * zoom);
                    let mut cfg = Config {
                        ui_scale: zoom,
                        show_library,
                        ..config_with_saved_window()
                    };
                    cfg.window.library_shown = Some(300.0);
                    let (mut app, _ports) = App::for_test(cfg, None);
                    let mut expected = [Some(611.0), Some(734.0), Some(600.0), Some(300.0)];
                    let (mut window, ctx) = FakeWindow::start(&mut app, monitor, tile);
                    settled(&mut app, &mut window, &ctx);
                    assert_eq!(saved_all(&app), expected, "{state}");

                    if drag {
                        // 340 points of library are shown, dragged to 270.
                        drag_edge(&mut app, &mut window, &ctx, Instant::now(), 561.0, 630.0);
                        expected = [Some(630.0), Some(734.0), Some(270.0), None];
                        assert_eq!(saved_all(&app), expected, "{state}: drag");
                    }
                    go_through(&mut app, &mut window, &ctx, &state);

                    let (mut app, _ports) = restarted(&app, &file);
                    let (mut window, ctx) = FakeWindow::start(&mut app, monitor, tile);
                    settled(&mut app, &mut window, &ctx);
                    assert_eq!(saved_all(&app), expected, "{state}: restart");
                    go_through(&mut app, &mut window, &ctx, &state);
                }
            }
        }
    }

    /// A floating window of a start with `w = 880, h = 800`, and its first frames at `t0`.
    fn started_floating(show_library: bool) -> (App, FakeWindow, egui::Context, Instant) {
        let mut cfg = Config {
            show_library,
            ..Default::default()
        };
        cfg.window.w = Some(880.0);
        cfg.window.h = Some(800.0);
        let t0 = Instant::now();
        let (mut app, _ports) = App::for_test(cfg, None);
        let monitor = Some(egui::vec2(1920.0, 1200.0));
        let (mut window, ctx) = FakeWindow::start(&mut app, monitor, None);
        window.run(&mut app, &ctx, t0);
        assert!(!app.window_settling());
        (app, window, ctx, t0)
    }

    #[test]
    fn a_tile_after_the_first_frame_is_not_saved() {
        for show_library in [true, false] {
            for at in [50, 1500] {
                let state = format!("library {show_library}, tile at {at} ms");
                let (mut app, mut window, ctx, t0) = started_floating(show_library);
                let saved = saved_all(&app);

                window.tiled = true;
                window.px = egui::vec2(1920.0, 1200.0);
                window.run(&mut app, &ctx, t0 + Duration::from_millis(at));
                settled(&mut app, &mut window, &ctx);
                assert_eq!(saved_all(&app), saved, "{state}");

                window.px = egui::vec2(1500.0, 1000.0);
                window.run(&mut app, &ctx, Instant::now());
                let w = if show_library { 1080.0 } else { 1500.0 };
                let chosen = [Some(w), Some(1000.0), None, None];
                assert_eq!(saved_all(&app), chosen, "{state}: resize");
            }
        }
    }

    #[test]
    fn a_drag_of_the_library_edge_in_the_first_2_s_is_saved() {
        let (mut app, mut window, ctx, t0) = started_floating(true);
        let at = |ms| t0 + Duration::from_millis(ms);
        // The window is 1300 points wide and the library's edge is at 880.
        drag_edge(&mut app, &mut window, &ctx, at(500), 881.0, 981.0);
        window.run(&mut app, &ctx, at(600));
        let dragged = [Some(981.0), Some(800.0), Some(319.0), None];
        assert_eq!(saved_all(&app), dragged);

        window.tiled = true;
        window.px = egui::vec2(1920.0, 1200.0);
        window.run(&mut app, &ctx, at(1500));
        settled(&mut app, &mut window, &ctx);
        assert_eq!(saved_all(&app), dragged, "after the tile");
    }

    #[test]
    fn only_the_users_size_is_saved_after_any_start() {
        use crate::shortcuts::Action::{ToggleEq, ToggleLibrary, TogglePlaylist};
        #[derive(Clone, Copy, Debug, PartialEq)]
        enum Start {
            Floating,
            TileInTheFirstFrame,
            TileAt(u64),
        }
        #[derive(Clone, Copy, Debug)]
        enum Act {
            Nothing,
            Zoom,
            Switch(crate::shortcuts::Action),
        }
        let starts = [
            Start::Floating,
            Start::TileInTheFirstFrame,
            Start::TileAt(50),
            Start::TileAt(1500),
        ];
        let acts = [
            Act::Nothing,
            Act::Zoom,
            Act::Switch(ToggleEq),
            Act::Switch(ToggleLibrary),
            Act::Switch(TogglePlaylist),
        ];
        let mut runs = Vec::new();
        for zoom in [1.0, 2.0] {
            for show_library in [true, false] {
                for start in starts {
                    runs.extend(acts.map(|act| (zoom, show_library, start, act)));
                }
            }
        }
        for (zoom, show_library, start, act) in runs {
            let state = format!("zoom {zoom}, library {show_library}, {start:?}, {act:?}");
            let mut cfg = Config {
                ui_scale: zoom,
                show_library,
                ..Default::default()
            };
            cfg.window.w = Some(880.0);
            cfg.window.h = Some(800.0);
            let t0 = Instant::now();
            let (mut app, _ports) = App::for_test(cfg, None);
            let saved = saved_all(&app);
            let monitor = Some(egui::vec2(3840.0, 2400.0));
            let tile = egui::vec2(1920.0, 1200.0) * zoom;
            let first = (start == Start::TileInTheFirstFrame).then_some(tile);
            let (mut window, ctx) = FakeWindow::start(&mut app, monitor, first);
            window.frame(&mut app, &ctx, t0, Vec::new());
            for ms in [50, 200, 1000, 1500, 1900] {
                if start == Start::TileAt(ms) {
                    window.tiled = true;
                    window.px = tile;
                }
                if ms == 200 {
                    match act {
                        Act::Nothing => {}
                        Act::Zoom => app.cfg.ui_scale = 3.0 - zoom,
                        Act::Switch(action) => app.dispatch(&ctx, action),
                    }
                }
                window.run(&mut app, &ctx, t0 + Duration::from_millis(ms));
                assert_eq!(saved_all(&app), saved, "{state}: at {ms} ms");
            }
            settled(&mut app, &mut window, &ctx);
            assert_eq!(saved_all(&app), saved, "{state}: settled");
            go_through(&mut app, &mut window, &ctx, &state);
            // No height is saved without the playlist.
            app.cfg.show_playlist = true;
            settled(&mut app, &mut window, &ctx);
            assert_eq!(saved_all(&app), saved, "{state}: playlist");

            window.px = egui::vec2(1500.0, 1000.0) * app.cfg.ui_scale;
            window.run(&mut app, &ctx, Instant::now());
            let w = if app.cfg.show_library { 1080.0 } else { 1500.0 };
            let chosen = [Some(w), Some(1000.0), None, None];
            assert_eq!(saved_all(&app), chosen, "{state}: resize");
        }
    }

    #[test]
    fn the_start_hold_ends_after_2_s() {
        let (mut app, mut window, ctx, t0) = started_floating(true);
        let end = app.start_hold.unwrap();
        assert!(end >= t0 + Duration::from_secs(2));
        assert!(end <= Instant::now() + Duration::from_secs(2));
        let saved = saved_all(&app);

        window.px = egui::vec2(1400.0, 900.0);
        window.run(&mut app, &ctx, end - Duration::from_millis(1));
        window.run(&mut app, &ctx, end);
        assert_eq!(saved_all(&app), saved, "just before the end");

        window.px = egui::vec2(1500.0, 1000.0);
        window.run(&mut app, &ctx, end);
        let chosen = [Some(1080.0), Some(1000.0), None, None];
        assert_eq!(saved_all(&app), chosen, "at the end");
    }

    #[test]
    fn zoom_settles_on_size_or_deadline() {
        let t0 = Instant::now();
        let dl = t0 + Duration::from_secs(2);
        let want = egui::vec2(275.0, 400.0);
        assert!(!zoom_settled(egui::vec2(550.0, 800.0), want, t0, dl));
        assert!(!zoom_settled(egui::vec2(275.0, 403.0), want, t0, dl));
        assert!(zoom_settled(egui::vec2(276.5, 398.5), want, t0, dl));
        assert!(zoom_settled(egui::vec2(550.0, 800.0), want, dl, dl));
    }

    fn list(name: &str, n: usize) -> Playlist {
        let mut p = Playlist::new(name);
        p.add((0..n).map(|i| Track::from_path(PathBuf::from(format!("/m/{i}.mp3")))));
        p
    }

    #[test]
    fn session_skips_foreign_position() {
        let mut p = list("a", 2);
        p.current = Some(1);
        let k = |p: &Playlist, now: &str| {
            session_keys(true, Some(p), Some(Path::new(now)), Some(5000)).unwrap()
        };
        let s = k(&p, "/m/0.mp3");
        assert_eq!((s.track_index, s.position_ms), (Some(1), None));
        assert_eq!(k(&p, "/m/1.mp3").position_ms, Some(5000));
        p.current = None;
        assert_eq!(k(&p, "/m/1.mp3").position_ms, None);
    }

    #[test]
    fn session_untouched_without_db() {
        let p = list("a", 2);
        assert_eq!(session_keys(false, Some(&p), None, None), None);
    }

    #[test]
    fn a_position_outlives_a_file_that_does_not_open() {
        let mut cfg = Config::default();
        cfg.video.enabled = false;
        cfg.last_position_ms = Some(90_000);
        let (mut app, _ports) = App::for_test(cfg, Some(db::open_memory().unwrap()));
        app.playlists = vec![list("a", 2)];
        app.playlists[0].set_current(1);
        app.restore_last_track();
        app.save_now();
        assert_eq!(app.cfg.last_position_ms, Some(90_000), "opening");
        app.on_load_failed(Path::new("/m/1.mp3"), "gone".into(), false);
        app.save_now();
        app.save_now();
        assert_eq!(app.cfg.last_position_ms, Some(90_000), "after failure");
        app.playlists[0].set_current(0);
        app.save_now();
        assert_eq!(app.cfg.last_position_ms, None, "another row");
        app.play_index(0, 1);
        app.on_track_started(app.video_track_info(Path::new("/m/1.mp3")), false);
        app.set_state(PlayerState::Playing);
        app.save_now();
        assert_eq!(app.cfg.last_position_ms, Some(0), "playing");
        app.set_state(PlayerState::Stopped);
        app.save_now();
        assert_eq!(app.cfg.last_position_ms, None, "stopped");
    }

    #[test]
    fn restore_unknown_list_sets_no_current() {
        let ls = [list("a", 3), list("b", 3)];
        assert_eq!(restore_point(&ls, Some("b"), Some(2)), (1, Some(2)));
        assert_eq!(restore_point(&ls, Some("gone"), Some(2)), (0, None));
        assert_eq!(restore_point(&ls, Some("a"), Some(7)), (0, None));
        assert_eq!(restore_point(&ls, None, Some(1)), (0, None));
    }

    #[test]
    fn failed_save_stays_dirty_and_retries() {
        let mut ls = [list("a", 1), list("b", 1)];
        ls[0].dirty = true;
        ls[1].dirty = true;
        let mut calls = Vec::new();
        let (saved, err) = save_dirty(&mut ls, |_, i| {
            calls.push(i);
            if i == 0 { Err("busy") } else { Ok(()) }
        });
        assert!(saved);
        assert!(err.unwrap().contains("busy"));
        assert!(ls[0].dirty && !ls[1].dirty);
        let mut calls2 = Vec::new();
        let (saved, err) = save_dirty(&mut ls, |_, i| {
            calls2.push(i);
            Ok::<(), String>(())
        });
        assert_eq!((saved, err), (true, None));
        assert!(!ls[0].dirty && !ls[1].dirty);
        // List 0 is tried again after list 1 was saved, and no more once nothing is.
        assert_eq!(calls, [0, 1, 0]);
        assert_eq!(calls2, [0]);
    }

    #[test]
    fn failure_toast_once_until_success() {
        let mut failed = false;
        let e = || Some("x".to_string());
        assert!(failure_toast(&mut failed, e(), false).is_some());
        assert!(failure_toast(&mut failed, e(), false).is_none());
        assert!(failure_toast(&mut failed, None, false).is_none());
        assert!(failed);
        assert!(failure_toast(&mut failed, None, true).is_none());
        assert!(!failed);
        assert!(failure_toast(&mut failed, e(), false).is_some());
    }

    #[test]
    fn resume_source_rules() {
        assert_eq!(resume_source(true, PlayerState::Paused, 2, 0), (2, true));
        assert_eq!(resume_source(true, PlayerState::Stopped, 2, 0), (2, false));
        assert_eq!(resume_source(false, PlayerState::Playing, 2, 0), (0, false));
    }

    #[test]
    fn failed_playlist_load_saves_nothing() {
        let mut conn = db::open_memory().unwrap();
        conn.execute(
            "INSERT INTO playlists(name, position) VALUES (X'ff', 0)",
            [],
        )
        .unwrap();
        let mut s = load_session(Some(&conn));
        assert!(!s.playlists_writable);
        let errs = s.errors.join("\n");
        assert!(errs.contains("Playlists could not be loaded"), "{errs}");
        assert_eq!(s.playlists.len(), 1);
        for p in &mut s.playlists {
            p.dirty = true;
        }
        let saved = save_lists(Some(&mut conn), s.playlists_writable, &mut s.playlists);
        assert_eq!(saved, (false, None));
        let rows: i64 = conn
            .query_row("SELECT COUNT(*) FROM playlists", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 1);
        assert_eq!(session_keys(false, s.playlists.first(), None, None), None);
    }

    #[test]
    fn failed_track_load_reports_and_rescans() {
        let conn = db::open_memory().unwrap();
        conn.execute(
            "INSERT INTO tracks(path, mtime, size, duration_ms) VALUES ('/a.mp3', 0, 0, 'x')",
            [],
        )
        .unwrap();
        assert!(db::load_tracks(&conn).is_err());
        let s = load_session(Some(&conn));
        assert!(
            s.errors
                .iter()
                .any(|e| e.contains("Library could not be loaded")),
            "{:?}",
            s.errors
        );
        assert!(s.library.is_empty());
        assert!(s.playlists_writable);
        assert!(needs_rescan(&s.library, Vec::new));
    }

    #[test]
    fn writable_session_saves() {
        let mut conn = db::open_memory().unwrap();
        let mut s = load_session(Some(&conn));
        assert!(s.playlists_writable);
        assert_eq!(s.playlists.len(), 1);
        assert!(s.errors.is_empty());
        s.playlists[0].dirty = true;
        let saved = save_lists(Some(&mut conn), s.playlists_writable, &mut s.playlists);
        assert_eq!(saved, (true, None));
        let rows: i64 = conn
            .query_row("SELECT COUNT(*) FROM playlists", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 1);
    }

    #[test]
    fn interrupted_save_loads_no_defaults() {
        let dir = test_dir("persist-interrupted");
        let cfg = dir.join("config.toml");
        let tmp = dir.join(".config.toml.1.0.tmp");
        let presets = dir.join("eq_presets.toml");
        std::fs::write(&cfg, "").unwrap();
        std::fs::write(&tmp, "library_roots = [").unwrap();
        std::fs::write(&presets, "").unwrap();

        let (loaded, cfg_err) = Config::load_from(&cfg);
        assert!(loaded.library_roots.is_empty());
        assert!(cfg_err.is_some());

        let (loaded, preset_err) = load_user_from(&presets);
        assert!(loaded.is_empty());
        assert!(preset_err.is_some());

        assert!(dir.join("config.toml.broken").exists());
        assert!(dir.join("eq_presets.toml.broken").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn failed_save_keeps_every_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = test_dir("persist-failed-save");
        let cfg = dir.join("config.toml");
        let presets = dir.join("eq_presets.toml");
        let list = dir.join("list.m3u");
        let old_cfg = "volume = 0.5\n";
        let old_presets = "[[preset]]\nname = \"old\"\nbands = [0,0,0,0,0,0,0,0,0,0]\n";
        let old_list = "#EXTM3U\nold.mp3\n";
        std::fs::write(&cfg, old_cfg).unwrap();
        std::fs::write(&presets, old_presets).unwrap();
        std::fs::write(&list, old_list).unwrap();

        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        if std::fs::File::create(dir.join("probe")).is_ok() {
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        let p = Preset {
            name: "new".to_string(),
            preamp: 0.0,
            bands: [0.0; BANDS],
        };
        let cfg_res = Config::default().save_to(&cfg);
        let preset_res = save_user_to(&presets, &[p]);
        let list_res = m3u::write(&list, &[Track::from_path(PathBuf::from("/new.mp3"))]);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();

        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        let cfg_now = std::fs::read_to_string(&cfg).unwrap();
        let presets_now = std::fs::read_to_string(&presets).unwrap();
        let list_now = std::fs::read_to_string(&list).unwrap();
        let _ = std::fs::remove_dir_all(&dir);

        assert!(cfg_res.is_err());
        assert!(preset_res.is_err());
        assert!(list_res.is_err());
        assert_eq!(cfg_now, old_cfg);
        assert_eq!(presets_now, old_presets);
        assert_eq!(list_now, old_list);
        assert_eq!(names, ["config.toml", "eq_presets.toml", "list.m3u"]);
    }

    #[test]
    fn failed_db_load_never_saves_session() {
        let mut conn = db::open_memory().unwrap();
        conn.execute(
            "INSERT INTO playlists(name, position) VALUES (X'ff', 0)",
            [],
        )
        .unwrap();
        let mut s = load_session(Some(&conn));
        let mut new_list = Playlist::new("New");
        new_list.dirty = true;
        s.playlists.push(new_list);
        for p in &mut s.playlists {
            p.dirty = true;
        }
        let saved = save_lists(Some(&mut conn), s.playlists_writable, &mut s.playlists);
        assert_eq!(saved, (false, None));
        let rows: i64 = conn
            .query_row("SELECT COUNT(*) FROM playlists", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 1);
        assert!(s.playlists.iter().all(|p| p.dirty));
        let db_open = true;
        assert_eq!(
            session_keys(
                db_open && s.playlists_writable,
                s.playlists.first(),
                None,
                None
            ),
            None
        );
    }
}
