//! Library browser: search, rescan, and the view trees.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use egui::{Align2, FontId, RichText, Sense, Ui, pos2, vec2};

use super::settings::Section;
use super::widgets;
use crate::app::{Act, App, TreeKey};
use crate::config::{Config, LibraryView, TrackSort};
use crate::library::views::{self, Node};
use crate::library::{PlayStat, Track, format_duration};
use crate::playlist::ClickMods;
use crate::shortcuts::Action;
use crate::theme::{RowState, Theme};
use crate::ui::key_menu::{KeyMenu, entry};
use crate::ui::library_select::{Key, Selection};
use crate::ui::playlist_panel::{RowClick, row_click};
use crate::ui::search;

/// One node of the flattened view tree.
struct Group {
    id: String,
    label: String,
    depth: usize,
    /// Child groups, as indices into `Cache::groups`, in display order.
    children: Vec<usize>,
    tracks: Vec<usize>,
}

/// What `refresh` built the cache from; equal key means nothing to do.
#[derive(Debug, PartialEq, Eq)]
struct Built {
    generation: u64,
    query: String,
    view: LibraryView,
    sort: TrackSort,
    desc: bool,
    roots: Vec<PathBuf>,
    /// The statistics generation, only for a view that depends on plays.
    plays_gen: Option<u64>,
}

impl Built {
    /// Compares against borrowed inputs, so a no-op frame allocates nothing.
    fn same(&self, generation: u64, query: &str, spec: &Spec) -> bool {
        self.generation == generation
            && self.query == query
            && self.view == spec.view
            && self.sort == spec.sort
            && self.desc == spec.desc
            && self.roots == spec.roots
            && self.plays_gen == spec.used_plays_gen()
    }
}

#[derive(Default)]
pub struct Cache {
    /// Library generation `hay` was built for.
    generation: Option<u64>,
    /// Paths of that library, in its order: what the track keys of `sel` index.
    paths: Vec<PathBuf>,
    /// Lowercased search text per track index; built on the first search.
    hay: Vec<String>,
    /// Key of the tree currently in `groups`/`top`/`loose`.
    built: Option<Built>,
    pub matches: usize,
    /// Tracks the view holds before the search.
    total: usize,
    groups: Vec<Group>,
    /// The ids of `groups`.
    ids: HashSet<String>,
    /// Views whose group keys in `sel` were checked against the library of `generation`.
    judged: HashSet<LibraryView>,
    /// Top-level groups, as indices into `groups`.
    top: Vec<usize>,
    /// Tracks listed outside every group (Track list), library indices.
    loose: Vec<usize>,
    /// Library indices the current build shows, ascending.
    keep: Vec<usize>,
    /// Expanded group headers, by node id.
    open: HashSet<String>,
    /// Visible lines as of the last build; valid while `lines_for` is `Some`.
    lines: Vec<Line>,
    /// `searching` flag `lines` was built for; `None` = stale.
    lines_for: Option<bool>,
    /// Selected rows; a new library generation keeps those of the tracks still there.
    pub sel: Selection,
    /// Rows that fit in the tree view; written by `tree` each frame.
    pub page_rows: usize,
    /// Scroll the tree to this line on the next frame.
    scroll_to: Option<usize>,
    /// Scroll offset and height of the tree as last shown.
    view: Option<(f32, f32)>,
}

/// What the view is built from besides library and query: the view settings of the config
/// and the play statistics.
#[derive(Debug, Clone, Copy, Default)]
pub struct Spec<'a> {
    pub view: LibraryView,
    pub sort: TrackSort,
    pub desc: bool,
    /// Raw `cfg.library_roots`, not expanded.
    pub roots: &'a [PathBuf],
    /// `None`: nothing was played.
    pub plays: Option<&'a HashMap<PathBuf, PlayStat>>,
    /// Grows with each change of `plays`.
    pub plays_gen: u64,
}

impl<'a> Spec<'a> {
    pub fn from_cfg(
        cfg: &'a Config,
        plays: &'a HashMap<PathBuf, PlayStat>,
        plays_gen: u64,
    ) -> Self {
        Self {
            view: cfg.library_view,
            sort: cfg.library_sort,
            desc: cfg.library_sort_desc,
            roots: &cfg.library_roots,
            plays: Some(plays),
            plays_gen,
        }
    }

    /// The statistics generation the tree depends on.
    fn used_plays_gen(&self) -> Option<u64> {
        self.view.uses_plays().then_some(self.plays_gen)
    }
}

fn haystack(t: &Track) -> String {
    format!(
        "{} {} {} {} {}",
        t.artist.as_deref().unwrap_or(""),
        t.album_artist.as_deref().unwrap_or(""),
        t.album.as_deref().unwrap_or(""),
        t.display_title(),
        t.genre.as_deref().unwrap_or("")
    )
    .to_lowercase()
}

/// Rebuilds the view when the library, the query or a setting of `Spec` changes, and, in a
/// view that depends on plays, the statistics generation.
pub fn refresh(cache: &mut Cache, library: &[Track], generation: u64, query: &str, spec: &Spec) {
    if cache
        .built
        .as_ref()
        .is_some_and(|key| key.same(generation, query, spec))
    {
        return;
    }
    if cache.generation != Some(generation) {
        cache.generation = Some(generation);
        cache.hay.clear();
        cache.judged.clear();
        let new: HashMap<&Path, usize> = library
            .iter()
            .enumerate()
            .map(|(i, t)| (t.path.as_path(), i))
            .collect();
        cache
            .sel
            .remap(|i| new.get(cache.paths.get(i)?.as_path()).copied());
        cache.paths = library.iter().map(|t| t.path.clone()).collect();
    }
    let terms = search::terms(query);
    // A new view opens at its top, not on a new play. For an old view this drops the request
    // of an empty new one, which was never drawn.
    if cache.built.as_ref().is_some_and(|b| b.view != spec.view) {
        cache.scroll_to = spec.view.is_ranked().then_some(0);
    }
    // New search words open at the first line; a space added or removed is no word.
    if cache
        .built
        .as_ref()
        .is_some_and(|b| search::terms(&b.query) != terms)
    {
        cache.scroll_to = Some(0);
    }
    if !terms.is_empty() && cache.hay.is_empty() {
        cache.hay = library.iter().map(haystack).collect();
    }
    // The view's limit comes first: the search looks inside the view.
    let all = views::members(spec.view, library, spec.plays);
    cache.total = all.len();
    let mut keep: Vec<usize> = if terms.is_empty() {
        all
    } else {
        all.into_iter()
            .filter(|&i| search::matches(&terms, &cache.hay[i]))
            .collect()
    };
    cache.matches = keep.len();
    let roots = crate::app::expand_roots(spec.roots);
    let mut tree = views::build(spec.view, library, &keep, &roots);
    if spec.view == LibraryView::TrackList {
        tree.loose = views::sort_tracks(library, &keep, spec.sort, spec.desc);
    }
    let mut groups = Vec::new();
    let mut top = Vec::new();
    flatten(&tree.nodes, 0, &mut groups, &mut top);
    cache.ids = groups.iter().map(|g| g.id.clone()).collect();
    cache.groups = groups;
    // A group that left the library leaves the selection. One the search hides stays, so
    // under a search the tree of the whole library is asked.
    if cache.judged.insert(spec.view) && cache.sel.has_groups(spec.view) {
        if terms.is_empty() {
            cache
                .sel
                .retain_groups(spec.view, |id| cache.ids.contains(id));
        } else {
            let all = views::members(spec.view, library, spec.plays);
            let whole = views::build(spec.view, library, &all, &roots);
            let mut ids = HashSet::new();
            node_ids(&whole.nodes, &mut ids);
            cache.sel.retain_groups(spec.view, |id| ids.contains(id));
        }
    }
    cache.top = top;
    cache.loose = tree.loose;
    // The tree has the view's order; `resolves` searches `keep` by halves.
    keep.sort_unstable();
    cache.keep = keep;
    cache.built = Some(Built {
        generation,
        query: query.to_string(),
        view: spec.view,
        sort: spec.sort,
        desc: spec.desc,
        roots: spec.roots.to_vec(),
        plays_gen: spec.used_plays_gen(),
    });
    cache.lines_for = None;
}

impl Cache {
    /// Applies one tree key to the panel cache after bringing the cache up to date with the
    /// current library: a rescan or a finished download replaces `library` earlier in the same
    /// frame, and until `show` refreshes it the cache still holds the previous generation's
    /// tree and indices. `refresh` is a no-op while the cache is current.
    pub fn key_fresh(
        &mut self,
        library: &[Track],
        generation: u64,
        query: &str,
        spec: &Spec,
        k: TreeKey,
    ) -> Option<Act> {
        refresh(self, library, generation, query, spec);
        key(self, !query.trim().is_empty(), k)
    }

    /// Opens or closes the group under the cursor; false when the cursor is on no visible
    /// group line.
    pub fn open_fresh(
        &mut self,
        library: &[Track],
        generation: u64,
        query: &str,
        spec: &Spec,
        open: bool,
    ) -> bool {
        refresh(self, library, generation, query, spec);
        let searching = !query.trim().is_empty();
        let keys = self.line_keys(searching);
        let Some(pos) = self.sel.cursor_pos(&keys) else {
            return false;
        };
        let Row::Group(i) = self.lines(searching)[pos].row else {
            return false;
        };
        let is_open = self.is_open(&self.groups[i], searching);
        if is_open != open {
            self.toggle(Row::Group(i), searching);
        }
        self.scroll_to = Some(pos);
        true
    }
}

fn node_ids<'a>(nodes: &'a [Node], out: &mut HashSet<&'a str>) {
    for node in nodes {
        out.insert(&node.id);
        node_ids(&node.children, out);
    }
}

/// Pushes `nodes` into the arena in pre-order, filling `out` with their indices.
fn flatten(nodes: &[Node], depth: usize, groups: &mut Vec<Group>, out: &mut Vec<usize>) {
    for node in nodes {
        let i = groups.len();
        groups.push(Group {
            id: node.id.clone(),
            label: node.label.clone(),
            depth,
            children: Vec::new(),
            tracks: node.tracks.clone(),
        });
        out.push(i);
        let mut children = Vec::new();
        flatten(&node.children, depth + 1, groups, &mut children);
        groups[i].children = children;
    }
}

/// Applies one tree key to the cache; Add/Enqueue return the selection's tracks (C8 order).
pub fn key(cache: &mut Cache, searching: bool, k: TreeKey) -> Option<Act> {
    match k {
        TreeKey::Cursor(mv, extend) => {
            let keys = cache.line_keys(searching);
            if let Some(t) = mv.target(cache.sel.cursor_pos(&keys), keys.len(), cache.page_rows) {
                cache.sel.set_cursor(&keys, t, extend);
                cache.scroll_to = Some(t);
            }
            None
        }
        TreeKey::SelectAll => {
            let keys = cache.line_keys(searching);
            cache.sel.select_all(&keys);
            None
        }
        TreeKey::Add | TreeKey::Enqueue => {
            let v = cache.sel.tracks(cache);
            if v.is_empty() {
                None
            } else if matches!(k, TreeKey::Add) {
                Some(Act::Add(v))
            } else {
                Some(Act::Enqueue(v))
            }
        }
        TreeKey::Ignore => None,
    }
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let theme = app.theme.clone();
    let mut new_view: Option<LibraryView> = None;
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("LIBRARY")
                .monospace()
                .color(theme.text_bright),
        );
        // The view box gets what the buttons leave. "Measure loudness" is there only when the
        // box keeps its width beside both.
        let gap = ui.spacing().item_spacing.x;
        let mut room = ui.available_width() - button_width(ui, "Rescan") - gap;
        let beside = room - button_width(ui, MEASURE) - gap;
        let measure = beside >= ui.spacing().combo_width;
        if measure {
            room = beside;
        }
        if let Some(v) = view_combo(ui, app.cfg.library_view, room) {
            new_view = Some(v);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let scanning = app.scan_progress.is_some();
            if ui
                .add_enabled(!scanning, egui::Button::new("Rescan"))
                .on_hover_text(rescan_tip(&app.cfg.library_roots))
                .clicked()
            {
                app.rescan();
            }
            if measure {
                measure_button(app, ui);
            }
        });
    });
    if let Some(v) = new_view {
        app.update_cfg(|c| c.library_view = v);
    }
    if let Some((done, total)) = app.scan_progress {
        let f = if total == 0 {
            0.0
        } else {
            done as f32 / total as f32
        };
        ui.add(
            egui::ProgressBar::new(f)
                .text(format!("Scanning {done}/{total}"))
                .desired_height(14.0),
        );
    }
    if let Some(run) = &app.loudness {
        let (done, total) = run.progress;
        let cancelling = run.cancelling;
        let mut cancel = false;
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                cancel = ui
                    .add_enabled(!cancelling, egui::Button::new("Cancel"))
                    .clicked();
                ui.add(
                    egui::ProgressBar::new(done as f32 / total.max(1) as f32)
                        .text(format!("Measuring {done}/{total}"))
                        .desired_height(14.0),
                );
            });
        });
        if cancel {
            app.cancel_loudness();
        }
    }
    let resp = ui.add(
        egui::TextEdit::singleline(&mut app.ui.library_search)
            .hint_text("Search artist, album, title…")
            .desired_width(f32::INFINITY),
    );
    if std::mem::take(&mut app.ui.library_search_focus) {
        resp.request_focus();
    }

    refresh(
        &mut app.ui.library_cache,
        &app.library,
        app.library_gen,
        &app.ui.library_search,
        &Spec::from_cfg(&app.cfg, &app.play_stats, app.play_stats_gen),
    );
    let searching = !app.ui.library_search.trim().is_empty();
    // The focus first: this panel is drawn before the playlist and must not take its request.
    let ask = app.ui.library_focus && app.ui.key_menu.take_ask();
    let mut act: Option<Act> = None;

    // Fixed-height status row: its height must not depend on the match count.
    const STATUS_H: f32 = 18.0;
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), STATUS_H),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            let total = app.ui.library_cache.total;
            let n = app.ui.library_cache.matches;
            let text = if searching {
                format!("{n} of {total} shown")
            } else {
                widgets::tracks(total)
            };
            ui.label(RichText::new(text).small().color(theme.text_dim));
            let can_add = searching && n > 0;
            if ui
                .add_enabled(can_add, egui::Button::new("Add all shown").small())
                .clicked()
            {
                act = Some(Act::Add(app.ui.library_cache.shown()));
            }
        },
    );
    ui.separator();

    if app.cfg.library_view == LibraryView::TrackList {
        let mut clicked: Option<TrackSort> = None;
        ui.horizontal_wrapped(|ui| {
            for s in TrackSort::ALL {
                let active = app.cfg.library_sort == s;
                let text = if active {
                    format!(
                        "{} {}",
                        s.label(),
                        if app.cfg.library_sort_desc {
                            "↓"
                        } else {
                            "↑"
                        }
                    )
                } else {
                    s.label().to_string()
                };
                if widgets::steady_selectable(ui, active, RichText::new(text).small()).clicked() {
                    clicked = Some(s);
                }
            }
        });
        if let Some(s) = clicked {
            let (sort, desc) = next_sort((app.cfg.library_sort, app.cfg.library_sort_desc), s);
            app.update_cfg(|c| {
                c.library_sort = sort;
                c.library_sort_desc = desc;
            });
        }
    }

    let shown_hint = hint_for(
        app.library.len(),
        !app.cfg.library_roots.is_empty(),
        app.scan_progress.is_some(),
        searching,
        app.ui.library_cache.matches,
        app.cfg.library_view,
        app.ui.library_cache.total,
    );
    let mut hint_act: Option<HintAct> = None;
    let h = ui.available_height();
    ui.allocate_ui(vec2(ui.available_width(), h), |ui| match shown_hint {
        Some(which) => hint_act = hint(ui, which, &theme),
        // The first scan: the progress bar above says all there is to say.
        None if app.library.is_empty() => {}
        None => {
            if let Some(a) = tree(
                ui,
                &mut app.ui.library_cache,
                &app.library,
                searching,
                &theme,
                &mut app.ui.key_menu,
                ask,
            ) {
                act = Some(a);
            }
        }
    });

    if let Some(a) = act {
        app.apply_library_act(a);
    }
    match hint_act {
        Some(HintAct::Rescan) => app.rescan(),
        Some(HintAct::Folders) => app.open_settings_at(Section::Library),
        Some(HintAct::ClearSearch) => {
            app.ui.library_search.clear();
            app.ui.library_search_focus = true;
        }
        None => {}
    }
}

/// The tooltip of the header's Rescan button: the folders it scans.
fn rescan_tip(roots: &[PathBuf]) -> String {
    if roots.is_empty() {
        return "No music folders yet".to_owned();
    }
    let folders: Vec<String> = roots.iter().map(|p| p.display().to_string()).collect();
    folders.join("\n")
}

/// What the panel shows in the place of a tree that would be empty.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
// Each says what is missing.
#[allow(clippy::enum_variant_names)]
enum Hint {
    NoFolders,
    NoTracks,
    NoMatch,
    NothingPlayed,
    AllPlayed,
    NoDates,
}

/// The button pressed under a hint.
#[derive(Clone, Copy)]
enum HintAct {
    Rescan,
    Folders,
    ClearSearch,
}

/// The hint for `view`, which holds `total` of a library of `tracks` tracks; `None` while the
/// tree, or the first scan, has something to show.
fn hint_for(
    tracks: usize,
    folders: bool,
    scanning: bool,
    searching: bool,
    matches: usize,
    view: LibraryView,
    total: usize,
) -> Option<Hint> {
    if tracks > 0 {
        if searching && matches == 0 {
            return Some(Hint::NoMatch);
        }
        return if total == 0 { empty_hint(view) } else { None };
    }
    if scanning {
        None
    } else if folders {
        Some(Hint::NoTracks)
    } else {
        Some(Hint::NoFolders)
    }
}

/// Why `view` holds no track of a library that has some; an old view holds them all.
fn empty_hint(view: LibraryView) -> Option<Hint> {
    match view {
        LibraryView::ArtistAlbum
        | LibraryView::AlbumList
        | LibraryView::FolderTree
        | LibraryView::TrackList
        | LibraryView::GenreArtistAlbum => None,
        LibraryView::RecentlyAdded => Some(Hint::NoDates),
        LibraryView::RecentlyPlayed | LibraryView::MostPlayed => Some(Hint::NothingPlayed),
        LibraryView::NeverPlayed => Some(Hint::AllPlayed),
    }
}

/// Paints `which` with its buttons, scrolled when the panel is low; returns the pressed one.
fn hint(ui: &mut Ui, which: Hint, theme: &Theme) -> Option<HintAct> {
    let (text, buttons): (&str, &[(&str, HintAct)]) = match which {
        Hint::NoFolders => (
            "No music folders yet. Add one, and its music shows here.",
            &[("Add music folder…", HintAct::Folders)],
        ),
        Hint::NoTracks => (
            "No tracks found in your music folders. If a folder is on a drive that is not \
             connected, connect it, then rescan.",
            &[
                ("Rescan", HintAct::Rescan),
                ("Music folders…", HintAct::Folders),
            ],
        ),
        Hint::NoMatch => (
            "Nothing matches.",
            &[("Clear search", HintAct::ClearSearch)],
        ),
        Hint::NothingPlayed => (
            "Nothing played yet. A track shows here once half of it, at most 4 minutes, was \
             heard.",
            &[],
        ),
        Hint::AllPlayed => ("Every track in the library was played.", &[]),
        Hint::NoDates => (
            "No track has a known date yet. A rescan adds them.",
            &[("Rescan", HintAct::Rescan)],
        ),
    };
    let color = Theme::readable(theme.text_dim, theme.bg, Theme::TEXT_CONTRAST);
    let mut pressed = None;
    egui::ScrollArea::vertical()
        .id_salt("library-hint")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let margin = egui::Frame::NONE.inner_margin(egui::Margin::symmetric(8, 4));
            margin.show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add(egui::Label::new(RichText::new(text).color(color)).wrap());
                    for &(label, act) in buttons {
                        if ui.button(label).clicked() {
                            pressed = Some(act);
                        }
                    }
                });
            });
        });
    pressed
}

/// View picker, at most `room` points wide: a longer label is cut with an ellipsis. Returns the
/// view when another one was clicked.
fn view_combo(ui: &mut Ui, current: LibraryView, room: f32) -> Option<LibraryView> {
    let mut picked = None;
    ui.scope(|ui| {
        ui.set_max_width(room);
        egui::ComboBox::from_id_salt("library-view")
            .selected_text(current.label())
            .width(ui.spacing().combo_width.min(room))
            .truncate()
            .show_ui(ui, |ui| {
                for view in LibraryView::ALL {
                    if widgets::steady_selectable(ui, view == current, view.label()).clicked()
                        && view != current
                    {
                        picked = Some(view);
                    }
                }
            });
    });
    picked
}

const MEASURE: &str = "Measure loudness";

/// The button that starts a measurement, here and in Settings.
pub(super) fn measure_button(app: &mut App, ui: &mut Ui) {
    let on = app.loudness.is_none() && app.can_measure();
    if ui
        .add_enabled(on, egui::Button::new(MEASURE))
        .on_hover_text(
            "Measures library tracks without ReplayGain tags and keeps the gain in the library. \
             The files are not changed.",
        )
        .clicked()
    {
        app.start_loudness();
    }
}

/// The width a header button labelled `label` takes.
fn button_width(ui: &Ui, label: &str) -> f32 {
    let text = egui::WidgetText::from(label).into_galley(
        ui,
        Some(egui::TextWrapMode::Extend),
        f32::INFINITY,
        egui::TextStyle::Button,
    );
    text.size().x + 2.0 * ui.spacing().button_padding.x
}

/// Same column flips the direction; another column starts ascending.
fn next_sort(cur: (TrackSort, bool), clicked: TrackSort) -> (TrackSort, bool) {
    if cur.0 == clicked {
        (clicked, !cur.1)
    } else {
        (clicked, false)
    }
}

/// One drawn line: a row and its indent level (0 = top level).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Line {
    pub row: Row,
    pub depth: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Row {
    /// Index into the cache's group arena (pre-order flattening of the view tree).
    Group(usize),
    /// Library track index.
    Track(usize),
}

const ROW_H: f32 = 18.0;
const INDENT: f32 = 14.0;

impl Cache {
    /// Searches small enough hold groups at `depth` open regardless of the sets.
    fn forced(&self, depth: usize, searching: bool) -> bool {
        if !searching {
            return false;
        }
        if depth == 0 {
            self.matches <= 200
        } else {
            self.matches <= 60
        }
    }

    fn is_open(&self, group: &Group, searching: bool) -> bool {
        self.forced(group.depth, searching) || self.open.contains(&group.id)
    }

    /// Opens or closes a group; no change while a search holds it open.
    pub fn toggle(&mut self, row: Row, searching: bool) {
        let Row::Group(i) = row else {
            return;
        };
        let (id, depth) = {
            let group = &self.groups[i];
            (group.id.clone(), group.depth)
        };
        if self.forced(depth, searching) {
            return;
        }
        if !self.open.remove(&id) {
            self.open.insert(id);
        }
        self.lines_for = None;
    }

    /// Visible lines, rebuilt when stale.
    pub fn lines(&mut self, searching: bool) -> &[Line] {
        if self.lines_for != Some(searching) {
            self.lines = self.build_lines(searching);
            self.lines_for = Some(searching);
        }
        &self.lines
    }

    fn build_lines(&self, searching: bool) -> Vec<Line> {
        let mut lines = Vec::new();
        for &i in &self.top {
            self.group_lines(i, searching, &mut lines);
        }
        for &i in &self.loose {
            lines.push(Line {
                row: Row::Track(i),
                depth: 0,
            });
        }
        lines
    }

    fn group_lines(&self, i: usize, searching: bool, lines: &mut Vec<Line>) {
        let group = &self.groups[i];
        lines.push(Line {
            row: Row::Group(i),
            depth: group.depth,
        });
        if !self.is_open(group, searching) {
            return;
        }
        for &child in &group.children {
            self.group_lines(child, searching, lines);
        }
        for &t in &group.tracks {
            lines.push(Line {
                row: Row::Track(t),
                depth: group.depth + 1,
            });
        }
    }

    /// Every track under `row` in display order, regardless of open state.
    pub fn row_tracks(&self, row: Row) -> Vec<usize> {
        match row {
            Row::Track(t) => vec![t],
            Row::Group(i) => {
                let mut out = Vec::new();
                self.collect_group(i, &mut out);
                out
            }
        }
    }

    fn collect_group(&self, i: usize, out: &mut Vec<usize>) {
        let group = &self.groups[i];
        for &child in &group.children {
            self.collect_group(child, out);
        }
        out.extend_from_slice(&group.tracks);
    }

    /// Every kept track in display order, regardless of open state.
    pub fn shown(&self) -> Vec<usize> {
        let mut out = Vec::new();
        for &i in &self.top {
            self.collect_group(i, &mut out);
        }
        out.extend_from_slice(&self.loose);
        out
    }

    /// The view the current tree was built for.
    fn built_view(&self) -> LibraryView {
        self.built.as_ref().map(|b| b.view).unwrap_or_default()
    }

    /// Stable key of a drawn row (C7 group id or library index). The view is
    /// part of a group key: node ids are unique within one tree, not across
    /// views, and a selection survives a view switch.
    pub fn key(&self, row: Row) -> Key {
        match row {
            Row::Group(i) => Key::Group(self.built_view(), self.groups[i].id.clone()),
            Row::Track(i) => Key::Track(i),
        }
    }

    /// Whether `k` names a row of the current tree. A key from another view,
    /// or one hidden by the search, does not resolve.
    pub(crate) fn resolves(&self, k: &Key) -> bool {
        match k {
            Key::Group(view, id) => *view == self.built_view() && self.ids.contains(id),
            Key::Track(i) => self.keep.binary_search(i).is_ok(),
        }
    }

    /// Every row in display order, as if every group were open.
    pub fn all_rows(&self) -> Vec<Row> {
        let mut out = Vec::new();
        for &i in &self.top {
            self.collect_rows(i, &mut out);
        }
        out.extend(self.loose.iter().map(|&i| Row::Track(i)));
        out
    }

    fn collect_rows(&self, i: usize, out: &mut Vec<Row>) {
        let group = &self.groups[i];
        out.push(Row::Group(i));
        for &child in &group.children {
            self.collect_rows(child, out);
        }
        out.extend(group.tracks.iter().map(|&t| Row::Track(t)));
    }

    /// Keys of the visible lines, in the same order as `lines`.
    pub fn line_keys(&mut self, searching: bool) -> Vec<Key> {
        let rows: Vec<Row> = self.lines(searching).iter().map(|line| line.row).collect();
        rows.into_iter().map(|row| self.key(row)).collect()
    }
}

/// Scroll offset that brings `line` into a view of `(offset, height)`: the
/// nearest edge, so stepping row by row does not jump. `None` when it is
/// already fully visible; a NaN offset (no view stored yet) always scrolls.
fn nearest_offset(line: usize, (top, h): (f32, f32)) -> Option<f32> {
    let y = line as f32 * ROW_H;
    if y >= top && y + ROW_H <= top + h {
        return None;
    }
    if y < top {
        Some(y)
    } else {
        Some((y + ROW_H - h).max(0.0))
    }
}

/// Small open/closed triangle for a header row.
fn arrow(p: &egui::Painter, at: egui::Pos2, open: bool, color: egui::Color32) {
    let s = 3.5;
    let pts = if open {
        vec![
            at + vec2(-s, -s * 0.6),
            at + vec2(s, -s * 0.6),
            at + vec2(0.0, s * 0.8),
        ]
    } else {
        vec![
            at + vec2(-s * 0.6, -s),
            at + vec2(s * 0.8, 0.0),
            at + vec2(-s * 0.6, s),
        ]
    };
    p.add(egui::Shape::convex_polygon(pts, color, egui::Stroke::NONE));
}

/// The view tree for the cached rows; returns the requested action.
/// Only the rows in view are laid out, so a big library costs nothing per frame.
pub fn tree(
    ui: &mut Ui,
    cache: &mut Cache,
    lib: &[Track],
    searching: bool,
    theme: &Theme,
    key_menu: &mut KeyMenu,
    ask: bool,
) -> Option<Act> {
    let mut act: Option<Act> = None;
    let mut toggle: Option<Row> = None;
    let mut click: Option<(usize, ClickMods)> = None;
    let mut double: Option<(usize, Row)> = None;
    let count = cache.lines(searching).len();
    cache.page_rows = ((ui.available_height() / ROW_H).floor() as usize).max(1);
    // The line whose menu Shift+F10 opens; none while the cursor line is not shown.
    let keyed = if ask {
        let keys = cache.line_keys(searching);
        cache.sel.cursor_pos(&keys)
    } else {
        None
    };
    if keyed.is_some() {
        cache.scroll_to = keyed;
    }
    let scroll = cache.scroll_to.take().filter(|&line| line < count);
    let view = cache.view.unwrap_or((f32::NAN, ui.available_height()));
    let scroll_y = scroll.and_then(|line| nearest_offset(line, view));
    let multi_sel = cache.sel.multi(cache);
    let header_font = egui::TextStyle::Body.resolve(ui.style());
    let track_font = FontId::monospace(11.0);
    // show_rows takes its row stride from this ui's spacing, so zero it
    // here, not inside the closure, or rows drift from where egui puts them.
    let mut out_view: Option<(f32, f32)> = None;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut area = egui::ScrollArea::vertical()
            .id_salt("library-tree")
            .auto_shrink([false, false]);
        if let Some(y) = scroll_y {
            area = area.vertical_scroll_offset(y);
        }
        let out = area.show_rows(ui, ROW_H, count, |ui, range| {
            let start = range.start;
            let visible: Vec<Line> = cache.lines(searching)[range].to_vec();
            for (offset, line) in visible.into_iter().enumerate() {
                let pos = start + offset;
                let (_, rect) = ui.allocate_space(vec2(ui.available_width(), ROW_H));
                let id = match line.row {
                    Row::Group(i) => egui::Id::new(("lib-group", &cache.groups[i].id)),
                    Row::Track(i) => egui::Id::new(("lib-track", &lib[i].path)),
                };
                let resp = ui.interact(rect, id, Sense::click());
                let focused = resp.has_focus();
                let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
                let key = cache.key(line.row);
                let selected = cache.sel.contains(&key);
                let state = RowState {
                    selected,
                    hovered: resp.hovered(),
                    current: false,
                    odd: pos % 2 == 1,
                };
                let ground = widgets::row_ground(&p, rect, theme.bg, theme, state);
                let name = |color| Theme::readable(color, ground, Theme::TEXT_CONTRAST);
                let mark = |color| Theme::readable(color, ground, Theme::MARK_CONTRAST);
                if cache.sel.cursor() == Some(&key) {
                    p.rect_stroke(
                        rect,
                        0.0,
                        egui::Stroke::new(1.0, mark(theme.text_dim)),
                        egui::StrokeKind::Inside,
                    );
                }
                let multi = selected && multi_sel;
                let y = rect.center().y;
                // A double click contains a click; handle it first so the
                // click it would record cannot undo the selection restore.
                match row_click(&resp) {
                    Some(RowClick::Double) => double = Some((pos, line.row)),
                    Some(RowClick::Single(m)) => {
                        if matches!(line.row, Row::Group(_)) && !m.ctrl && !m.shift {
                            toggle = Some(line.row);
                        }
                        click = Some((pos, m));
                    }
                    None => {}
                }
                // Shift+F10 on this line acts as a right click on it.
                let secondary = resp.secondary_clicked() || keyed == Some(pos);
                if secondary && !selected {
                    click = Some((pos, ClickMods::default()));
                }
                if secondary {
                    let query = built_query(cache);
                    ui.ctx().data_mut(|d| d.insert_temp(menu_query_id(), query));
                }
                match line.row {
                    Row::Group(i) => {
                        let group = &cache.groups[i];
                        let x = rect.left() + 6.0 + line.depth as f32 * INDENT;
                        arrow(
                            &p,
                            pos2(x, y),
                            cache.is_open(group, searching),
                            mark(theme.text_dim),
                        );
                        let color = if line.depth == 0 {
                            theme.text_bright
                        } else {
                            theme.text
                        };
                        let cut = widgets::elided(
                            &p,
                            pos2(x + 10.0, y),
                            rect.right() - 6.0 - (x + 10.0),
                            &group.label,
                            header_font.clone(),
                            name(color),
                        );
                        key_menu.show(&resp, rect, keyed == Some(pos), |ui, ids| {
                            if close_on_new_search(ui, cache) {
                                return;
                            }
                            selection_menu(ui, ids, cache, line.row, multi, &mut act);
                        });
                        if widgets::row_tip(&resp, id) && cut {
                            resp.on_hover_text(widgets::one_line(&group.label));
                        }
                    }
                    Row::Track(i) => {
                        let t = &lib[i];
                        let dur = t.duration().map(format_duration).unwrap_or_default();
                        let dur_rect = p.text(
                            pos2(rect.right() - 6.0, y),
                            Align2::RIGHT_CENTER,
                            &dur,
                            track_font.clone(),
                            mark(theme.text_dim),
                        );
                        let text = if line.depth == 0 {
                            let artist = t
                                .artist
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .unwrap_or_else(|| t.group_artist());
                            format!("{artist} - {}", t.display_title())
                        } else {
                            let no = t.track_no.map(|n| format!("{n:02}. ")).unwrap_or_default();
                            format!("{no}{}", t.display_title())
                        };
                        let x = rect.left() + 6.0 + line.depth as f32 * INDENT;
                        let cut = widgets::elided(
                            &p,
                            pos2(x, y),
                            dur_rect.left() - 8.0 - x,
                            &text,
                            track_font.clone(),
                            name(theme.text),
                        );
                        key_menu.show(&resp, rect, keyed == Some(pos), |ui, ids| {
                            if close_on_new_search(ui, cache) {
                                return;
                            }
                            selection_menu(ui, ids, cache, line.row, multi, &mut act);
                            // No key: Alt+3 with the tree focused shows the playlist's track.
                            if !multi && entry(ui, ids, "File info", None) {
                                act = Some(Act::Info(i));
                                ui.close();
                            }
                        });
                        if widgets::row_tip(&resp, id) {
                            let mut tip = if line.depth == 0 {
                                format!("{}\n{}", t.group_album(), t.path.display())
                            } else {
                                t.path.to_string_lossy().into_owned()
                            };
                            if cut {
                                tip = format!("{}\n{tip}", widgets::one_line(&text));
                            }
                            resp.on_hover_text(tip);
                        }
                    }
                }
                if focused {
                    widgets::focus_ring(&p, rect, &[ground], theme);
                }
            }
        });
        out_view = Some((out.state.offset.y, out.inner_rect.height()));
    });
    if let Some(v) = out_view {
        cache.view = Some(v);
    }
    if let Some(row) = toggle {
        cache.toggle(row, searching);
    }
    if click.is_some() || double.is_some() {
        let keys = cache.line_keys(searching);
        if let Some((pos, mods)) = click {
            cache.sel.click(&keys, pos, mods);
        }
        if let Some((pos, row)) = double
            && pos < keys.len()
        {
            if cache.sel.double_click(&keys[pos]) && cache.sel.multi(cache) {
                act = Some(Act::Add(cache.sel.tracks(cache)));
            } else if let Row::Track(i) = row {
                act = Some(Act::Replace(vec![i]));
            } else {
                cache.toggle(row, searching);
            }
        }
    }
    act
}

/// Where the search that was on when the tree's menu opened is kept.
fn menu_query_id() -> egui::Id {
    egui::Id::new("lib-menu-query")
}

/// The search the tree on screen was built for.
fn built_query(cache: &Cache) -> String {
    cache
        .built
        .as_ref()
        .map_or_else(String::new, |b| b.query.clone())
}

/// Closes a menu opened under another search, and says so: the "selection" entries would
/// take the selected lines that search hid.
fn close_on_new_search(ui: &mut Ui, cache: &Cache) -> bool {
    let opened = ui.ctx().data(|d| d.get_temp::<String>(menu_query_id()));
    let changed = opened != Some(built_query(cache));
    if changed {
        ui.close();
    }
    changed
}

/// The selection-aware context-menu entries shared by group and track rows.
fn selection_menu(
    ui: &mut Ui,
    ids: &mut Vec<egui::Id>,
    cache: &Cache,
    row: Row,
    multi: bool,
    act: &mut Option<Act>,
) {
    let tracks = |cache: &Cache| {
        if multi {
            cache.sel.tracks(cache)
        } else {
            cache.row_tracks(row)
        }
    };
    let (add, enqueue, play) = if multi {
        (
            "Add selection to playlist",
            "Enqueue selection",
            "Play selection (replace playlist)",
        )
    } else {
        ("Add to playlist", "Enqueue", "Play (replace playlist)")
    };
    if entry(ui, ids, add, Some(Action::PlaySelected)) {
        *act = Some(Act::Add(tracks(cache)));
        ui.close();
    }
    if entry(ui, ids, enqueue, Some(Action::EnqueueSelected)) {
        *act = Some(Act::Enqueue(tracks(cache)));
        ui.close();
    }
    if entry(ui, ids, play, None) {
        *act = Some(Act::Replace(tracks(cache)));
        ui.close();
    }
    // One track is edited in File info.
    if (multi || matches!(row, Row::Group(_))) && entry(ui, ids, "Edit tags…", None) {
        *act = Some(Act::EditTags(tracks(cache)));
        ui.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, test_dir};
    use crate::playlist::Move;
    use crate::playlist::cursor_cases::D21_CASES;
    use egui::Rect;

    fn track(artist: &str, album: &str, no: u32, title: &str) -> Track {
        Track {
            path: format!("/m/{artist}/{album}/{no}.mp3").into(),
            artist: Some(artist.into()),
            album: Some(album.into()),
            track_no: Some(no),
            title: Some(title.into()),
            year: Some(2000),
            ..Default::default()
        }
    }

    fn aa() -> Spec<'static> {
        Spec::default()
    }

    /// Labels of the group lines visible with `searching`.
    fn labels(c: &mut Cache, searching: bool) -> Vec<String> {
        let rows: Vec<Row> = c.lines(searching).iter().map(|line| line.row).collect();
        rows.into_iter()
            .filter_map(|row| match row {
                Row::Group(i) => Some(c.groups[i].label.clone()),
                Row::Track(_) => None,
            })
            .collect()
    }

    fn spec(view: LibraryView, roots: &[PathBuf]) -> Spec<'_> {
        Spec {
            view,
            roots,
            ..Spec::default()
        }
    }

    /// A test directory removed on drop, so a failing assert leaves nothing behind.
    struct TempDir(PathBuf);

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A track with every field the view models read set explicitly.
    fn mixed_track(
        path: &str,
        artist: Option<&str>,
        album: Option<&str>,
        genre: Option<&str>,
        duration_ms: Option<u64>,
        added_at: Option<i64>,
    ) -> Track {
        Track {
            path: path.into(),
            artist: artist.map(str::to_owned),
            album: album.map(str::to_owned),
            genre: genre.map(str::to_owned),
            duration_ms,
            added_at,
            ..Default::default()
        }
    }

    /// Two roots with a nested folder and a root-level file, an untagged
    /// path-only track, one track outside every root, and mixed genre,
    /// duration and added-time data (`None` included).
    pub(super) fn mixed() -> (Vec<Track>, Vec<PathBuf>) {
        let lib = vec![
            mixed_track(
                "/m/Alpha/A1/1.mp3",
                Some("Alpha"),
                Some("A1"),
                Some("Rock"),
                Some(2000),
                Some(100),
            ),
            mixed_track(
                "/m/Alpha/A1/2.mp3",
                Some("Alpha"),
                Some("A1"),
                Some("rock"),
                None,
                None,
            ),
            mixed_track(
                "/m/Alpha/A2/1.mp3",
                Some("Alpha"),
                Some("A2"),
                None,
                Some(5000),
                Some(300),
            ),
            mixed_track(
                "/m/beta/B1/1.mp3",
                Some("beta"),
                Some("B1"),
                Some("Pop"),
                Some(1000),
                None,
            ),
            mixed_track(
                "/n/nested/deep/x.mp3",
                Some("Кино"),
                Some("Звезда"),
                Some("  "),
                Some(4000),
                Some(400),
            ),
            Track::from_path("/m/plain.mp3".into()),
            Track::from_path("/outside/loose.mp3".into()),
            mixed_track(
                "/n/root.mp3",
                Some("Delta"),
                Some("D1"),
                Some("Rock"),
                Some(3000),
                None,
            ),
        ];
        (lib, vec![PathBuf::from("/m"), PathBuf::from("/n")])
    }

    fn top_row(c: &Cache, label: &str) -> usize {
        c.top
            .iter()
            .copied()
            .find(|&i| c.groups[i].label == label)
            .unwrap_or_else(|| panic!("no top group {label:?}"))
    }

    #[test]
    fn groups_sorts_and_filters() {
        let lib = vec![
            track("beta", "B1", 2, "Two"),
            track("Alpha", "A1", 1, "One"),
            track("beta", "B1", 1, "First"),
            track("alpha", "A2", 1, "Other"),
        ];
        let mut c = Cache::default();
        refresh(&mut c, &lib, 1, "", &aa());
        assert_eq!(labels(&mut c, false), ["Alpha  (2)", "beta  (2)"]);
        let alpha = c.top[0];
        let beta = c.top[1];
        c.toggle(Row::Group(alpha), false);
        assert_eq!(
            labels(&mut c, false),
            ["Alpha  (2)", "A1 [2000]", "A2 [2000]", "beta  (2)"]
        );
        assert_eq!(c.row_tracks(Row::Group(beta)), [2, 0]);
        assert_eq!(c.matches, 4);

        // New query, same library: filters the cached library.
        refresh(&mut c, &lib, 1, "BETA  fir", &aa());
        assert_eq!(c.matches, 1);
        assert_eq!(c.top.len(), 1);
        assert_eq!(c.row_tracks(Row::Group(c.top[0])), [2]);

        // New library generation rebuilds the tree.
        let mut lib2 = lib.clone();
        lib2.push(track("aardvark", "Z", 1, "Zed"));
        refresh(&mut c, &lib2, 2, "", &aa());
        assert_eq!(labels(&mut c, false)[0], "aardvark  (1)");
        assert_eq!(c.matches, 5);
    }

    #[test]
    fn visible_rows_follow_open_headers() {
        let lib = vec![
            track("a", "A1", 1, "One"),
            track("a", "A1", 2, "Two"),
            track("a", "A2", 1, "Other"),
            track("b", "B1", 1, "Bee"),
        ];
        let mut c = Cache::default();
        refresh(&mut c, &lib, 1, "", &aa());
        let a = c.top[0];
        let b = c.top[1];
        let a1 = c.groups[a].children[0];
        let a2 = c.groups[a].children[1];
        assert_eq!(
            c.lines(false),
            [
                Line {
                    row: Row::Group(a),
                    depth: 0
                },
                Line {
                    row: Row::Group(b),
                    depth: 0
                },
            ]
        );

        c.toggle(Row::Group(a), false);
        c.toggle(Row::Group(a1), false);
        assert_eq!(
            c.lines(false),
            [
                Line {
                    row: Row::Group(a),
                    depth: 0
                },
                Line {
                    row: Row::Group(a1),
                    depth: 1
                },
                Line {
                    row: Row::Track(0),
                    depth: 2
                },
                Line {
                    row: Row::Track(1),
                    depth: 2
                },
                Line {
                    row: Row::Group(a2),
                    depth: 1
                },
                Line {
                    row: Row::Group(b),
                    depth: 0
                },
            ]
        );

        // A small search result opens everything regardless of the sets.
        refresh(&mut c, &lib, 1, "bee", &aa());
        let bee = c.top[0];
        let b1 = c.groups[bee].children[0];
        assert_eq!(
            c.lines(true),
            [
                Line {
                    row: Row::Group(bee),
                    depth: 0
                },
                Line {
                    row: Row::Group(b1),
                    depth: 1
                },
                Line {
                    row: Row::Track(3),
                    depth: 2
                },
            ]
        );
    }

    #[test]
    fn groups_case_variants_of_cyrillic_names() {
        let lib = vec![
            track("Кино", "Звезда", 1, "a"),
            track("КИНО", "ЗВЕЗДА", 2, "b"),
            track("кино", "Другой", 1, "c"),
        ];
        let mut c = Cache::default();
        refresh(&mut c, &lib, 1, "", &aa());
        assert_eq!(c.top.len(), 1);
        let artist = c.top[0];
        // Tree order puts "Другой" before "Звезда", so its artist spelling wins.
        assert_eq!(c.groups[artist].label, "кино  (3)");
        assert_eq!(c.groups[artist].children.len(), 2);
        let star = c.groups[artist]
            .children
            .iter()
            .copied()
            .find(|&i| c.groups[i].label.to_lowercase().contains("звезда"))
            .expect("Звезда album");
        assert_eq!(c.row_tracks(Row::Group(star)), [0, 1]);
    }

    #[test]
    fn search_folds_cyrillic_and_requires_all_terms() {
        let lib = vec![
            track("Кино", "Звезда по имени Солнце", 1, "Звезда"),
            track("КИНО", "Группа крови", 1, "Спокойная ночь"),
            track("Аквариум", "Равноденствие", 1, "Звезда"),
        ];
        let mut c = Cache::default();
        refresh(&mut c, &lib, 1, "КИНО звез", &aa());
        assert_eq!(c.matches, 1);
        assert_eq!(c.row_tracks(Row::Group(c.top[0])), [0]);
    }

    #[test]
    fn header_click_ignored_while_search_forces_open() {
        let lib = vec![track("a", "A1", 1, "x"), track("b", "B1", 1, "y")];
        let mut c = Cache::default();
        refresh(&mut c, &lib, 1, "x", &aa());
        let a = c.top[0];
        let a1 = c.groups[a].children[0];
        c.toggle(Row::Group(a), true);
        assert!(c.open.is_empty());
        c.toggle(Row::Group(a1), true);
        assert!(c.open.is_empty());
        c.toggle(Row::Group(a), false);
        assert!(c.open.contains(&c.groups[a].id));
        c.toggle(Row::Group(a1), false);
        assert!(c.open.contains(&c.groups[a1].id));
        assert_eq!(c.open.len(), 2);
    }

    #[test]
    fn refresh_rebuilds_only_when_the_key_changes() {
        let lib = vec![track("a", "A1", 1, "x")];
        let roots = [PathBuf::from("/m")];
        let mut c = Cache::default();
        refresh(&mut c, &lib, 1, "", &spec(LibraryView::FolderTree, &roots));
        assert_eq!(labels(&mut c, false), ["/m"]);

        // The same key: no rebuild, so the sentinel survives.
        c.matches = 99;
        refresh(&mut c, &lib, 1, "", &spec(LibraryView::FolderTree, &roots));
        assert_eq!(c.matches, 99, "an unchanged key must not rebuild");

        // The roots alone differ: rebuild, so matches and the tree follow.
        let other = [PathBuf::from("/n")];
        refresh(&mut c, &lib, 1, "", &spec(LibraryView::FolderTree, &other));
        assert_eq!(c.matches, 1, "a roots change must rebuild");
        assert_eq!(labels(&mut c, false), ["Other"]);
    }

    #[test]
    fn cached_rows_follow_toggle_and_refresh() {
        let lib = vec![track("a", "A1", 1, "x"), track("b", "B1", 1, "y")];
        let mut c = Cache::default();
        refresh(&mut c, &lib, 1, "", &aa());
        assert_eq!(c.lines(false).len(), 2);
        let a = c.top[0];
        c.toggle(Row::Group(a), false);
        assert_eq!(c.lines(false).len(), 3);
        let a1 = c.groups[a].children[0];
        c.toggle(Row::Group(a1), false);
        assert_eq!(c.lines(false).len(), 4);
        refresh(&mut c, &lib, 1, "y", &aa());
        let top = c.top[0];
        assert_eq!(
            c.lines(false),
            [Line {
                row: Row::Group(top),
                depth: 0
            }]
        );
    }

    #[test]
    fn forced_open_follows_searching_flag() {
        let lib = vec![
            track("Кино", "Звезда", 1, "a"),
            track("КИНО", "ЗВЕЗДА", 2, "b"),
            track("кино", "Другой", 1, "c"),
        ];
        let mut c = Cache::default();
        refresh(&mut c, &lib, 1, "кино", &aa());
        assert_eq!(c.matches, 3);
        // 1 artist + 2 albums + 3 tracks.
        assert_eq!(c.lines(true).len(), 6);
        refresh(&mut c, &lib, 1, "", &aa());
        assert_eq!(c.lines(false).len(), 1);

        let big: Vec<Track> = (0..201).map(|n| track("a", "A1", n, "t")).collect();
        refresh(&mut c, &big, 2, "t", &aa());
        assert_eq!(c.matches, 201);
        let top = c.top[0];
        assert_eq!(
            c.lines(true),
            [Line {
                row: Row::Group(top),
                depth: 0
            }]
        );

        // 100 matches: the top-level group stays forced open, its album does not.
        let mid: Vec<Track> = (0..100).map(|n| track("a", "A1", n, "t")).collect();
        refresh(&mut c, &mid, 3, "t", &aa());
        assert_eq!(c.matches, 100);
        assert_eq!(c.lines(true).len(), 2);
    }

    #[test]
    fn groups_ignore_surrounding_spaces() {
        let lib = vec![
            track("Кино", "Звезда", 1, "a"),
            track("Кино ", "Звезда", 2, "b"),
            track(" кино", "Звезда ", 3, "c"),
        ];
        let mut c = Cache::default();
        refresh(&mut c, &lib, 1, "", &aa());
        assert_eq!(c.top.len(), 1);
        let artist = c.top[0];
        assert_eq!(c.groups[artist].label, "Кино  (3)");
        assert_eq!(c.groups[artist].children.len(), 1);
    }

    #[test]
    fn row_tracks_puts_child_groups_before_own_tracks() {
        let lib = vec![
            Track::from_path("/m/x.mp3".into()),
            Track::from_path("/m/sub/y.mp3".into()),
        ];
        let roots = [PathBuf::from("/m")];
        let spec = Spec {
            view: LibraryView::FolderTree,
            roots: &roots,
            ..Spec::default()
        };
        let mut c = Cache::default();
        refresh(&mut c, &lib, 1, "", &spec);
        let root = c.top[0];
        let sub = c.groups[root].children[0];
        assert_eq!(c.groups[root].tracks, [0]);
        assert_eq!(c.groups[sub].tracks, [1]);
        // The subfolder and its track are drawn first, the root's own file last.
        assert_eq!(c.row_tracks(Row::Group(root)), [1, 0]);
        assert_eq!(
            c.lines(true),
            [
                Line {
                    row: Row::Group(root),
                    depth: 0
                },
                Line {
                    row: Row::Group(sub),
                    depth: 1
                },
                Line {
                    row: Row::Track(1),
                    depth: 2
                },
                Line {
                    row: Row::Track(0),
                    depth: 1
                },
            ]
        );
    }

    #[test]
    fn next_sort_flips_same_column() {
        let (s, d) = (TrackSort::Artist, false);
        assert_eq!(next_sort((s, d), TrackSort::Artist), (s, true));
        assert_eq!(next_sort((s, true), TrackSort::Artist), (s, false));
        assert_eq!(
            next_sort((s, true), TrackSort::Duration),
            (TrackSort::Duration, false)
        );
    }

    #[test]
    fn switching_views_keeps_search_and_every_track() {
        let (lib, roots) = mixed();
        let mut c = Cache::default();
        let cases = vec![
            (
                "",
                (0..lib.len()).collect::<Vec<_>>(),
                vec![0, 1, 2, 3, 5, 4, 7, 6],
            ),
            ("rock", vec![0, 1, 7], vec![0, 1, 7]),
        ];
        for (query, keep, folder_order) in cases {
            let mut first_labels: Option<Vec<String>> = None;
            for &view in &LibraryView::ALL[..5] {
                refresh(&mut c, &lib, 1, query, &spec(view, &roots));
                assert_eq!(
                    c.matches,
                    keep.len(),
                    "{view:?} loses matches for {query:?}"
                );
                let mut shown = c.shown();
                assert_eq!(
                    shown.len(),
                    keep.len(),
                    "{view:?} repeats a track for {query:?}"
                );
                let mut unique = shown.clone();
                unique.sort_unstable();
                unique.dedup();
                assert_eq!(
                    unique.len(),
                    shown.len(),
                    "{view:?} duplicates a track for {query:?}"
                );
                shown.sort_unstable();
                assert_eq!(shown, keep, "{view:?} loses a track for {query:?}");
                let lines = c.lines(false).to_vec();
                let mut from_lines = Vec::new();
                for line in &lines {
                    if line.depth == 0 {
                        from_lines.extend(c.row_tracks(line.row));
                    }
                }
                assert_eq!(
                    from_lines,
                    c.shown(),
                    "{view:?} depth-0 rows do not cover every shown track"
                );
                if view == LibraryView::FolderTree {
                    assert_eq!(c.shown(), folder_order, "{query:?}: folder-tree order");
                }
                if view == LibraryView::ArtistAlbum {
                    first_labels = Some(labels(&mut c, false));
                }
            }
            refresh(
                &mut c,
                &lib,
                1,
                query,
                &spec(LibraryView::ArtistAlbum, &roots),
            );
            assert_eq!(
                labels(&mut c, false),
                first_labels.expect("ArtistAlbum was built first"),
                "{query:?}: switching back restores the Artist Album tree"
            );
        }
    }

    #[test]
    fn open_state_is_per_node_id() {
        let mut lib = vec![track("b", "B1", 1, "x"), track("c", "C1", 1, "y")];
        let mut c = Cache::default();
        refresh(&mut c, &lib, 1, "", &aa());
        let b = top_row(&c, "b  (1)");
        c.toggle(Row::Group(b), false);
        assert!(c.is_open(&c.groups[b], false));

        // A new generation puts a new artist first, shifting every arena index.
        lib.push(track("a", "A1", 1, "z"));
        refresh(&mut c, &lib, 2, "", &aa());
        let tops: Vec<&str> = c.top.iter().map(|&i| c.groups[i].label.as_str()).collect();
        assert_eq!(tops, ["a  (1)", "b  (1)", "c  (1)"]);
        let a = top_row(&c, "a  (1)");
        let b = top_row(&c, "b  (1)");
        let cc = top_row(&c, "c  (1)");
        assert!(
            c.is_open(&c.groups[b], false),
            "b stays open after the rebuild"
        );
        assert!(!c.is_open(&c.groups[a], false), "a was never opened");
        assert!(!c.is_open(&c.groups[cc], false), "c was never opened");

        // The genre level shifts the artist ids too; coming back restores b.
        refresh(
            &mut c,
            &lib,
            2,
            "",
            &spec(LibraryView::GenreArtistAlbum, &[]),
        );
        refresh(&mut c, &lib, 2, "", &aa());
        let a = top_row(&c, "a  (1)");
        let b = top_row(&c, "b  (1)");
        let cc = top_row(&c, "c  (1)");
        assert!(
            c.is_open(&c.groups[b], false),
            "b is open after the round trip"
        );
        assert!(!c.is_open(&c.groups[a], false));
        assert!(!c.is_open(&c.groups[cc], false));
        assert_eq!(c.open.len(), 1);

        // A flat Track list has no groups; toggling a track row changes nothing.
        let list = Spec {
            view: LibraryView::TrackList,
            sort: TrackSort::Duration,
            desc: true,
            ..Spec::default()
        };
        refresh(&mut c, &lib, 2, "", &list);
        let before = c.lines(false).to_vec();
        let open_before = c.open.clone();
        c.toggle(Row::Track(0), false);
        assert_eq!(c.lines(false).to_vec(), before);
        assert_eq!(c.open, open_before);
    }

    #[test]
    fn forced_open_still_uses_the_depth_zero_threshold() {
        // 100 matches: the top group is forced open (<= 200) but the album is
        // not (> 60). A depth-0 threshold of 60 would hide the album line.
        let lib: Vec<Track> = (0..100).map(|n| track("a", "A1", n, "t")).collect();
        let mut c = Cache::default();
        refresh(&mut c, &lib, 1, "t", &aa());
        assert_eq!(c.matches, 100);
        assert_eq!(c.lines(true).len(), 2);
    }

    #[test]
    fn view_and_sort_restore_from_config() {
        let dir = TempDir(test_dir("lib-view-restore"));
        let path = dir.0.join("config.toml");
        let (lib, roots) = mixed();

        std::fs::write(&path, "library_view = \"folder-tree\"\n").unwrap();
        let (mut cfg, msg) = Config::load_from(&path);
        assert_eq!(msg, None);
        assert_eq!(cfg.library_view, LibraryView::FolderTree);
        cfg.library_roots = roots.clone();
        let mut c = Cache::default();
        let plays = HashMap::new();
        refresh(&mut c, &lib, 1, "", &Spec::from_cfg(&cfg, &plays, 0));
        assert_eq!(labels(&mut c, false), ["/m", "/n", "Other"]);

        std::fs::write(
            &path,
            "library_view = \"track-list\"\nlibrary_sort = \"duration\"\nlibrary_sort_desc = true\n",
        )
        .unwrap();
        let (mut cfg, msg) = Config::load_from(&path);
        assert_eq!(msg, None);
        assert_eq!(cfg.library_view, LibraryView::TrackList);
        assert_eq!(cfg.library_sort, TrackSort::Duration);
        assert!(cfg.library_sort_desc);
        cfg.library_roots = roots;
        let mut c = Cache::default();
        let plays = HashMap::new();
        refresh(&mut c, &lib, 1, "", &Spec::from_cfg(&cfg, &plays, 0));
        assert_eq!(c.shown(), [2, 4, 7, 0, 3, 1, 5, 6]);
    }

    #[test]
    fn all_rows_matches_fully_open_lines() {
        // Artist album: groups, subgroup and tracks.
        let lib = vec![
            track("beta", "B1", 2, "Two"),
            track("Alpha", "A1", 1, "One"),
            track("beta", "B1", 1, "First"),
            track("alpha", "A2", 1, "Other"),
        ];
        let mut c = Cache::default();
        refresh(&mut c, &lib, 1, "", &aa());
        let all: Vec<usize> = (0..c.groups.len()).collect();
        for i in all {
            c.toggle(Row::Group(i), false);
        }
        let lines: Vec<Row> = c.lines(false).iter().map(|line| line.row).collect();
        assert_eq!(lines, c.all_rows());

        // Folder tree: a subfolder is drawn before the root's own file.
        let lib = vec![
            Track::from_path("/m/x.mp3".into()),
            Track::from_path("/m/sub/y.mp3".into()),
        ];
        let roots = [PathBuf::from("/m")];
        let mut c = Cache::default();
        refresh(&mut c, &lib, 1, "", &spec(LibraryView::FolderTree, &roots));
        let all: Vec<usize> = (0..c.groups.len()).collect();
        for i in all {
            c.toggle(Row::Group(i), false);
        }
        let lines: Vec<Row> = c.lines(false).iter().map(|line| line.row).collect();
        assert_eq!(lines, c.all_rows());
    }

    #[test]
    fn selection_survives_query_and_generation() {
        let lib = vec![
            track("Alpha", "A1", 1, "one"),
            track("Mid", "M1", 1, "two"),
            track("Zeta", "Z1", 1, "three"),
        ];
        let mut c = Cache::default();
        refresh(&mut c, &lib, 1, "", &aa());
        let zeta = top_row(&c, "Zeta  (1)");
        let key = c.key(Row::Group(zeta));
        let keys = c.line_keys(false);
        let pos = keys.iter().position(|k| k == &key).expect("Zeta line");
        c.sel.click(&keys, pos, ClickMods::default());
        assert_eq!(c.sel.tracks(&c), [2]);

        // An earlier group is filtered out, so the arena indices shift.
        refresh(&mut c, &lib, 1, "zet", &aa());
        assert_eq!(c.top.len(), 1);
        let zeta = c.top[0];
        assert_eq!(c.sel.tracks(&c), c.row_tracks(Row::Group(zeta)));
        assert_eq!(c.sel.tracks(&c), [2]);

        // Clearing the query brings the other groups back; the key still resolves.
        refresh(&mut c, &lib, 1, "", &aa());
        let zeta = top_row(&c, "Zeta  (1)");
        assert_eq!(c.sel.tracks(&c), c.row_tracks(Row::Group(zeta)));

        // A rescan changes the generation; the group stays selected by its id.
        refresh(&mut c, &lib, 2, "", &aa());
        let zeta = top_row(&c, "Zeta  (1)");
        assert_eq!(c.sel.tracks(&c), c.row_tracks(Row::Group(zeta)));
        assert_eq!(c.sel.tracks(&c), [2]);
    }

    /// Clicks the track list line of `track`.
    fn click_track(c: &mut Cache, lib: &[Track], track: &Track, mods: ClickMods) {
        let i = lib
            .iter()
            .position(|t| t.path == track.path)
            .expect("track");
        let keys = c.line_keys(false);
        let key = c.key(Row::Track(i));
        let pos = keys.iter().position(|k| k == &key).expect("track line");
        c.sel.click(&keys, pos, mods);
    }

    const CTRL: ClickMods = ClickMods {
        ctrl: true,
        shift: false,
    };
    const SHIFT: ClickMods = ClickMods {
        ctrl: false,
        shift: true,
    };

    #[test]
    fn selection_follows_the_paths() {
        let list = spec(LibraryView::TrackList, &[]);
        let lib = vec![
            track("Alpha", "A1", 1, "one"),
            track("Alpha", "A1", 2, "two"),
            track("Alpha", "A1", 3, "three"),
            track("Beta", "B1", 1, "other"),
        ];
        let mut c = Cache::default();
        refresh(&mut c, &lib, 1, "", &list);
        assert!(c.sel.is_empty(), "the first load selects nothing");
        click_track(&mut c, &lib, &lib[0], ClickMods::default());
        click_track(&mut c, &lib, &lib[2], CTRL);
        let selected = [lib[0].path.clone(), lib[2].path.clone()];
        assert_eq!(selected_paths(&c, &lib), selected);

        // A track of the other album changes and a new one comes in front of all.
        let mut new = lib.clone();
        new[3].title = Some("changed".into());
        new.insert(0, track("Aaa", "A0", 1, "new"));
        refresh(&mut c, &new, 2, "", &list);
        assert_eq!(selected_paths(&c, &new), selected);
        assert_eq!(c.sel.len(), 2);

        // The one in front goes again.
        new.remove(0);
        refresh(&mut c, &new, 3, "", &list);
        assert_eq!(selected_paths(&c, &new), selected);
        assert_eq!(c.sel.len(), 2);
    }

    #[test]
    fn gone_tracks_leave_the_selection() {
        let list = spec(LibraryView::TrackList, &[]);
        let lib: Vec<Track> = (1..=5)
            .map(|no| track("Alpha", "A1", no, &format!("song {no}")))
            .collect();
        let paths = |ids: &[usize]| ids.iter().map(|&i| lib[i].path.clone()).collect::<Vec<_>>();
        let without = |ids: &[usize]| {
            (0..lib.len())
                .filter(|i| !ids.contains(i))
                .map(|i| lib[i].clone())
                .collect::<Vec<_>>()
        };
        // Tracks 1 to 3 selected, the anchor on 1 and the cursor on 3.
        let selected = || {
            let mut c = Cache::default();
            refresh(&mut c, &lib, 1, "", &list);
            click_track(&mut c, &lib, &lib[1], ClickMods::default());
            click_track(&mut c, &lib, &lib[3], SHIFT);
            c
        };
        let cursor_path = |c: &Cache, lib: &[Track]| match c.sel.cursor() {
            Some(&Key::Track(i)) => Some(lib[i].path.clone()),
            _ => None,
        };

        // The cursor's track is gone; the anchor still starts a range.
        let mut c = selected();
        let new = without(&[3]);
        refresh(&mut c, &new, 2, "", &list);
        assert_eq!(c.sel.cursor(), None);
        assert_eq!(selected_paths(&c, &new), paths(&[1, 2]));
        click_track(&mut c, &new, &lib[4], SHIFT);
        assert_eq!(selected_paths(&c, &new), paths(&[1, 2, 4]));

        // The anchor's track is gone: Shift+click is a plain click.
        let mut c = selected();
        let new = without(&[1]);
        refresh(&mut c, &new, 2, "", &list);
        assert_eq!(cursor_path(&c, &new), Some(lib[3].path.clone()));
        assert_eq!(selected_paths(&c, &new), paths(&[2, 3]));
        click_track(&mut c, &new, &lib[4], SHIFT);
        assert_eq!(selected_paths(&c, &new), paths(&[4]));

        // Every selected track is gone.
        let mut c = selected();
        let new = without(&[1, 2, 3]);
        refresh(&mut c, &new, 2, "", &list);
        assert!(c.sel.is_empty());
        assert_eq!(c.sel.cursor(), None);
        click_track(&mut c, &new, &lib[4], SHIFT);
        assert_eq!(selected_paths(&c, &new), paths(&[4]));

        // The first click of a double click was before the reload.
        let mut c = selected();
        click_track(&mut c, &lib, &lib[2], ClickMods::default());
        let new = without(&[0]);
        refresh(&mut c, &new, 2, "", &list);
        assert!(c.sel.double_click(&Key::Track(1)));
        assert_eq!(selected_paths(&c, &new), paths(&[1, 2, 3]));

        // A reload under a search.
        let mut c = selected();
        refresh(&mut c, &lib, 1, "song", &list);
        let new = without(&[0]);
        refresh(&mut c, &new, 2, "song", &list);
        assert_eq!(selected_paths(&c, &new), paths(&[1, 2, 3]));
        refresh(&mut c, &new, 2, "", &list);
        assert_eq!(selected_paths(&c, &new), paths(&[1, 2, 3]));

        // An empty library.
        refresh(&mut c, &[], 3, "", &list);
        assert!(c.sel.is_empty());
        assert_eq!(c.sel.cursor(), None);
        refresh(&mut c, &lib, 4, "", &list);
        assert!(c.sel.is_empty());
    }

    #[test]
    fn group_selection_does_not_leak_across_views() {
        // The artist "Jazz" and the genre "Jazz" both key to "\u{1f}jazz":
        // the top genre id and the top artist id have the same shape.
        let lib = vec![
            mixed_track(
                "/m/Jazz/A1/1.mp3",
                Some("Jazz"),
                Some("A1"),
                Some("Jazz"),
                None,
                None,
            ),
            mixed_track(
                "/m/Other/B1/1.mp3",
                Some("Other"),
                Some("B1"),
                Some("Jazz"),
                None,
                None,
            ),
            mixed_track(
                "/m/Rock/C1/1.mp3",
                Some("Rock"),
                Some("C1"),
                Some("Rock"),
                None,
                None,
            ),
        ];
        let mut c = Cache::default();
        refresh(&mut c, &lib, 1, "", &aa());
        let jazz = top_row(&c, "Jazz  (1)");
        let keys = c.line_keys(false);
        let pos = keys
            .iter()
            .position(|k| k == &c.key(Row::Group(jazz)))
            .expect("the artist line");
        c.sel.click(&keys, pos, ClickMods::default());
        assert_eq!(c.sel.tracks(&c), [0], "the artist selection adds its track");

        refresh(
            &mut c,
            &lib,
            1,
            "",
            &spec(LibraryView::GenreArtistAlbum, &[]),
        );
        let genre = top_row(&c, "Jazz  (2)");
        assert!(
            !c.sel.contains(&c.key(Row::Group(genre))),
            "the genre with the colliding id is not selected"
        );
        assert!(
            c.sel.tracks(&c).is_empty(),
            "the hidden artist key adds none of the genre's tracks"
        );

        // Back in the artist view the same selection resolves again.
        refresh(&mut c, &lib, 1, "", &aa());
        let jazz = top_row(&c, "Jazz  (1)");
        assert!(c.sel.contains(&c.key(Row::Group(jazz))));
        assert_eq!(c.sel.tracks(&c), [0]);
    }

    #[test]
    fn double_click_appends_the_collapsed_selection() {
        use egui::{Event, Modifiers, PointerButton, Pos2};

        let lib = vec![track("a", "A1", 1, "one"), track("b", "B1", 1, "two")];
        let list = Spec {
            view: LibraryView::TrackList,
            ..Spec::default()
        };
        let mut c = Cache::default();
        refresh(&mut c, &lib, 1, "", &list);
        let theme = Theme::winamp();
        let ctx = egui::Context::default();
        theme.apply(&ctx);
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(300.0, 200.0));
        let row = |n: usize| pos2(40.0, n as f32 * ROW_H + ROW_H / 2.0);
        let button = |n: usize, pressed: bool, modifiers: Modifiers| Event::PointerButton {
            pos: row(n),
            button: PointerButton::Primary,
            pressed,
            modifiers,
        };
        let run = |c: &mut Cache, events: Vec<Event>, time: f64| {
            let mut act = None;
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ui| act = tree(ui, c, &lib, false, &theme, &mut KeyMenu::default(), false),
            )
            .drop_without_applying_deltas();
            act
        };

        // Let the row rects settle.
        for _ in 0..3 {
            run(&mut c, Vec::new(), 0.0);
        }
        let ctrl = Modifiers {
            ctrl: true,
            ..Default::default()
        };
        let no = Modifiers::default();
        for (n, t) in [(0, 0.10), (1, 0.20)] {
            run(
                &mut c,
                vec![
                    Event::ModifiersChanged(ctrl),
                    Event::PointerMoved(row(n)),
                    button(n, true, ctrl),
                ],
                t,
            );
            run(
                &mut c,
                vec![Event::ModifiersChanged(ctrl), button(n, false, ctrl)],
                t + 0.01,
            );
        }
        assert_eq!(c.sel.len(), 2, "Ctrl+click selected both tracks");

        // A plain click collapses the pair; the double click restores it.
        run(
            &mut c,
            vec![
                Event::ModifiersChanged(no),
                Event::PointerMoved(row(1)),
                button(1, true, no),
            ],
            1.00,
        );
        run(
            &mut c,
            vec![Event::ModifiersChanged(no), button(1, false, no)],
            1.01,
        );
        assert_eq!(c.sel.len(), 1, "the first click collapses");
        run(
            &mut c,
            vec![
                Event::ModifiersChanged(no),
                Event::PointerMoved(row(1)),
                button(1, true, no),
            ],
            1.10,
        );
        let act = run(
            &mut c,
            vec![Event::ModifiersChanged(no), button(1, false, no)],
            1.11,
        );
        let Some(Act::Add(v)) = act else {
            panic!("the double click did not append the selection");
        };
        assert_eq!(v, [0, 1]);
    }

    #[test]
    fn library_stripes_and_hover_follow_the_line() {
        use crate::theme::contrast;
        use egui::{Color32, Event, Pos2, Shape};

        let lib: Vec<Track> = (1..=30)
            .map(|no| Track {
                duration_ms: Some(180_000),
                ..track("a", "A1", no, "song")
            })
            .collect();
        let mut c = Cache::default();
        refresh(&mut c, &lib, 1, "", &aa());
        let artist = top_row(&c, "a  (30)");
        c.toggle(Row::Group(artist), false);
        let album = c.lines(false)[1].row;
        c.toggle(album, false);
        assert_eq!(c.lines(false).len(), 32);
        let [_, _, theme] = Theme::test_palettes();
        let ctx = egui::Context::default();
        theme.apply(&ctx);
        let run = |c: &mut Cache, events: Vec<Event>| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(300.0, 200.0))),
                events,
                ..Default::default()
            };
            let out = ctx.run_ui(input, |ui| {
                tree(ui, c, &lib, false, &theme, &mut KeyMenu::default(), false);
            });
            let shapes = out.shapes.clone();
            out.drop_without_applying_deltas();
            shapes
        };
        // Middle of line `pos` at the stored scroll offset.
        let middle = |c: &Cache, pos: usize| pos as f32 * ROW_H + ROW_H / 2.0 - c.view.unwrap().0;
        let fills = |shapes: &[egui::epaint::ClippedShape], y: f32| -> Vec<Color32> {
            shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    Shape::Rect(r)
                        if r.fill != Color32::TRANSPARENT
                            && r.rect.width() > 200.0
                            && (r.rect.center().y - y).abs() < 1.0
                            && (r.rect.height() - ROW_H).abs() < 1.0 =>
                    {
                        Some(r.fill)
                    }
                    _ => None,
                })
                .collect()
        };
        // Lines `first..first + 10` are wholly in view; `hovered` is the one under the pointer.
        let check = |c: &Cache,
                     shapes: &[egui::epaint::ClippedShape],
                     first: usize,
                     hovered: Option<usize>| {
            for pos in first..first + 10 {
                let expected: Vec<Color32> = if hovered == Some(pos) {
                    vec![theme.row_hover]
                } else {
                    (pos % 2 == 1)
                        .then_some(theme.row_alt)
                        .into_iter()
                        .collect()
                };
                let found = fills(shapes, middle(c, pos));
                assert_eq!(found, expected, "line {pos}, hovered {hovered:?}");
            }
        };

        run(&mut c, Vec::new());
        let shapes = run(&mut c, Vec::new());
        check(&c, &shapes, 0, None);
        // The artist header, the album header, a track.
        for pos in [0, 1, 4] {
            let at = pos2(40.0, middle(&c, pos));
            run(&mut c, vec![Event::PointerMoved(at)]);
            let shapes = run(&mut c, Vec::new());
            check(&c, &shapes, 0, Some(pos));
        }
        run(&mut c, vec![Event::PointerGone]);

        c.scroll_to = Some(12);
        run(&mut c, Vec::new());
        let shapes = run(&mut c, Vec::new());
        let first = (c.view.unwrap().0 / ROW_H).floor() as usize;
        assert_eq!(first % 2, 1, "scrolled by an odd number of lines");
        check(&c, &shapes, first + 1, None);
        for pos in [4, 5] {
            let at = pos2(40.0, middle(&c, pos));
            run(&mut c, vec![Event::PointerMoved(at)]);
            let shapes = run(&mut c, Vec::new());
            check(&c, &shapes, first + 1, Some(pos));

            let y = middle(&c, pos);
            let dur = shapes
                .iter()
                .find_map(|s| match &s.shape {
                    Shape::Text(t)
                        if t.galley.text() == "3:00"
                            && (t.galley.rect.translate(t.pos.to_vec2()).center().y - y).abs()
                                < 2.0 =>
                    {
                        let color = t.galley.job.sections[0].format.color;
                        Some(if color == Color32::PLACEHOLDER {
                            t.fallback_color
                        } else {
                            color
                        })
                    }
                    _ => None,
                })
                .expect("a duration on the hovered line");
            let ratio = contrast(dur, theme.bg.blend(theme.row_hover));
            assert!(ratio >= Theme::MARK_CONTRAST, "line {pos}: {ratio}");
        }
    }

    /// What one line shows, read from the painted shapes.
    struct LineLook {
        /// The list background blended with the fill on the line.
        ground: egui::Color32,
        texts: Vec<(String, egui::Color32)>,
        arrow: Option<egui::Color32>,
        outline: Option<egui::Color32>,
    }

    /// The line on the band around `y`.
    fn read_line(shapes: &[egui::epaint::ClippedShape], y: f32) -> LineLook {
        use egui::{Color32, Shape};

        // The background is the filled rect higher than a row.
        let base = shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Rect(r)
                    if r.fill != Color32::TRANSPARENT && r.rect.height() > 2.0 * ROW_H =>
                {
                    Some(r.fill)
                }
                _ => None,
            })
            .expect("the list background");
        let on_line = |center: egui::Pos2| (center.y - y).abs() < ROW_H / 2.0;
        let mut look = LineLook {
            ground: base,
            texts: Vec::new(),
            arrow: None,
            outline: None,
        };
        let mut fills = 0;
        for s in shapes {
            match &s.shape {
                Shape::Rect(r)
                    if (r.rect.height() - ROW_H).abs() < 1.0 && on_line(r.rect.center()) =>
                {
                    if r.fill != Color32::TRANSPARENT {
                        fills += 1;
                        look.ground = base.blend(r.fill);
                    }
                    if r.stroke.width > 0.0 {
                        look.outline = Some(r.stroke.color);
                    }
                }
                Shape::Text(t) if on_line(t.galley.rect.translate(t.pos.to_vec2()).center()) => {
                    let color = t.galley.job.sections[0].format.color;
                    let color = if color == Color32::PLACEHOLDER {
                        t.fallback_color
                    } else {
                        color
                    };
                    look.texts.push((t.galley.text().to_owned(), color));
                }
                Shape::Path(p) if on_line(Rect::from_points(&p.points).center()) => {
                    look.arrow = Some(p.fill);
                }
                _ => {}
            }
        }
        assert!(fills <= 1, "one fill per line, {fills} at {y}");
        look
    }

    /// Euclidean distance of two opaque colours in 8-bit sRGB.
    fn distance(a: egui::Color32, b: egui::Color32) -> f32 {
        [(a.r(), b.r()), (a.g(), b.g()), (a.b(), b.b())]
            .into_iter()
            .map(|(x, y)| (f32::from(x) - f32::from(y)).powi(2))
            .sum::<f32>()
            .sqrt()
    }

    #[test]
    fn every_library_row_state_is_readable_and_distinct() {
        use crate::theme::contrast;
        use egui::{Event, Pos2};

        #[derive(Debug, Clone, Copy, PartialEq)]
        enum Mark {
            None,
            Cursor,
            Selected,
        }

        let lib: Vec<Track> = (1..=4)
            .map(|no| Track {
                duration_ms: Some(180_000),
                ..track("a", "A1", no, "song")
            })
            .collect();
        let mut c = Cache::default();
        refresh(&mut c, &lib, 1, "", &aa());
        let artist = top_row(&c, "a  (4)");
        c.toggle(Row::Group(artist), false);
        let album = c.lines(false)[1].row;
        c.toggle(album, false);
        // Artist header, album header, then tracks: a group and a track on an even and on
        // an odd line.
        let keys = c.line_keys(false);
        assert_eq!(keys.len(), 6);
        let ctx = egui::Context::default();
        let middle = |pos: usize| pos as f32 * ROW_H + ROW_H / 2.0;

        // One panel for all palettes: the theme is switched while it runs.
        for theme in Theme::test_palettes() {
            theme.apply(&ctx);
            let run = |c: &mut Cache, events: Vec<Event>| {
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(300.0, 200.0))),
                    events,
                    ..Default::default()
                };
                let out = ctx.run_ui(input, |ui| {
                    // `tree` paints no background; `section_frame` does it in the app.
                    egui::Frame::NONE.fill(theme.bg).show(ui, |ui| {
                        tree(ui, c, &lib, false, &theme, &mut KeyMenu::default(), false);
                    });
                });
                let shapes = out.shapes.clone();
                out.drop_without_applying_deltas();
                shapes
            };
            run(&mut c, Vec::new());
            let mut grounds = std::collections::HashMap::new();
            for (pos, kind) in [(0, "group"), (1, "group"), (2, "track"), (3, "track")] {
                for hovered in [false, true] {
                    for marked in [Mark::None, Mark::Cursor, Mark::Selected] {
                        let odd = pos % 2 == 1;
                        let case = format!(
                            "{}, {kind}, line {pos}, hovered {hovered}, {marked:?}",
                            theme.name
                        );
                        c.sel = Selection::default();
                        match marked {
                            Mark::None => {}
                            // Two Ctrl+clicks leave the cursor and no selection.
                            Mark::Cursor => {
                                let ctrl = ClickMods {
                                    ctrl: true,
                                    shift: false,
                                };
                                c.sel.click(&keys, pos, ctrl);
                                c.sel.click(&keys, pos, ctrl);
                            }
                            Mark::Selected => c.sel.click(&keys, pos, ClickMods::default()),
                        }
                        let pointer = if hovered {
                            Event::PointerMoved(pos2(40.0, middle(pos)))
                        } else {
                            Event::PointerGone
                        };
                        run(&mut c, vec![pointer]);
                        let shapes = run(&mut c, Vec::new());
                        let look = read_line(&shapes, middle(pos));
                        let reads = |color: egui::Color32, floor: f32, what: &str| {
                            let ratio = contrast(look.ground.blend(color), look.ground);
                            assert!(ratio >= floor, "{case}: {what} {ratio} < {floor}");
                        };
                        if kind == "group" {
                            assert_eq!(look.texts.len(), 1, "{case}: {:?}", look.texts);
                            reads(look.texts[0].1, Theme::TEXT_CONTRAST, "label");
                            let arrow = look.arrow.expect("the arrow");
                            reads(arrow, Theme::MARK_CONTRAST, "arrow");
                        } else {
                            assert_eq!(look.texts.len(), 2, "{case}: {:?}", look.texts);
                            for (text, color) in &look.texts {
                                let floor = if text == "3:00" {
                                    Theme::MARK_CONTRAST
                                } else {
                                    Theme::TEXT_CONTRAST
                                };
                                reads(*color, floor, text);
                            }
                        }
                        assert_eq!(look.outline.is_some(), marked != Mark::None, "{case}");
                        if let Some(outline) = look.outline {
                            reads(outline, Theme::MARK_CONTRAST, "outline");
                        }
                        let fill = match (marked == Mark::Selected, hovered, odd) {
                            (true, ..) => "selected",
                            (false, true, _) => "hovered",
                            (false, false, true) => "odd",
                            (false, false, false) => "plain",
                        };
                        // Every row of one state, group or track, has one ground.
                        let first = *grounds.entry(fill).or_insert(look.ground);
                        assert_eq!(look.ground, first, "{case}");
                    }
                }
            }
            for (a, b, min) in [
                ("odd", "plain", 10.0),
                ("hovered", "plain", 24.0),
                ("hovered", "odd", 14.0),
                ("selected", "plain", 18.0),
                ("selected", "odd", 18.0),
                ("selected", "hovered", 18.0),
            ] {
                let d = distance(grounds[a], grounds[b]);
                assert!(d >= min, "{}: {a}/{b} {d} < {min}", theme.name);
            }
        }
    }

    #[test]
    fn double_click_on_the_only_visible_selected_track_plays_it() {
        use egui::{Event, Modifiers, PointerButton, Pos2};

        let lib = vec![
            track("Artist", "A1", 1, "hidden"),
            track("Beta", "B1", 1, "two"),
        ];
        let mut c = Cache::default();
        refresh(&mut c, &lib, 1, "", &aa());
        let artist = top_row(&c, "Artist  (1)");
        let all: Vec<usize> = (0..c.groups.len()).collect();
        for i in all {
            c.toggle(Row::Group(i), false);
        }
        let keys = c.line_keys(false);
        let pos = |k: &Key| keys.iter().position(|key| key == k).expect("a line");
        c.sel
            .click(&keys, pos(&c.key(Row::Group(artist))), ClickMods::default());
        c.sel.click(
            &keys,
            pos(&c.key(Row::Track(1))),
            ClickMods {
                ctrl: true,
                shift: false,
            },
        );
        assert_eq!(c.sel.len(), 2, "an artist and a track are selected");

        // The search hides the artist; only the track still resolves.
        refresh(&mut c, &lib, 1, "two", &aa());
        assert_eq!(
            c.lines(true).len(),
            3,
            "the Beta header, its album and the track"
        );
        let track_line = 2;

        let theme = Theme::winamp();
        let ctx = egui::Context::default();
        theme.apply(&ctx);
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(300.0, 200.0));
        let row = |n: usize| pos2(40.0, n as f32 * ROW_H + ROW_H / 2.0);
        let button = |n: usize, pressed: bool, modifiers: Modifiers| Event::PointerButton {
            pos: row(n),
            button: PointerButton::Primary,
            pressed,
            modifiers,
        };
        let run = |c: &mut Cache, events: Vec<Event>, time: f64| {
            let mut act = None;
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(time),
                    events,
                    ..Default::default()
                },
                |ui| act = tree(ui, c, &lib, true, &theme, &mut KeyMenu::default(), false),
            )
            .drop_without_applying_deltas();
            act
        };
        for _ in 0..3 {
            run(&mut c, Vec::new(), 0.0);
        }

        let no = Modifiers::default();
        run(
            &mut c,
            vec![
                Event::ModifiersChanged(no),
                Event::PointerMoved(row(track_line)),
                button(track_line, true, no),
            ],
            1.00,
        );
        run(
            &mut c,
            vec![Event::ModifiersChanged(no), button(track_line, false, no)],
            1.01,
        );
        assert_eq!(c.sel.len(), 1, "the first click collapses the selection");
        run(
            &mut c,
            vec![
                Event::ModifiersChanged(no),
                Event::PointerMoved(row(track_line)),
                button(track_line, true, no),
            ],
            1.10,
        );
        let act = run(
            &mut c,
            vec![Event::ModifiersChanged(no), button(track_line, false, no)],
            1.11,
        );
        let Some(Act::Replace(v)) = act else {
            panic!("a double click on the only visible selected track must play it");
        };
        assert_eq!(v, [1]);
    }

    #[test]
    fn fast_modified_clicks_are_two_clicks() {
        use egui::{Event, Modifiers, PointerButton};

        let lib = vec![
            track("a", "A1", 1, "one"),
            track("b", "B1", 1, "two"),
            track("c", "C1", 1, "three"),
        ];
        let ctrl = Modifiers {
            ctrl: true,
            ..Default::default()
        };
        let shift = Modifiers {
            shift: true,
            ..Default::default()
        };
        let plain = Modifiers::default();
        let selected = |rig: &mut TreeRig| -> Vec<usize> {
            let keys = rig.cache.line_keys(false);
            keys.iter()
                .enumerate()
                .filter(|(_, k)| rig.cache.sel.contains(k))
                .map(|(i, _)| i)
                .collect()
        };

        for (name, first, second, want) in [
            ("ctrl pair", ctrl, ctrl, vec![0]),
            ("shift pair", shift, shift, vec![0, 1]),
            ("plain then ctrl", plain, ctrl, vec![]),
            ("ctrl then plain", ctrl, plain, vec![1]),
        ] {
            let mut rig = TreeRig::new(LibraryView::TrackList, lib.clone());
            assert_eq!(rig.click_mods("a - one", plain), None, "{name}: plain");
            rig.time += 1.0;
            assert_eq!(
                rig.click_mods("b - two", first),
                None,
                "{name}: first of the pair"
            );
            assert_eq!(
                rig.click_mods("b - two", second),
                None,
                "{name}: second of the pair"
            );
            assert_eq!(selected(&mut rig), want, "{name}");
        }

        // Ctrl and then plain in one frame: the last modifiers are plain, the release
        // carries Ctrl.
        let mut rig = TreeRig::new(LibraryView::TrackList, lib.clone());
        assert_eq!(rig.click_mods("a - one", plain), None);
        rig.time += 1.0;
        let at = pos2(40.0, rig.line("b - two").1.center().y);
        let press = |pressed, modifiers| Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers,
        };
        rig.frame(vec![
            Event::PointerMoved(at),
            Event::ModifiersChanged(ctrl),
            press(true, ctrl),
            press(false, ctrl),
            Event::ModifiersChanged(plain),
            press(true, plain),
            press(false, plain),
        ]);
        assert_eq!(rig.act, None, "ctrl then plain in one frame");

        // Ctrl click, a second, then a plain double click on the next track.
        let mut rig = TreeRig::new(LibraryView::TrackList, lib.clone());
        assert_eq!(rig.click_mods("a - one", ctrl), None);
        rig.time += 1.0;
        assert_eq!(rig.click_mods("b - two", plain), None);
        assert_eq!(
            rig.click_mods("b - two", plain),
            Some(Act::Replace(vec![1]))
        );

        // A Ctrl pair on a group of the artist view: it opens or closes nothing and
        // leaves the selection as it was.
        let mut rig = TreeRig::new(LibraryView::ArtistAlbum, lib.clone());
        let open = rig.cache.open.clone();
        assert_eq!(selected(&mut rig), Vec::<usize>::new());
        assert_eq!(rig.click_mods("a  (1)", ctrl), None);
        assert_eq!(rig.click_mods("a  (1)", ctrl), None);
        assert_eq!(rig.cache.open, open, "the group opened or closed");
        assert!(selected(&mut rig).is_empty(), "the selection changed");
    }

    #[test]
    fn every_click_pair_in_the_tree() {
        use egui::{Event, Modifiers, PointerButton};

        struct Kind {
            name: &'static str,
            view: LibraryView,
            clicked: &'static str,
            other: &'static str,
            track: Option<usize>,
        }
        let lib = vec![
            track("a", "A1", 1, "one"),
            track("b", "B1", 1, "two"),
            track("c", "C1", 1, "three"),
        ];
        let kinds = [
            Kind {
                name: "track line",
                view: LibraryView::TrackList,
                clicked: "b - two",
                other: "a - one",
                track: Some(1),
            },
            Kind {
                name: "group line",
                view: LibraryView::ArtistAlbum,
                clicked: "a  (1)",
                other: "01. two",
                track: None,
            },
        ];
        let mods = [
            (
                "Ctrl",
                Modifiers {
                    ctrl: true,
                    ..Default::default()
                },
            ),
            (
                "Shift",
                Modifiers {
                    shift: true,
                    ..Default::default()
                },
            ),
            ("none", Modifiers::NONE),
            (
                "Ctrl+Shift",
                Modifiers {
                    ctrl: true,
                    shift: true,
                    ..Default::default()
                },
            ),
        ];
        let starts = [
            "another line selected",
            "two selected, the clicked one among them",
        ];
        let ctrl = Modifiers {
            ctrl: true,
            ..Default::default()
        };
        let selected = |rig: &mut TreeRig| -> Vec<Key> {
            let keys = rig.cache.line_keys(false);
            keys.into_iter()
                .filter(|k| rig.cache.sel.contains(k))
                .collect()
        };
        let state = |rig: &mut TreeRig| -> (Vec<Key>, Option<Key>, HashSet<String>) {
            (
                selected(rig),
                rig.cache.sel.cursor().cloned(),
                rig.cache.open.clone(),
            )
        };
        let setup = |rig: &mut TreeRig, kind: &Kind, start: &str, case: &str| {
            assert_eq!(
                rig.click_mods(kind.other, Modifiers::NONE),
                None,
                "{case}: setup click"
            );
            if start == "two selected, the clicked one among them" {
                assert_eq!(
                    rig.click_mods(kind.clicked, ctrl),
                    None,
                    "{case}: setup ctrl click"
                );
            }
        };

        for kind in &kinds {
            for start in starts {
                for &(first_name, first) in &mods {
                    for &(second_name, second) in &mods {
                        let case = format!("{}, {start}, {first_name} + {second_name}", kind.name);
                        let mut fast = TreeRig::new(kind.view, lib.clone());
                        let mut slow = TreeRig::new(kind.view, lib.clone());
                        setup(&mut fast, kind, start, &case);
                        setup(&mut slow, kind, start, &case);
                        let before = selected(&mut fast);
                        assert_eq!(before, selected(&mut slow), "{case}: setup differs");
                        fast.time += 1.0;
                        slow.time += 1.0;
                        let fast_first = fast.click_mods(kind.clicked, first);
                        let fast_second = fast.click_mods(kind.clicked, second);
                        let slow_first = slow.click_mods(kind.clicked, first);
                        slow.time += 1.0;
                        let slow_second = slow.click_mods(kind.clicked, second);
                        assert_eq!(slow_first, None, "{case}: slow first click");
                        assert_eq!(slow_second, None, "{case}: slow second click");
                        assert_eq!(fast_first, None, "{case}: fast first click");

                        let plain = first_name == "none" && second_name == "none";
                        if !plain {
                            assert_eq!(fast_second, None, "{case}: fast second click");
                            assert_eq!(state(&mut fast), state(&mut slow), "{case}: state");
                        } else if start == "two selected, the clicked one among them" {
                            assert_eq!(
                                fast_second,
                                Some(Act::Add(vec![0, 1])),
                                "{case}: second click"
                            );
                            assert_eq!(selected(&mut fast), before, "{case}: selection");
                        } else {
                            match kind.track {
                                Some(i) => assert_eq!(
                                    fast_second,
                                    Some(Act::Replace(vec![i])),
                                    "{case}: second click"
                                ),
                                None => assert_eq!(fast_second, None, "{case}: second click"),
                            }
                            assert_eq!(
                                selected(&mut fast),
                                selected(&mut slow),
                                "{case}: selection"
                            );
                        }
                    }
                }
            }
        }

        // Three fast plain clicks on a track: only the second one is a double click.
        let mut rig = TreeRig::new(LibraryView::TrackList, lib.clone());
        rig.time += 1.0;
        assert_eq!(
            rig.click_mods("b - two", Modifiers::NONE),
            None,
            "track line, no selection, none + none, three clicks: first"
        );
        assert_eq!(
            rig.click_mods("b - two", Modifiers::NONE),
            Some(Act::Replace(vec![1])),
            "track line, no selection, none + none, three clicks: second"
        );
        assert_eq!(
            rig.click_mods("b - two", Modifiers::NONE),
            None,
            "track line, no selection, none + none, three clicks: third"
        );

        // Two plain clicks in one frame are one double click.
        let mut rig = TreeRig::new(LibraryView::TrackList, lib);
        let at = pos2(40.0, rig.line("b - two").1.center().y);
        let button = |pressed| Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        rig.time += 1.0;
        rig.frame(vec![
            Event::ModifiersChanged(Modifiers::NONE),
            Event::PointerMoved(at),
        ]);
        rig.frame(vec![
            Event::ModifiersChanged(Modifiers::NONE),
            button(true),
            button(false),
            button(true),
            button(false),
        ]);
        assert_eq!(
            rig.act,
            Some(Act::Replace(vec![1])),
            "track line, no selection, none + none, two clicks in one frame"
        );
    }

    #[test]
    fn keys_move_select_and_add() {
        let lib = vec![
            track("beta", "B1", 2, "Two"),
            track("Alpha", "A1", 1, "One"),
            track("beta", "B1", 1, "First"),
            track("alpha", "A2", 1, "Other"),
        ];
        let mut c = Cache::default();
        refresh(&mut c, &lib, 1, "", &aa());
        for i in 0..c.groups.len() {
            c.toggle(Row::Group(i), false);
        }
        c.page_rows = 3;
        assert_eq!(c.lines(false).len(), 9);

        assert_eq!(
            key(&mut c, false, TreeKey::Add),
            None,
            "an empty selection adds nothing"
        );

        assert_eq!(
            key(&mut c, false, TreeKey::Cursor(Move::By(1), false)),
            None
        );
        let keys = c.line_keys(false);
        assert_eq!(
            c.sel.cursor_pos(&keys),
            Some(0),
            "Down starts at the first line"
        );
        assert_eq!(c.scroll_to, Some(0));

        assert_eq!(key(&mut c, false, TreeKey::Cursor(Move::Last, false)), None);
        let keys = c.line_keys(false);
        assert_eq!(
            c.sel.cursor_pos(&keys),
            Some(8),
            "End reaches the last line"
        );

        assert_eq!(
            key(&mut c, false, TreeKey::Cursor(Move::First, false)),
            None
        );
        key(&mut c, false, TreeKey::Cursor(Move::By(1), true));
        key(&mut c, false, TreeKey::Cursor(Move::By(1), true));
        assert_eq!(c.sel.len(), 3, "Shift+Down extends the range");

        let expected = c.sel.tracks(&c);
        assert_eq!(expected, [1, 3], "the range covers both Alpha albums");
        assert_eq!(
            key(&mut c, false, TreeKey::Add),
            Some(Act::Add(expected.clone())),
            "Enter adds the whole selection"
        );
        assert_eq!(
            key(&mut c, false, TreeKey::Enqueue),
            Some(Act::Enqueue(expected))
        );

        let before = c.sel.len();
        assert_eq!(key(&mut c, false, TreeKey::Ignore), None);
        assert_eq!(c.sel.len(), before, "Ignore leaves the selection alone");

        assert_eq!(key(&mut c, false, TreeKey::SelectAll), None);
        let keys = c.line_keys(false);
        assert_eq!(c.sel.len(), keys.len(), "Ctrl+A selects every visible line");
    }

    #[test]
    fn d21_cursor_table_library() {
        // One artist, one album, three tracks: five visible lines.
        let lib: Vec<Track> = (1..=3).map(|n| track("a", "b", n, "t")).collect();
        for &(from, n, mv, page, expected) in D21_CASES {
            if n == 0 {
                continue;
            }
            let case = (from, n, mv, page);
            let mut c = Cache::default();
            refresh(&mut c, &lib, 1, "", &aa());
            for i in 0..c.groups.len() {
                c.toggle(Row::Group(i), false);
            }
            c.page_rows = page;
            assert_eq!(c.lines(false).len(), n, "{case:?}");
            let keys = c.line_keys(false);
            if let Some(f) = from {
                c.sel.set_cursor(&keys, f.min(n - 1), false);
            }
            key(&mut c, false, TreeKey::Cursor(mv, false));
            assert_eq!(c.sel.cursor_pos(&keys), expected, "{case:?}");
        }

        let mut c = Cache::default();
        key(&mut c, false, TreeKey::Cursor(Move::Last, false));
        let keys = c.line_keys(false);
        assert_eq!(c.sel.cursor_pos(&keys), None);
        assert_eq!(c.scroll_to, None);
    }

    #[test]
    fn nearest_offset_cases() {
        let view = (36.0, 54.0);
        assert_eq!(nearest_offset(2, view), None);
        assert_eq!(nearest_offset(4, view), None);
        assert_eq!(nearest_offset(1, view), Some(18.0));
        assert_eq!(nearest_offset(5, view), Some(54.0));
        assert_eq!(nearest_offset(0, (f32::NAN, 54.0)), Some(0.0));
        assert_eq!(
            nearest_offset(5, (36.0, 63.0)),
            Some(45.0),
            "a half-hidden last line scrolls"
        );
    }

    /// The tree of `lib` in a panel 260 points wide, driven by events.
    struct TreeRig {
        ctx: egui::Context,
        theme: Theme,
        cache: Cache,
        lib: Vec<Track>,
        view: LibraryView,
        generation: u64,
        time: f64,
        shapes: Vec<egui::epaint::ClippedShape>,
        /// The action of the last frame's tree.
        act: Option<Act>,
    }

    impl TreeRig {
        fn new(view: LibraryView, lib: Vec<Track>) -> Self {
            let [theme, ..] = Theme::test_palettes();
            let ctx = egui::Context::default();
            theme.apply(&ctx);
            let mut rig = TreeRig {
                ctx,
                theme,
                cache: Cache::default(),
                lib: Vec::new(),
                view,
                generation: 0,
                time: 0.0,
                shapes: Vec::new(),
                act: None,
            };
            rig.replace(lib);
            rig
        }

        fn replace(&mut self, lib: Vec<Track>) {
            self.lib = lib;
            self.generation += 1;
            let spec = spec(self.view, &[]);
            refresh(&mut self.cache, &self.lib, self.generation, "", &spec);
            for depth in 0..2 {
                for line in self.cache.lines(false).to_vec() {
                    let shut = matches!(line.row, Row::Group(i)
                        if !self.cache.is_open(&self.cache.groups[i], false));
                    if line.depth == depth && shut {
                        self.cache.toggle(line.row, false);
                    }
                }
            }
            self.settle();
        }

        fn frame(&mut self, events: Vec<egui::Event>) {
            self.time += 1.0 / 60.0;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(260.0, 300.0))),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let mut act = None;
            let out = self.ctx.run_ui(input, |ui| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ui, |ui| {
                        let (cache, menu) = (&mut self.cache, &mut KeyMenu::default());
                        act = tree(ui, cache, &self.lib, false, &self.theme, menu, false);
                    });
            });
            self.act = act;
            self.shapes = out.shapes.clone();
            out.drop_without_applying_deltas();
        }

        /// A click on the line showing `text` with modifiers `m`, with no extra time
        /// before it, so two calls in a row are a fast pair.
        fn click_mods(&mut self, text: &str, m: egui::Modifiers) -> Option<Act> {
            let at = pos2(40.0, self.line(text).1.center().y);
            let button = |pressed| egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: m,
            };
            self.frame(vec![
                egui::Event::ModifiersChanged(m),
                egui::Event::PointerMoved(at),
            ]);
            self.frame(vec![egui::Event::ModifiersChanged(m), button(true)]);
            self.frame(vec![egui::Event::ModifiersChanged(m), button(false)]);
            self.act.take()
        }

        fn settle(&mut self) {
            for _ in 0..12 {
                self.frame(Vec::new());
            }
        }

        fn rest(&mut self) {
            self.frame(Vec::new());
            self.time += 2.0;
            self.settle();
        }

        /// Every painted text: its job, whether it was cut, and its line box.
        fn texts(&self) -> Vec<(String, bool, Rect)> {
            self.shapes
                .iter()
                .filter_map(|c| match &c.shape {
                    egui::Shape::Text(t) => Some((
                        t.galley.text().to_owned(),
                        t.galley.elided,
                        t.galley.rect.translate(t.pos.to_vec2()),
                    )),
                    _ => None,
                })
                .collect()
        }

        #[track_caller]
        fn line(&self, text: &str) -> (bool, Rect) {
            let texts = self.texts();
            let found = texts.iter().find(|t| t.0 == text);
            let found = found.unwrap_or_else(|| panic!("no {text} in {texts:?}"));
            (found.1, found.2)
        }

        /// The texts of the tooltip the pointer brings up on the line showing `text`.
        #[track_caller]
        fn tip_on(&mut self, text: &str) -> Vec<String> {
            let at = pos2(40.0, self.line(text).1.center().y);
            self.frame(vec![egui::Event::PointerMoved(at)]);
            self.rest();
            self.tip()
        }

        /// The texts of a tooltip: a line of the tree is clipped to its row, a tooltip is not.
        fn tip(&self) -> Vec<String> {
            self.shapes
                .iter()
                .filter(|c| c.clip_rect.height() > ROW_H + 1.0)
                .filter_map(|c| match &c.shape {
                    egui::Shape::Text(t) => Some(t.galley.text().to_owned()),
                    _ => None,
                })
                .collect()
        }
    }

    fn long_lib() -> Vec<Track> {
        let artist = "An artist with a very long name "
            .repeat(3)
            .trim()
            .to_owned();
        let mut long = track(&artist, "A1", 1, &"a very long title ".repeat(4));
        long.title = long.title.map(|t| t.trim().to_owned());
        let mut short = track("b", "B1", 2, "song");
        short.path = "/m/s.mp3".into();
        [long, short]
            .into_iter()
            .map(|t| Track {
                duration_ms: Some(180_000),
                ..t
            })
            .collect()
    }

    #[test]
    fn library_lines_are_cut_and_show_in_full() {
        let lib = long_lib();
        let (long, short) = (lib[0].clone(), lib[1].clone());
        let title = long.display_title();
        let artist = long.artist.clone().unwrap();
        let group = format!("{artist}  (1)");
        let deep = format!("01. {title}");
        let path = long.path.to_string_lossy().into_owned();

        let mut rig = TreeRig::new(LibraryView::ArtistAlbum, lib.clone());
        for text in [&group, &deep] {
            let (cut, line) = rig.line(text);
            assert!(cut && line.right() <= 260.0 - 6.0, "{text}: {line:?}");
        }
        assert!(rig.line(&deep).1.right() <= rig.line("3:00").1.left() - 8.0);
        assert!(!rig.line("b  (1)").0 && !rig.line("02. song").0);
        assert_eq!(rig.tip_on(&group), std::slice::from_ref(&group));
        assert_eq!(rig.tip_on("b  (1)"), Vec::<String>::new(), "it fits");
        assert_eq!(rig.tip_on(&deep), [format!("{deep}\n{path}")]);
        assert_eq!(rig.tip_on("02. song"), ["/m/s.mp3"]);

        // Another library under the resting pointer.
        let line = rig.line("02. song").1;
        let other: Vec<Track> = lib
            .iter()
            .map(|t| Track {
                path: t.path.with_extension("ogg"),
                ..t.clone()
            })
            .collect();
        rig.replace(other);
        rig.rest();
        assert_eq!(rig.tip(), Vec::<String>::new(), "rescan");
        let at = pos2(41.0, line.center().y);
        rig.frame(vec![egui::Event::PointerMoved(at)]);
        rig.rest();
        assert_eq!(rig.tip(), ["/m/s.ogg"], "moved");

        let mut rig = TreeRig::new(LibraryView::TrackList, lib);
        let flat = format!("{artist} - {title}");
        assert!(rig.line(&flat).0);
        let album = long.group_album();
        assert_eq!(rig.tip_on(&flat), [format!("{flat}\n{album}\n{path}")]);
        let album = short.group_album();
        assert_eq!(rig.tip_on("b - song"), [format!("{album}\n/m/s.mp3")]);
    }

    #[test]
    fn a_bigger_library_costs_no_more_per_frame() {
        let [theme, ..] = Theme::test_palettes();
        let [small, large] = [100, 10_000].map(|n| {
            let lib: Vec<Track> = (0..n)
                .map(|i| {
                    track(
                        "a",
                        "A1",
                        i,
                        &format!("{i} {}", "a very long title ".repeat(4)),
                    )
                })
                .collect();
            let mut c = Cache::default();
            refresh(&mut c, &lib, 1, "", &spec(LibraryView::TrackList, &[]));
            let ctx = egui::Context::default();
            theme.apply(&ctx);
            let mut titles = 0;
            for _ in 0..3 {
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(260.0, 300.0))),
                    ..Default::default()
                };
                let out = ctx.run_ui(input, |ui| {
                    tree(
                        ui,
                        &mut c,
                        &lib,
                        false,
                        &theme,
                        &mut KeyMenu::default(),
                        false,
                    );
                });
                titles = crate::ui::painted_texts(&out)
                    .iter()
                    .filter(|(t, _)| t.contains("very long title"))
                    .count();
                out.drop_without_applying_deltas();
            }
            let most = (300.0 / ROW_H) as usize + 2;
            assert!(titles > 0 && titles <= most, "{n}: {titles} titles painted");
            ctx.fonts(|f| f.num_galleys_in_cache())
        });
        assert!(small.abs_diff(large) <= 2, "{small} and {large} galleys");
    }

    #[test]
    fn every_empty_tree_has_its_hint() {
        let views = [
            (LibraryView::ArtistAlbum, None),
            (LibraryView::AlbumList, None),
            (LibraryView::FolderTree, None),
            (LibraryView::TrackList, None),
            (LibraryView::GenreArtistAlbum, None),
            (LibraryView::RecentlyAdded, Some(Hint::NoDates)),
            (LibraryView::RecentlyPlayed, Some(Hint::NothingPlayed)),
            (LibraryView::MostPlayed, Some(Hint::NothingPlayed)),
            (LibraryView::NeverPlayed, Some(Hint::AllPlayed)),
        ];
        assert_eq!(views.map(|(view, _)| view), LibraryView::ALL);
        for (bits, (view, empty)) in (0..64u32).flat_map(|bits| views.map(|v| (bits, v))) {
            let on = |b: u32| bits & (1 << b) != 0;
            // An old view holds the whole library.
            let total = match (on(0), empty, on(5)) {
                (false, ..) | (true, Some(_), false) => 0,
                _ => 3,
            };
            let (tracks, matches) = (if on(0) { 3 } else { 0 }, if on(1) { 2 } else { 0 });
            let (searching, scanning, folders) = (on(2), on(3), on(4));
            let want = match (on(0), searching, on(1), scanning, folders) {
                (true, false, _, _, _) if total == 0 => empty,
                (true, true, true, _, _) if total == 0 => empty,
                (true, false, _, _, _) => None,
                (true, true, true, _, _) => None,
                (true, true, false, _, _) => Some(Hint::NoMatch),
                (false, _, _, true, _) => None,
                (false, _, _, false, false) => Some(Hint::NoFolders),
                (false, _, _, false, true) => Some(Hint::NoTracks),
            };
            assert_eq!(
                hint_for(tracks, folders, scanning, searching, matches, view, total),
                want,
                "tracks {tracks} folders {folders} scanning {scanning} searching {searching} \
                 matches {matches} {view:?} total {total}"
            );
        }
    }

    /// One frame of `draw` over a window of `size`: every text with its whole rect, and the
    /// part of it that shows.
    pub(super) fn hint_frame(
        ctx: &egui::Context,
        size: egui::Vec2,
        events: Vec<egui::Event>,
        mut draw: impl FnMut(&mut Ui),
    ) -> Vec<(String, Rect, Rect)> {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)),
            events,
            ..Default::default()
        };
        let out = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ui, &mut draw);
        });
        let found = out
            .shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::Shape::Text(t) => {
                    let r = t.visual_bounding_rect();
                    Some((t.galley.text().to_owned(), r, r.intersect(c.clip_rect)))
                }
                _ => None,
            })
            .collect();
        out.drop_without_applying_deltas();
        found
    }

    const HINTS: [(Hint, &[&str]); 6] = [
        (Hint::NoFolders, &["Add music folder…"]),
        (Hint::NoTracks, &["Rescan", "Music folders…"]),
        (Hint::NoMatch, &["Clear search"]),
        (Hint::NothingPlayed, &[]),
        (Hint::AllPlayed, &[]),
        (Hint::NoDates, &["Rescan"]),
    ];

    #[test]
    fn hints_wrap_and_scroll_in_a_small_panel() {
        let [theme, ..] = Theme::test_palettes();
        for (which, buttons) in HINTS {
            for height in [60.0, 400.0] {
                for zoom in [0.75, 1.0, 2.0] {
                    let what = format!("{which:?} at {height}, zoom {zoom}");
                    let ctx = egui::Context::default();
                    theme.apply(&ctx);
                    ctx.set_zoom_factor(zoom);
                    let size = vec2(260.0, height);
                    let frame = |events| {
                        hint_frame(&ctx, size, events, |ui| {
                            hint(ui, which, &theme);
                        })
                    };
                    let mut found = Vec::new();
                    for _ in 0..3 {
                        found = frame(Vec::new());
                    }
                    for (text, whole, _) in &found {
                        assert!(
                            whole.left() >= 0.0 && whole.right() <= 260.0,
                            "{what}: {text} {whole:?}"
                        );
                    }
                    // Every button comes wholly into view by the wheel.
                    let mut unseen: Vec<&str> = buttons.to_vec();
                    frame(vec![egui::Event::PointerMoved(pos2(130.0, 30.0))]);
                    for _ in 0..40 {
                        unseen.retain(|b| {
                            !found
                                .iter()
                                .any(|(t, whole, shown)| t == b && shown == whole)
                        });
                        found = frame(vec![egui::Event::MouseWheel {
                            unit: egui::MouseWheelUnit::Point,
                            delta: vec2(0.0, -10.0),
                            modifiers: egui::Modifiers::NONE,
                            phase: egui::TouchPhase::Move,
                        }]);
                    }
                    assert!(unseen.is_empty(), "{what}: {unseen:?} not seen: {found:?}");
                }
            }
        }
    }

    #[test]
    fn hints_stay_inside_a_narrow_panel_at_any_text_size() {
        for (which, buttons) in HINTS {
            for size in [9.0, 24.0] {
                let cfg = Config {
                    playlist_text_size: size,
                    library_roots: match which {
                        Hint::NoFolders => Vec::new(),
                        // Never scanned: nothing presses Rescan.
                        _ => vec!["/nonexistent/khz-music".into()],
                    },
                    library_view: match which {
                        Hint::NothingPlayed => LibraryView::MostPlayed,
                        Hint::AllPlayed => LibraryView::NeverPlayed,
                        Hint::NoDates => LibraryView::RecentlyAdded,
                        _ => LibraryView::default(),
                    },
                    ..Config::default()
                };
                let (mut app, _ports) = App::for_test(cfg, None);
                match which {
                    Hint::NoFolders | Hint::NoTracks => {}
                    Hint::NoMatch => {
                        app.library = long_lib();
                        app.ui.library_search = "nothing like it".into();
                    }
                    Hint::NothingPlayed | Hint::NoDates => app.library = long_lib(),
                    Hint::AllPlayed => {
                        app.library = long_lib();
                        app.play_stats = played(&app.library);
                    }
                }
                let ctx = egui::Context::default();
                app.theme.apply(&ctx);
                let mut found = Vec::new();
                for _ in 0..3 {
                    found = hint_frame(&ctx, vec2(260.0, 400.0), Vec::new(), |ui| {
                        show(&mut app, ui);
                    });
                }
                let words = match which {
                    Hint::NoFolders => "No music folders yet.",
                    Hint::NoTracks => "No tracks found",
                    Hint::NoMatch => "Nothing matches.",
                    Hint::NothingPlayed => {
                        "Nothing played yet. A track shows here once half of it, at most \
                         4 minutes, was heard."
                    }
                    Hint::AllPlayed => "Every track in the library was played.",
                    Hint::NoDates => "No track has a known date yet. A rescan adds them.",
                };
                assert!(
                    found.iter().any(|f| f.0.starts_with(words)),
                    "{which:?}: {found:?}"
                );
                // The header has a Rescan of its own.
                for button in buttons {
                    let below = found.iter().filter(|f| f.0 == *button);
                    let need = if *button == "Rescan" { 2 } else { 1 };
                    assert_eq!(below.count(), need, "{which:?}: {found:?}");
                }
                // The words of the hint and the buttons are below the status row's separator.
                let status = found.iter().find(|f| f.0 == "Add all shown");
                let top = status.expect("the status row").1.bottom();
                for (text, whole, _) in found.iter().filter(|f| f.1.top() > top) {
                    assert!(
                        whole.left() >= 0.0 && whole.right() <= 260.0,
                        "{which:?} at text size {size}: {text} {whole:?}"
                    );
                }
            }
        }
    }

    /// What one frame of the header painted.
    struct Header {
        heading: Rect,
        /// The frame of the view box, its text and its arrow.
        combo: Rect,
        text: Rect,
        elided: bool,
        arrow: Rect,
        rescan: Rect,
        measure: Option<Rect>,
        cancel: Option<Rect>,
        measuring: Option<Rect>,
    }

    fn header(shapes: &[egui::epaint::ClippedShape], label: &str) -> Header {
        let find = |want: &str| {
            shapes.iter().find_map(|c| match &c.shape {
                egui::Shape::Text(t) if t.galley.text() == want => {
                    Some((t.visual_bounding_rect(), t.galley.elided))
                }
                _ => None,
            })
        };
        let text = |want: &str| find(want).unwrap_or_else(|| panic!("no text {want}"));
        // The frame of the button that holds `inner`.
        let frame = |inner: Rect| {
            let found = shapes.iter().filter_map(|c| match &c.shape {
                egui::Shape::Rect(r) if r.rect.contains(inner.center()) => Some(r.rect),
                _ => None,
            });
            found
                .min_by(|a, b| a.area().total_cmp(&b.area()))
                .expect("a button frame")
        };
        let (heading, _) = text("LIBRARY");
        let (label, elided) = text(label);
        let combo = frame(label);
        let arrow = shapes.iter().find_map(|c| match &c.shape {
            egui::Shape::Path(p) if p.points.len() == 3 => Some(c.shape.visual_bounding_rect()),
            _ => None,
        });
        Header {
            heading,
            combo,
            text: label,
            elided,
            arrow: arrow.expect("the arrow of the box"),
            rescan: frame(text("Rescan").0),
            measure: find(MEASURE).map(|t| frame(t.0)),
            cancel: find("Cancel").map(|t| frame(t.0)),
            measuring: find("Measuring 1/2").map(|t| t.0),
        }
    }

    /// One frame of the panel `width` points wide, in its own frame.
    fn panel_frame(
        ctx: &egui::Context,
        width: f32,
        app: &mut App,
        events: Vec<egui::Event>,
    ) -> Vec<egui::epaint::ClippedShape> {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 400.0))),
            events,
            ..Default::default()
        };
        let out = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default()
                .frame(crate::ui::library_frame(app))
                .show(ui, |ui| show(app, ui));
        });
        let shapes = out.shapes.clone();
        out.drop_without_applying_deltas();
        shapes
    }

    fn header_app(view: LibraryView, scanning: bool, text: f32) -> (App, egui::Context) {
        let cfg = Config {
            library_view: view,
            library_roots: vec!["/nonexistent/khz-music".into()],
            ..Config::default()
        };
        let (mut app, _ports) = App::for_test(cfg, None);
        app.scan_progress = scanning.then_some((1, 2));
        let ctx = egui::Context::default();
        app.theme.apply(&ctx);
        ctx.all_styles_mut(|s| s.text_styles.values_mut().for_each(|f| f.size *= text));
        (app, ctx)
    }

    #[test]
    fn the_header_fits_the_narrowest_panel_in_every_view() {
        let width = crate::ui::LIBRARY_MIN_W;
        for view in LibraryView::ALL {
            for (scanning, measuring) in
                [(false, false), (true, false), (false, true), (true, true)]
            {
                for text in [0.75, 1.0, 1.2, 1.4] {
                    let what = format!(
                        "{view:?}, scanning {scanning}, measuring {measuring}, text {text}"
                    );
                    let (mut app, ctx) = header_app(view, scanning, text);
                    let run = measuring.then(crate::app::Measuring::fake);
                    app.loudness = run.map(|(_, mut run)| {
                        run.progress = (1, 2);
                        run
                    });
                    let mut shapes = Vec::new();
                    for _ in 0..3 {
                        shapes = panel_frame(&ctx, width, &mut app, Vec::new());
                    }
                    let h = header(&shapes, view.label());
                    let panel = Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 400.0));
                    for (name, r) in [
                        ("heading", h.heading),
                        ("box", h.combo),
                        ("button", h.rescan),
                    ] {
                        assert!(panel.contains_rect(r), "{what}: {name} {r:?}");
                    }
                    assert!(
                        h.heading.right() <= h.combo.left(),
                        "{what}: heading {:?}, box {:?}",
                        h.heading,
                        h.combo
                    );
                    assert!(
                        h.combo.right() <= h.rescan.left(),
                        "{what}: box {:?}, button {:?}",
                        h.combo,
                        h.rescan
                    );
                    assert!(
                        h.combo.contains_rect(h.arrow),
                        "{what}: arrow {:?}",
                        h.arrow
                    );
                    assert!(
                        h.text.right() <= h.arrow.left(),
                        "{what}: text {:?}, arrow {:?}",
                        h.text,
                        h.arrow
                    );
                    assert_eq!(h.measure, None, "{what}");
                    assert_eq!(h.cancel.is_some(), measuring, "{what}");
                    if let (Some(cancel), Some(label)) = (h.cancel, h.measuring) {
                        assert!(panel.contains_rect(cancel), "{what}: {cancel:?}");
                        assert!(panel.contains_rect(label), "{what}: {label:?}");
                        assert!(
                            label.right() <= cancel.left(),
                            "{what}: {label:?} {cancel:?}"
                        );
                        assert!(h.combo.bottom() <= cancel.top(), "{what}: {cancel:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_default_panel_starts_and_cancels_a_measurement() {
        let width = crate::ui::LIBRARY_W;
        let dir = crate::config::test_dir("panel-measure");
        // At the larger size the longest view names are cut to make room for the buttons.
        for (view, text) in LibraryView::ALL
            .into_iter()
            .flat_map(|v| [(v, 1.0), (v, 1.2)])
        {
            let what = format!("{view:?}, text {text}");
            let cfg = Config {
                library_view: view,
                library_roots: vec![dir.clone()],
                ..Config::default()
            };
            let db = crate::library::db::open_memory().unwrap();
            let (mut app, _ports) = App::for_test(cfg, Some(db));
            app.db_path = dir.join("library.db");
            app.library = vec![track("Alpha", "A", 1, "one")];
            let ctx = egui::Context::default();
            app.theme.apply(&ctx);
            ctx.all_styles_mut(|s| s.text_styles.values_mut().for_each(|f| f.size *= text));
            let draw = |app: &mut App, events| panel_frame(&ctx, width, app, events);
            let click = |app: &mut App, at: egui::Pos2| {
                for pressed in [true, false] {
                    let events = vec![
                        egui::Event::PointerMoved(at),
                        egui::Event::PointerButton {
                            pos: at,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ];
                    draw(app, events);
                }
            };
            let settle = |app: &mut App| {
                draw(app, Vec::new());
                draw(app, Vec::new());
                header(&draw(app, Vec::new()), view.label())
            };
            let h = settle(&mut app);
            let measure = h.measure.expect("the button");
            let panel = Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 400.0));
            for (left, right) in [
                (h.heading, h.combo),
                (h.combo, measure),
                (measure, h.rescan),
            ] {
                assert!(left.right() <= right.left(), "{what}: {left:?} {right:?}");
            }
            assert!(panel.contains_rect(h.rescan), "{what}");

            click(&mut app, measure.center());
            assert!(app.loudness.is_some(), "{what}");
            let h = settle(&mut app);
            let cancel = h.cancel.expect("Cancel");
            assert!(panel.contains_rect(cancel), "{what}: {cancel:?}");
            click(&mut app, cancel.center());
            assert!(app.loudness.as_ref().unwrap().cancelling, "{what}");
        }
    }

    #[test]
    fn the_view_box_cuts_its_label_only_when_it_must() {
        for view in LibraryView::ALL {
            for scanning in [false, true] {
                let (mut app, ctx) = header_app(view, scanning, 1.0);
                let mut shapes = Vec::new();
                for _ in 0..3 {
                    shapes = panel_frame(&ctx, 600.0, &mut app, Vec::new());
                }
                let h = header(&shapes, view.label());
                assert!(!h.elided, "{view:?}, scanning {scanning}");
            }
        }
        // In the narrowest panel the longest label is cut, and the open menu has it in full.
        let (mut app, ctx) = header_app(LibraryView::GenreArtistAlbum, false, 1.0);
        let width = crate::ui::LIBRARY_MIN_W;
        let mut shapes = Vec::new();
        for _ in 0..3 {
            shapes = panel_frame(&ctx, width, &mut app, Vec::new());
        }
        let h = header(&shapes, LibraryView::GenreArtistAlbum.label());
        assert!(h.elided);
        let at = h.combo.center();
        for pressed in [true, false] {
            let events = vec![
                egui::Event::PointerMoved(at),
                egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ];
            panel_frame(&ctx, width, &mut app, events);
        }
        for _ in 0..3 {
            shapes = panel_frame(&ctx, width, &mut app, Vec::new());
        }
        for view in LibraryView::ALL {
            let in_full = shapes.iter().any(|c| match &c.shape {
                egui::Shape::Text(t) => t.galley.text() == view.label() && !t.galley.elided,
                _ => false,
            });
            assert!(in_full, "{view:?} in the menu");
        }
    }

    /// One play of each of `tracks`.
    fn played(tracks: &[Track]) -> HashMap<PathBuf, PlayStat> {
        let stat = PlayStat {
            plays: 1,
            last_played: 1,
        };
        tracks.iter().map(|t| (t.path.clone(), stat)).collect()
    }

    /// `n` tracks, each added later than the one before it, so Recently added has them in
    /// reverse library order.
    fn dated(n: i64) -> Vec<Track> {
        (0..n)
            .map(|i| Track {
                added_at: Some(i),
                title: Some(format!("song{i:03}end")),
                ..Track::from_path(format!("/m/{i:03}.mp3").into())
            })
            .collect()
    }

    #[test]
    fn a_search_looks_inside_the_limited_view() {
        let lib = dated(201);
        let newest = spec(LibraryView::RecentlyAdded, &[]);
        let mut c = Cache::default();
        refresh(&mut c, &lib, 1, "", &newest);
        assert_eq!((c.total, c.matches), (200, 200));
        let ranked: Vec<usize> = (1..201).rev().collect();
        assert_eq!(c.shown(), ranked);

        // Place 201 is outside the view, place 1 is in it.
        refresh(&mut c, &lib, 1, "song000end", &newest);
        assert_eq!((c.total, c.matches), (200, 0));
        assert!(c.shown().is_empty());
        refresh(&mut c, &lib, 1, "song200end", &newest);
        assert_eq!((c.matches, c.shown()), (1, vec![200]));

        refresh(&mut c, &lib, 1, "", &newest);
        key(&mut c, false, TreeKey::SelectAll);
        assert!(c.sel.multi(&c));
        assert_eq!(c.sel.tracks(&c), ranked);
    }

    #[test]
    fn only_the_views_of_plays_are_rebuilt_on_a_play() {
        let lib = dated(3);
        for view in LibraryView::ALL {
            let at = |plays_gen| Spec {
                view,
                plays_gen,
                ..Spec::default()
            };
            let mut c = Cache::default();
            let rebuilt = |c: &mut Cache, generation, plays_gen| {
                c.matches = 999;
                refresh(c, &lib, generation, "", &at(plays_gen));
                c.matches != 999
            };
            assert!(rebuilt(&mut c, 1, 0), "{view:?}: first build");
            assert!(!rebuilt(&mut c, 1, 0), "{view:?}: same key");
            // Named here, not asked of `uses_plays`, which is what decides the rebuild.
            let of_plays = matches!(
                view,
                LibraryView::RecentlyPlayed | LibraryView::MostPlayed | LibraryView::NeverPlayed
            );
            assert_eq!(rebuilt(&mut c, 1, 1), of_plays, "{view:?}: a play");
            assert!(rebuilt(&mut c, 2, 1), "{view:?}: new library");
        }
    }

    #[test]
    fn a_key_before_the_panel_is_drawn_acts_on_the_view_of_plays() {
        let cfg = Config {
            library_view: LibraryView::NeverPlayed,
            library_roots: Vec::new(),
            ..Config::default()
        };
        let (mut app, _ports) = App::for_test(cfg, None);
        app.library = dated(3);
        app.library_gen += 1;
        app.play_stats = played(&app.library[..1]);
        app.play_stats_gen += 1;
        app.ui.library_focus = true;
        let ctx = egui::Context::default();

        app.route_key(&ctx, Action::Cursor(Move::First, false));
        app.route_key(&ctx, Action::PlaySelected);
        let added: Vec<&PathBuf> = app.playlists[app.active]
            .tracks
            .iter()
            .map(|t| &t.path)
            .collect();
        assert_eq!(added, [&app.library[1].path]);
    }

    #[test]
    fn a_new_search_starts_at_the_top() {
        let mut app = super::key_check::four_songs(LibraryView::TrackList);
        app.library = dated(100);
        app.library_gen += 1;
        let ctx = egui::Context::default();
        app.theme.apply(&ctx);
        let draw = |app: &mut App| {
            for _ in 0..3 {
                hint_frame(&ctx, vec2(400.0, 300.0), Vec::new(), |ui| show(app, ui));
            }
        };
        let offset = |app: &App| app.ui.library_cache.view.expect("drawn").0;

        // The scroll request takes, so the place below is not the default.
        app.ui.library_cache.scroll_to = Some(60);
        draw(&mut app);
        assert!(offset(&app) > 0.0, "scrolled down first");
        app.ui.library_search = "song".into();
        draw(&mut app);
        assert_eq!(offset(&app), 0.0, "new search words");

        // A space changes no word: the place stays.
        app.ui.library_cache.scroll_to = Some(60);
        draw(&mut app);
        assert!(offset(&app) > 0.0, "scrolled down first");
        app.ui.library_search = "song ".into();
        draw(&mut app);
        assert!(offset(&app) > 0.0, "a space keeps the place");

        app.ui.library_cache.scroll_to = Some(60);
        draw(&mut app);
        assert!(offset(&app) > 0.0, "scrolled down first");
        app.ui.library_search.clear();
        draw(&mut app);
        assert_eq!(offset(&app), 0.0, "the search was cleared");

        // Hits after no hits open at the top.
        app.ui.library_cache.scroll_to = Some(60);
        draw(&mut app);
        assert!(offset(&app) > 0.0, "scrolled down first");
        app.ui.library_search = "zzz".into();
        draw(&mut app);
        app.ui.library_search = "song".into();
        draw(&mut app);
        assert_eq!(offset(&app), 0.0, "hits after no hits");

        // A cursor key in the same frame as the new words wins.
        app.ui.library_cache.scroll_to = Some(60);
        draw(&mut app);
        assert!(offset(&app) > 0.0, "scrolled down first");
        app.ui.library_search = "song0".into();
        let spec = Spec::from_cfg(&app.cfg, &app.play_stats, app.play_stats_gen);
        app.ui.library_cache.key_fresh(
            &app.library,
            app.library_gen,
            &app.ui.library_search,
            &spec,
            TreeKey::Cursor(Move::Last, false),
        );
        draw(&mut app);
        assert!(offset(&app) > 0.0, "the cursor key wins");
    }

    #[test]
    fn left_and_right_close_and_open_the_group() {
        let cfg = Config {
            library_view: LibraryView::ArtistAlbum,
            library_roots: Vec::new(),
            ..Config::default()
        };
        let (mut app, _ports) = App::for_test(cfg, None);
        app.library = vec![track("a", "A1", 1, "one"), track("b", "B1", 1, "two")];
        app.library_gen += 1;
        app.ui.library_focus = true;
        let ctx = egui::Context::default();
        let group_labels = |app: &mut App| {
            let searching = !app.ui.library_search.trim().is_empty();
            labels(&mut app.ui.library_cache, searching)
        };
        let visible = |app: &mut App| {
            let searching = !app.ui.library_search.trim().is_empty();
            app.ui.library_cache.lines(searching).len()
        };

        app.route_key(&ctx, Action::Cursor(Move::First, false));
        assert_eq!(group_labels(&mut app).len(), 2, "both artists closed");
        app.route_key(&ctx, Action::SeekRel(5000));
        assert_eq!(group_labels(&mut app).len(), 3, "Right opens the artist");
        app.route_key(&ctx, Action::SeekRel(5000));
        assert_eq!(
            group_labels(&mut app).len(),
            3,
            "Right on an open group does nothing"
        );
        assert_eq!(app.ui.seek_key_at, None);
        app.route_key(&ctx, Action::SeekRel(-5000));
        assert_eq!(group_labels(&mut app).len(), 2, "Left closes the artist");
        app.route_key(&ctx, Action::SeekRel(-5000));
        assert_eq!(
            group_labels(&mut app).len(),
            2,
            "Left on a closed group does nothing"
        );
        assert_eq!(app.ui.seek_key_at, None);

        // Right, Down, Right, Down onto a track: there Right seeks.
        for a in [
            Action::SeekRel(5000),
            Action::Cursor(Move::By(1), false),
            Action::SeekRel(5000),
            Action::Cursor(Move::By(1), false),
        ] {
            app.route_key(&ctx, a);
        }
        assert_eq!(visible(&mut app), 4, "artist and album opened");
        app.ui.seek_key_at = None;
        app.route_key(&ctx, Action::SeekRel(5000));
        assert!(app.ui.seek_key_at.is_some(), "on a track Right seeks");

        // Without the focus the keys seek and the groups stay as they are.
        app.route_key(&ctx, Action::Cursor(Move::First, false));
        let before = group_labels(&mut app);
        app.ui.library_focus = false;
        app.ui.seek_key_at = None;
        app.route_key(&ctx, Action::SeekRel(5000));
        assert!(app.ui.seek_key_at.is_some(), "no focus: Right seeks");
        assert_eq!(
            group_labels(&mut app),
            before,
            "no focus: the group is unchanged"
        );

        // A small search holds the group open, so Left does nothing there.
        app.ui.library_focus = true;
        app.ui.library_search = "one".into();
        app.route_key(&ctx, Action::Cursor(Move::First, false));
        let before = group_labels(&mut app);
        assert!(before.len() > 1, "the search holds the group open");
        app.ui.seek_key_at = None;
        app.route_key(&ctx, Action::SeekRel(-5000));
        assert_eq!(
            group_labels(&mut app),
            before,
            "the held-open group stays open"
        );
        assert_eq!(app.ui.seek_key_at, None, "no seek");

        // The search hides the cursor's group: Left seeks.
        app.ui.library_search = "two".into();
        app.ui.seek_key_at = None;
        app.route_key(&ctx, Action::SeekRel(-5000));
        assert!(app.ui.seek_key_at.is_some(), "hidden cursor: Left seeks");

        // A library replaced in the same frame is refreshed before the key: the cursor's
        // group `b` is gone, so Right seeks instead of toggling a stale row.
        app.ui.library_search.clear();
        app.route_key(&ctx, Action::Cursor(Move::First, false));
        app.route_key(&ctx, Action::Cursor(Move::By(1), false));
        app.library = vec![track("c", "C1", 1, "three")];
        app.library_gen += 1;
        app.ui.seek_key_at = None;
        app.route_key(&ctx, Action::SeekRel(5000));
        assert_eq!(
            group_labels(&mut app),
            ["c  (1)"],
            "the new library is shown"
        );
        assert!(
            app.ui.seek_key_at.is_some(),
            "the cursor's group left: Right seeks"
        );
    }

    fn selected_paths(c: &Cache, lib: &[Track]) -> Vec<PathBuf> {
        let tracks = c.sel.tracks(c);
        tracks.into_iter().map(|i| lib[i].path.clone()).collect()
    }

    fn recent(plays: &HashMap<PathBuf, PlayStat>, plays_gen: u64) -> Spec<'_> {
        Spec {
            view: LibraryView::RecentlyPlayed,
            plays: Some(plays),
            plays_gen,
            ..Spec::default()
        }
    }

    #[test]
    fn a_counted_play_keeps_scroll_selection_and_cursor() {
        let lib = dated(100);
        let mut plays: HashMap<PathBuf, PlayStat> = lib
            .iter()
            .zip(0..)
            .map(|(t, i)| {
                let stat = PlayStat {
                    plays: 1,
                    last_played: i,
                };
                (t.path.clone(), stat)
            })
            .collect();
        let mut rig = TreeRig::new(LibraryView::TrackList, lib.clone());
        refresh(&mut rig.cache, &lib, 1, "", &recent(&plays, 0));
        rig.settle();
        // At the top a play leaves the list there: the newest row appears by itself.
        assert_eq!(rig.cache.view.expect("drawn").0, 0.0);
        let stat = PlayStat {
            plays: 2,
            last_played: 500,
        };
        plays.insert(lib[1].path.clone(), stat);
        refresh(&mut rig.cache, &lib, 1, "", &recent(&plays, 1));
        rig.settle();
        assert_eq!(rig.cache.view.expect("drawn").0, 0.0);
        let first = rig
            .texts()
            .into_iter()
            .filter(|(text, ..)| text.contains("song"))
            .min_by(|a, b| a.2.top().total_cmp(&b.2.top()))
            .expect("rows");
        assert!(first.0.contains("song001end"), "{first:?}");
        let wheel = |rig: &mut TreeRig| {
            rig.frame(vec![egui::Event::PointerMoved(pos2(100.0, 100.0))]);
            rig.frame(vec![egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(0.0, -200.0),
                modifiers: egui::Modifiers::NONE,
                phase: egui::TouchPhase::Move,
            }]);
            // The wheel scrolls smoothly: wait until it has stopped.
            for _ in 0..5 {
                rig.settle();
            }
            rig.cache.view.expect("drawn").0
        };
        let offset = wheel(&mut rig);
        assert!(offset > 0.0);
        let keys = rig.cache.line_keys(false);
        rig.cache.sel.set_cursor(&keys, 20, false);
        rig.cache.sel.set_cursor(&keys, 21, true);
        let selected = selected_paths(&rig.cache, &lib);
        assert_eq!(selected.len(), 2);
        let cursor = rig.cache.sel.cursor().cloned();

        // The last track of the list gets a play and moves to its top.
        let stat = PlayStat {
            plays: 2,
            last_played: 1000,
        };
        plays.insert(lib[0].path.clone(), stat);
        refresh(&mut rig.cache, &lib, 1, "", &recent(&plays, 2));
        assert_eq!(rig.cache.shown()[0], 0, "rebuilt");
        rig.settle();
        assert_eq!(rig.cache.view.expect("drawn").0, offset);
        assert_eq!(selected_paths(&rig.cache, &lib), selected);
        assert_eq!(rig.cache.sel.cursor().cloned(), cursor);

        // A new view opens at its top.
        refresh(
            &mut rig.cache,
            &lib,
            1,
            "",
            &spec(LibraryView::TrackList, &[]),
        );
        rig.settle();
        assert!(wheel(&mut rig) > 0.0);
        let most = Spec {
            view: LibraryView::MostPlayed,
            ..recent(&plays, 1)
        };
        refresh(&mut rig.cache, &lib, 1, "", &most);
        assert_eq!(rig.cache.shown().len(), 100);
        rig.settle();
        assert_eq!(rig.cache.view.expect("drawn").0, 0.0);

        // An empty new view is not drawn; the old view is then where it was.
        refresh(
            &mut rig.cache,
            &lib,
            1,
            "",
            &spec(LibraryView::TrackList, &[]),
        );
        rig.settle();
        let offset = wheel(&mut rig);
        assert!(offset > 0.0);
        refresh(
            &mut rig.cache,
            &lib,
            1,
            "",
            &spec(LibraryView::RecentlyPlayed, &[]),
        );
        assert!(rig.cache.shown().is_empty());
        refresh(
            &mut rig.cache,
            &lib,
            1,
            "",
            &spec(LibraryView::TrackList, &[]),
        );
        rig.settle();
        assert_eq!(rig.cache.view.expect("drawn").0, offset);
    }

    #[test]
    fn a_played_track_leaves_the_selection_of_never_played() {
        let lib = dated(3);
        let mut plays = HashMap::new();
        let mut c = Cache::default();
        let show = |c: &mut Cache, plays: &HashMap<PathBuf, PlayStat>, plays_gen| {
            let never = Spec {
                view: LibraryView::NeverPlayed,
                plays: Some(plays),
                plays_gen,
                ..Spec::default()
            };
            refresh(c, &lib, 1, "", &never);
        };
        show(&mut c, &plays, 0);
        key(&mut c, false, TreeKey::SelectAll);
        assert_eq!(c.sel.tracks(&c), [0, 1, 2]);

        plays = played(&lib[1..2]);
        show(&mut c, &plays, 1);
        assert_eq!(c.shown(), [0, 2]);
        assert_eq!(c.sel.tracks(&c), [0, 2]);
        assert_eq!(key(&mut c, false, TreeKey::Add), Some(Act::Add(vec![0, 2])));
        assert!(c.sel.multi(&c));

        plays.clear();
        show(&mut c, &plays, 2);
        assert_eq!(c.sel.tracks(&c), [0, 1, 2]);

        // A search stays applied over the rebuild of a play.
        let searched = |c: &mut Cache, plays: &HashMap<PathBuf, PlayStat>, plays_gen| {
            let never = Spec {
                view: LibraryView::NeverPlayed,
                plays: Some(plays),
                plays_gen,
                ..Spec::default()
            };
            refresh(c, &lib, 1, "song001end", &never);
            c.shown()
        };
        assert_eq!(searched(&mut c, &plays, 2), [1]);
        plays = played(&lib[1..2]);
        assert!(searched(&mut c, &plays, 3).is_empty());
    }

    #[test]
    fn the_status_row_counts_what_the_view_holds() {
        let cfg = Config {
            library_view: LibraryView::RecentlyPlayed,
            library_roots: vec!["/nonexistent/khz-music".into()],
            ..Config::default()
        };
        let (mut app, _ports) = App::for_test(cfg, None);
        app.library = dated(5);
        app.library_gen += 1;
        app.play_stats = played(&app.library[..3]);
        let ctx = egui::Context::default();
        app.theme.apply(&ctx);
        for (query, want) in [("", "3 tracks"), ("song001end", "1 of 3 shown")] {
            app.ui.library_search = query.into();
            let found = hint_frame(&ctx, vec2(260.0, 400.0), Vec::new(), |ui| {
                show(&mut app, ui);
            });
            assert!(found.iter().any(|f| f.0 == want), "{want}: {found:?}");
        }
    }
}

/// Each view shows what its name says, against answers known from how the library is made.
#[cfg(test)]
mod key_check {
    use super::tests::{hint_frame, mixed};
    use super::*;

    /// Tracks with a date; their ranks are spread over the library.
    const N: usize = 260;
    /// Places of a ranked view.
    const PLACES: usize = 200;
    /// Track `i` has place `i * DATES % N` by date and `i * PLAYS % N` by plays.
    const DATES: usize = 77;
    const PLAYS: usize = 101;
    /// Ranks of plays below this were played.
    const PLAYED: usize = 230;
    /// Tracks of equal date, and of equal plays and time. The paths follow the rank inside
    /// such a group and run against it from group to group.
    const SAME_DATE: usize = 4;
    const SAME_PLAY: usize = 2;
    const UNDATED: usize = 20;

    fn path_of(rank: usize, same: usize) -> PathBuf {
        format!("/m/{:03}-{rank:03}.mp3", 999 - rank / same).into()
    }

    fn undated(j: usize) -> PathBuf {
        format!("/m/undated-{j:02}.mp3").into()
    }

    /// The library with its paths made from the ranks of `by`, `DATES` or `PLAYS`.
    fn library(by: usize) -> Vec<Track> {
        let same = if by == DATES { SAME_DATE } else { SAME_PLAY };
        let dated = (0..N).map(|i| Track {
            added_at: Some(10_000 - (i * DATES % N / SAME_DATE) as i64),
            ..Track::from_path(path_of(i * by % N, same))
        });
        dated
            .chain((0..UNDATED).map(|j| Track::from_path(undated(j))))
            .collect()
    }

    /// Ten ranks have equal plays, two of them also an equal time. A group of more plays
    /// was played longer ago, so the latest first is another order than the most first.
    fn statistics(lib: &[Track]) -> HashMap<PathBuf, PlayStat> {
        let mut plays = HashMap::new();
        for (i, t) in lib.iter().take(N).enumerate() {
            let rank = i * PLAYS % N;
            let (count, time) = (rank / 10, (rank % 10 / SAME_PLAY) as i64);
            let stat = if rank < PLAYED {
                PlayStat {
                    plays: 40 - count as u32,
                    last_played: 1000 * count as i64 + 100 - time,
                }
            } else if rank.is_multiple_of(2) {
                PlayStat {
                    plays: 0,
                    last_played: 1_000_000,
                }
            } else {
                continue;
            };
            plays.insert(t.path.clone(), stat);
        }
        // A file outside the library, which would lead every view of plays.
        plays.insert(
            "/elsewhere/x.mp3".into(),
            PlayStat {
                plays: u32::MAX,
                last_played: i64::MAX,
            },
        );
        plays
    }

    fn by_date() -> Vec<PathBuf> {
        (0..N).map(|rank| path_of(rank, SAME_DATE)).collect()
    }

    fn most_played() -> Vec<PathBuf> {
        (0..PLAYED).map(|rank| path_of(rank, SAME_PLAY)).collect()
    }

    fn latest_played() -> Vec<PathBuf> {
        (0..PLAYED / 10)
            .rev()
            .flat_map(|group| group * 10..group * 10 + 10)
            .map(|rank| path_of(rank, SAME_PLAY))
            .collect()
    }

    /// Every ninth rank played, the next one with an entry of no plays.
    fn few_plays(lib: &[Track]) -> HashMap<PathBuf, PlayStat> {
        let mut plays = HashMap::new();
        for (i, t) in lib.iter().take(N).enumerate() {
            let count = match i * PLAYS % N % 9 {
                0 => 1,
                1 => 0,
                _ => continue,
            };
            let stat = PlayStat {
                plays: count,
                last_played: 1,
            };
            plays.insert(t.path.clone(), stat);
        }
        plays
    }

    /// The unplayed of `few_plays` in path order: the groups from the last to the first.
    fn never_played() -> Vec<PathBuf> {
        (0..N / SAME_PLAY)
            .rev()
            .flat_map(|group| group * SAME_PLAY..(group + 1) * SAME_PLAY)
            .filter(|rank| rank % 9 != 0)
            .map(|rank| path_of(rank, SAME_PLAY))
            .chain((0..UNDATED).map(undated))
            .collect()
    }

    fn spec<'a>(view: LibraryView, plays: &'a HashMap<PathBuf, PlayStat>) -> Spec<'a> {
        Spec {
            view,
            plays: Some(plays),
            ..Spec::default()
        }
    }

    fn paths(c: &Cache, lib: &[Track]) -> Vec<PathBuf> {
        c.shown().iter().map(|&i| lib[i].path.clone()).collect()
    }

    /// A view, its library, its statistics and every candidate in order.
    type Case = (
        LibraryView,
        Vec<Track>,
        HashMap<PathBuf, PlayStat>,
        Vec<PathBuf>,
    );

    /// The three views with a limit.
    fn ranked_views() -> [Case; 3] {
        let (dates, plays) = (library(DATES), library(PLAYS));
        let (of_dates, of_plays) = (statistics(&dates), statistics(&plays));
        [
            (LibraryView::RecentlyAdded, dates, of_dates, by_date()),
            (
                LibraryView::RecentlyPlayed,
                plays.clone(),
                of_plays.clone(),
                latest_played(),
            ),
            (LibraryView::MostPlayed, plays, of_plays, most_played()),
        ]
    }

    #[test]
    fn ranked_views_hold_the_first_200_in_order() {
        for (view, lib, plays, want) in ranked_views() {
            assert!(want.len() > PLACES, "{view:?}");
            let mut c = Cache::default();
            refresh(&mut c, &lib, 1, "", &spec(view, &plays));
            assert_eq!(paths(&c, &lib), want[..PLACES], "{view:?}");
            assert_eq!((c.total, c.matches), (PLACES, PLACES), "{view:?}");
        }
    }

    #[test]
    fn never_played_holds_every_unplayed_track_in_path_order() {
        let lib = library(PLAYS);
        let plays = few_plays(&lib);
        let want = never_played();
        assert!(want.len() > PLACES);
        let mut c = Cache::default();
        refresh(&mut c, &lib, 1, "", &spec(LibraryView::NeverPlayed, &plays));
        assert_eq!(paths(&c, &lib), want);
        assert_eq!(c.total, want.len());
    }

    #[test]
    fn a_search_stays_inside_the_places_of_a_view() {
        for (view, mut lib, plays, want) in ranked_views() {
            // `needle` at places 150 and 205, `twin` at places 2, 150 and 205.
            for t in &mut lib {
                if t.path == want[149] || t.path == want[204] {
                    t.album = Some("needle".into());
                }
                if [1, 149, 204].iter().any(|&p| t.path == want[p]) {
                    t.genre = Some("twin".into());
                }
            }
            let mut c = Cache::default();
            refresh(&mut c, &lib, 1, "needle", &spec(view, &plays));
            assert_eq!(paths(&c, &lib), [want[149].clone()], "{view:?}");
            // What "Add all shown" adds: the view's order, not the library's.
            refresh(&mut c, &lib, 1, "twin", &spec(view, &plays));
            let both = [want[1].clone(), want[149].clone()];
            assert_eq!(paths(&c, &lib), both, "{view:?}");
            assert_eq!(c.matches, 2, "{view:?}");
        }
    }

    #[test]
    fn add_all_shown_adds_the_matches_in_shown_order() {
        for (view, mut lib, plays, want) in ranked_views() {
            // `twin` at places spread over the view, and one beyond its last.
            let places = [1, 2, 77, 149, 180, 204];
            for t in &mut lib {
                if places.iter().any(|&p| t.path == want[p]) {
                    t.genre = Some("twin".into());
                }
            }
            let shown: Vec<PathBuf> = places[..5].iter().map(|&p| want[p].clone()).collect();
            let cfg = Config {
                library_view: view,
                library_roots: vec!["/nonexistent/khz-music".into()],
                ..Config::default()
            };
            let (mut app, _ports) = App::for_test(cfg, None);
            app.library = lib;
            app.library_gen += 1;
            app.play_stats = plays;
            app.ui.library_search = "twin".into();
            let ctx = egui::Context::default();
            app.theme.apply(&ctx);
            let frame = |app: &mut App, events| {
                hint_frame(&ctx, vec2(400.0, 600.0), events, |ui| show(app, ui))
            };
            let found = frame(&mut app, Vec::new());
            let button = found.iter().find(|f| f.0 == "Add all shown");
            let at = button.expect("the button").1.center();
            for pressed in [true, false] {
                let click = egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                };
                frame(&mut app, vec![egui::Event::PointerMoved(at), click]);
            }
            let added: Vec<PathBuf> = app.playlists[app.active]
                .tracks
                .iter()
                .map(|t| t.path.clone())
                .collect();
            assert_eq!(added, shown, "{view:?}");
        }
    }

    #[test]
    fn a_track_that_left_the_library_leaves_every_view() {
        let never = library(PLAYS);
        let few = few_plays(&never);
        let mut views = Vec::from(ranked_views());
        views.push((LibraryView::NeverPlayed, never, few, never_played()));
        for (view, mut lib, plays, mut want) in views {
            let mut c = Cache::default();
            refresh(&mut c, &lib, 1, "", &spec(view, &plays));
            let gone = want.remove(0);
            lib.retain(|t| t.path != gone);
            refresh(&mut c, &lib, 2, "", &spec(view, &plays));
            if view.is_ranked() && view != LibraryView::NeverPlayed {
                // Place 201 moved up to place 200.
                want.truncate(PLACES);
            }
            assert_eq!(paths(&c, &lib), want, "{view:?}");
        }
    }

    /// `view` over four tracks, `song-a` to `song-d`.
    pub(super) fn four_songs(view: LibraryView) -> App {
        let cfg = Config {
            library_view: view,
            library_roots: vec!["/nonexistent/khz-music".into()],
            ..Config::default()
        };
        let (mut app, _ports) = App::for_test(cfg, None);
        app.library = ["a", "b", "c", "d"]
            .map(|n| Track {
                title: Some(format!("song-{n}")),
                ..Track::from_path(format!("/m/{n}.mp3").into())
            })
            .into();
        app.library_gen += 1;
        app
    }

    /// One frame of the panel: all its texts, and the songs of its lines from the top down.
    fn painted(ctx: &egui::Context, app: &mut App) -> (Vec<String>, String) {
        let found = hint_frame(ctx, vec2(400.0, 600.0), Vec::new(), |ui| show(app, ui));
        let mut songs: Vec<(f32, char)> = found
            .iter()
            .filter_map(|(text, whole, _)| {
                let song = text.split_once("song-")?.1.chars().next()?;
                Some((whole.top(), song))
            })
            .collect();
        songs.sort_by(|a, b| a.0.total_cmp(&b.0));
        let songs = songs.into_iter().map(|s| s.1).collect();
        (found.into_iter().map(|f| f.0).collect(), songs)
    }

    #[test]
    fn a_play_shows_at_once_in_the_open_view() {
        let stat = |plays, last_played| PlayStat { plays, last_played };
        // The plays before, the one counted while the view is open, the lines before and after.
        let cases = [
            (
                LibraryView::RecentlyPlayed,
                [('a', 1, 30), ('b', 1, 20), ('c', 1, 10)].as_slice(),
                ('c', 2, 40),
                ("abc", "cab"),
            ),
            (
                LibraryView::MostPlayed,
                &[('a', 3, 30), ('b', 2, 20), ('c', 1, 10)],
                ('c', 2, 40),
                ("abc", "acb"),
            ),
            (
                LibraryView::NeverPlayed,
                &[('a', 1, 30)],
                ('c', 1, 40),
                ("bcd", "bd"),
            ),
        ];
        let path = |n: char| PathBuf::from(format!("/m/{n}.mp3"));
        for (view, before, play, (first, then)) in cases {
            let mut app = four_songs(view);
            for &(n, plays, time) in before {
                app.play_stats.insert(path(n), stat(plays, time));
            }
            let ctx = egui::Context::default();
            app.theme.apply(&ctx);
            painted(&ctx, &mut app);
            assert_eq!(painted(&ctx, &mut app).1, first, "{view:?}");
            app.play_stats.insert(path(play.0), stat(play.1, play.2));
            app.play_stats_gen += 1;
            assert_eq!(painted(&ctx, &mut app).1, then, "{view:?}");
        }
    }

    #[test]
    fn a_view_of_nothing_played_says_so() {
        for view in [LibraryView::RecentlyPlayed, LibraryView::MostPlayed] {
            let mut app = four_songs(view);
            let ctx = egui::Context::default();
            app.theme.apply(&ctx);
            painted(&ctx, &mut app);
            let (texts, songs) = painted(&ctx, &mut app);
            assert_eq!(songs, "", "{view:?}");
            assert!(
                texts.iter().any(|t| t.starts_with("Nothing played yet.")),
                "{view:?}: {texts:?}"
            );
        }
    }

    /// The tree as text: one line per row of `all_rows`, then the counts.
    fn render(lib: &[Track], query: &str, spec: &Spec) -> String {
        let mut c = Cache::default();
        refresh(&mut c, lib, 1, query, spec);
        let mut out = String::new();
        for row in c.all_rows() {
            out += &match row {
                Row::Group(i) => {
                    let g = &c.groups[i];
                    format!("{} {:?} {:?} {}\n", g.depth, g.id, g.label, g.tracks.len())
                }
                Row::Track(i) => format!("{}\n", lib[i].path.display()),
            };
        }
        out + &format!("matches {} shown {:?}\n", c.matches, c.shown())
    }

    /// Every old view of `mixed()`, with and without a search, Track list by each sort.
    /// `base` gives what a view takes beside its settings.
    fn old_views(base: Spec) -> String {
        let (lib, roots) = mixed();
        let mut out = String::new();
        for view in &LibraryView::ALL[..5] {
            let listed = *view == LibraryView::TrackList;
            let sorts: &[TrackSort] = if listed {
                &TrackSort::ALL
            } else {
                &[TrackSort::Artist]
            };
            let orders: &[bool] = if listed { &[false, true] } else { &[false] };
            for &sort in sorts {
                for &desc in orders {
                    for query in ["", "rock"] {
                        let spec = Spec {
                            view: *view,
                            sort,
                            desc,
                            roots: &roots,
                            ..base
                        };
                        out += &format!("== {view:?} {sort:?} desc {desc} {query:?}\n");
                        out += &render(&lib, query, &spec);
                    }
                }
            }
        }
        out
    }

    #[test]
    fn old_views_are_as_before() {
        assert_eq!(old_views(Spec::default()), OLD_VIEWS);
    }

    #[test]
    fn statistics_change_no_old_view() {
        let (lib, _) = mixed();
        let stat = PlayStat {
            plays: 1,
            last_played: 1,
        };
        let plays: HashMap<PathBuf, PlayStat> = lib
            .iter()
            .step_by(2)
            .map(|t| (t.path.clone(), stat))
            .collect();
        let played = Spec {
            plays: Some(&plays),
            plays_gen: 1,
            ..Spec::default()
        };
        assert_eq!(old_views(played), OLD_VIEWS);
    }

    /// `old_views` as the code before the statistic views printed it.
    const OLD_VIEWS: &str = r#"== ArtistAlbum Artist desc false ""
0 "\u{1f}alpha" "Alpha  (3)" 0
1 "\u{1f}alpha\u{1f}a1" "A1" 2
/m/Alpha/A1/1.mp3
/m/Alpha/A1/2.mp3
1 "\u{1f}alpha\u{1f}a2" "A2" 1
/m/Alpha/A2/1.mp3
0 "\u{1f}beta" "beta  (1)" 0
1 "\u{1f}beta\u{1f}b1" "B1" 1
/m/beta/B1/1.mp3
0 "\u{1f}delta" "Delta  (1)" 0
1 "\u{1f}delta\u{1f}d1" "D1" 1
/n/root.mp3
0 "\u{1f}unknown artist" "Unknown Artist  (2)" 0
1 "\u{1f}unknown artist\u{1f}unknown album" "Unknown Album" 2
/m/plain.mp3
/outside/loose.mp3
0 "\u{1f}кино" "Кино  (1)" 0
1 "\u{1f}кино\u{1f}звезда" "Звезда" 1
/n/nested/deep/x.mp3
matches 8 shown [0, 1, 2, 3, 7, 5, 6, 4]
== ArtistAlbum Artist desc false "rock"
0 "\u{1f}alpha" "Alpha  (2)" 0
1 "\u{1f}alpha\u{1f}a1" "A1" 2
/m/Alpha/A1/1.mp3
/m/Alpha/A1/2.mp3
0 "\u{1f}delta" "Delta  (1)" 0
1 "\u{1f}delta\u{1f}d1" "D1" 1
/n/root.mp3
matches 3 shown [0, 1, 7]
== AlbumList Artist desc false ""
0 "\u{1f}alpha\u{1f}a1" "Alpha - A1" 2
/m/Alpha/A1/1.mp3
/m/Alpha/A1/2.mp3
0 "\u{1f}alpha\u{1f}a2" "Alpha - A2" 1
/m/Alpha/A2/1.mp3
0 "\u{1f}beta\u{1f}b1" "beta - B1" 1
/m/beta/B1/1.mp3
0 "\u{1f}delta\u{1f}d1" "Delta - D1" 1
/n/root.mp3
0 "\u{1f}unknown artist\u{1f}unknown album" "Unknown Artist - Unknown Album" 2
/m/plain.mp3
/outside/loose.mp3
0 "\u{1f}кино\u{1f}звезда" "Кино - Звезда" 1
/n/nested/deep/x.mp3
matches 8 shown [0, 1, 2, 3, 7, 5, 6, 4]
== AlbumList Artist desc false "rock"
0 "\u{1f}alpha\u{1f}a1" "Alpha - A1" 2
/m/Alpha/A1/1.mp3
/m/Alpha/A1/2.mp3
0 "\u{1f}delta\u{1f}d1" "Delta - D1" 1
/n/root.mp3
matches 3 shown [0, 1, 7]
== FolderTree Artist desc false ""
0 "\u{1f}/m" "/m" 1
1 "\u{1f}/m\u{1f}Alpha" "Alpha" 0
2 "\u{1f}/m\u{1f}Alpha\u{1f}A1" "A1" 2
/m/Alpha/A1/1.mp3
/m/Alpha/A1/2.mp3
2 "\u{1f}/m\u{1f}Alpha\u{1f}A2" "A2" 1
/m/Alpha/A2/1.mp3
1 "\u{1f}/m\u{1f}beta" "beta" 0
2 "\u{1f}/m\u{1f}beta\u{1f}B1" "B1" 1
/m/beta/B1/1.mp3
/m/plain.mp3
0 "\u{1f}/n" "/n" 1
1 "\u{1f}/n\u{1f}nested" "nested" 0
2 "\u{1f}/n\u{1f}nested\u{1f}deep" "deep" 1
/n/nested/deep/x.mp3
/n/root.mp3
0 "\u{1f}" "Other" 0
1 "\u{1f}\u{1f}/outside" "/outside" 1
/outside/loose.mp3
matches 8 shown [0, 1, 2, 3, 5, 4, 7, 6]
== FolderTree Artist desc false "rock"
0 "\u{1f}/m" "/m" 0
1 "\u{1f}/m\u{1f}Alpha" "Alpha" 0
2 "\u{1f}/m\u{1f}Alpha\u{1f}A1" "A1" 2
/m/Alpha/A1/1.mp3
/m/Alpha/A1/2.mp3
0 "\u{1f}/n" "/n" 1
/n/root.mp3
matches 3 shown [0, 1, 7]
== TrackList Artist desc false ""
/m/Alpha/A1/1.mp3
/m/Alpha/A1/2.mp3
/m/Alpha/A2/1.mp3
/m/beta/B1/1.mp3
/n/root.mp3
/m/plain.mp3
/outside/loose.mp3
/n/nested/deep/x.mp3
matches 8 shown [0, 1, 2, 3, 7, 5, 6, 4]
== TrackList Artist desc false "rock"
/m/Alpha/A1/1.mp3
/m/Alpha/A1/2.mp3
/n/root.mp3
matches 3 shown [0, 1, 7]
== TrackList Artist desc true ""
/n/nested/deep/x.mp3
/m/plain.mp3
/outside/loose.mp3
/n/root.mp3
/m/beta/B1/1.mp3
/m/Alpha/A1/1.mp3
/m/Alpha/A1/2.mp3
/m/Alpha/A2/1.mp3
matches 8 shown [4, 5, 6, 7, 3, 0, 1, 2]
== TrackList Artist desc true "rock"
/n/root.mp3
/m/Alpha/A1/1.mp3
/m/Alpha/A1/2.mp3
matches 3 shown [7, 0, 1]
== TrackList Title desc false ""
/m/Alpha/A1/1.mp3
/m/Alpha/A2/1.mp3
/m/beta/B1/1.mp3
/m/Alpha/A1/2.mp3
/outside/loose.mp3
/m/plain.mp3
/n/root.mp3
/n/nested/deep/x.mp3
matches 8 shown [0, 2, 3, 1, 6, 5, 7, 4]
== TrackList Title desc false "rock"
/m/Alpha/A1/1.mp3
/m/Alpha/A1/2.mp3
/n/root.mp3
matches 3 shown [0, 1, 7]
== TrackList Title desc true ""
/n/nested/deep/x.mp3
/n/root.mp3
/m/plain.mp3
/outside/loose.mp3
/m/Alpha/A1/2.mp3
/m/Alpha/A1/1.mp3
/m/Alpha/A2/1.mp3
/m/beta/B1/1.mp3
matches 8 shown [4, 7, 5, 6, 1, 0, 2, 3]
== TrackList Title desc true "rock"
/n/root.mp3
/m/Alpha/A1/2.mp3
/m/Alpha/A1/1.mp3
matches 3 shown [7, 1, 0]
== TrackList Album desc false ""
/m/Alpha/A1/1.mp3
/m/Alpha/A1/2.mp3
/m/Alpha/A2/1.mp3
/m/beta/B1/1.mp3
/n/root.mp3
/m/plain.mp3
/outside/loose.mp3
/n/nested/deep/x.mp3
matches 8 shown [0, 1, 2, 3, 7, 5, 6, 4]
== TrackList Album desc false "rock"
/m/Alpha/A1/1.mp3
/m/Alpha/A1/2.mp3
/n/root.mp3
matches 3 shown [0, 1, 7]
== TrackList Album desc true ""
/n/nested/deep/x.mp3
/m/plain.mp3
/outside/loose.mp3
/n/root.mp3
/m/beta/B1/1.mp3
/m/Alpha/A2/1.mp3
/m/Alpha/A1/1.mp3
/m/Alpha/A1/2.mp3
matches 8 shown [4, 5, 6, 7, 3, 2, 0, 1]
== TrackList Album desc true "rock"
/n/root.mp3
/m/Alpha/A1/1.mp3
/m/Alpha/A1/2.mp3
matches 3 shown [7, 0, 1]
== TrackList Duration desc false ""
/m/beta/B1/1.mp3
/m/Alpha/A1/1.mp3
/n/root.mp3
/n/nested/deep/x.mp3
/m/Alpha/A2/1.mp3
/m/Alpha/A1/2.mp3
/m/plain.mp3
/outside/loose.mp3
matches 8 shown [3, 0, 7, 4, 2, 1, 5, 6]
== TrackList Duration desc false "rock"
/m/Alpha/A1/1.mp3
/n/root.mp3
/m/Alpha/A1/2.mp3
matches 3 shown [0, 7, 1]
== TrackList Duration desc true ""
/m/Alpha/A2/1.mp3
/n/nested/deep/x.mp3
/n/root.mp3
/m/Alpha/A1/1.mp3
/m/beta/B1/1.mp3
/m/Alpha/A1/2.mp3
/m/plain.mp3
/outside/loose.mp3
matches 8 shown [2, 4, 7, 0, 3, 1, 5, 6]
== TrackList Duration desc true "rock"
/n/root.mp3
/m/Alpha/A1/1.mp3
/m/Alpha/A1/2.mp3
matches 3 shown [7, 0, 1]
== TrackList Added desc false ""
/m/Alpha/A1/1.mp3
/m/Alpha/A2/1.mp3
/n/nested/deep/x.mp3
/m/Alpha/A1/2.mp3
/m/beta/B1/1.mp3
/n/root.mp3
/m/plain.mp3
/outside/loose.mp3
matches 8 shown [0, 2, 4, 1, 3, 7, 5, 6]
== TrackList Added desc false "rock"
/m/Alpha/A1/1.mp3
/m/Alpha/A1/2.mp3
/n/root.mp3
matches 3 shown [0, 1, 7]
== TrackList Added desc true ""
/n/nested/deep/x.mp3
/m/Alpha/A2/1.mp3
/m/Alpha/A1/1.mp3
/m/Alpha/A1/2.mp3
/m/beta/B1/1.mp3
/n/root.mp3
/m/plain.mp3
/outside/loose.mp3
matches 8 shown [4, 2, 0, 1, 3, 7, 5, 6]
== TrackList Added desc true "rock"
/m/Alpha/A1/1.mp3
/m/Alpha/A1/2.mp3
/n/root.mp3
matches 3 shown [0, 1, 7]
== GenreArtistAlbum Artist desc false ""
0 "\u{1f}pop" "Pop  (1)" 0
1 "\u{1f}pop\u{1f}beta" "beta  (1)" 0
2 "\u{1f}pop\u{1f}beta\u{1f}b1" "B1" 1
/m/beta/B1/1.mp3
0 "\u{1f}rock" "Rock  (3)" 0
1 "\u{1f}rock\u{1f}alpha" "Alpha  (2)" 0
2 "\u{1f}rock\u{1f}alpha\u{1f}a1" "A1" 2
/m/Alpha/A1/1.mp3
/m/Alpha/A1/2.mp3
1 "\u{1f}rock\u{1f}delta" "Delta  (1)" 0
2 "\u{1f}rock\u{1f}delta\u{1f}d1" "D1" 1
/n/root.mp3
0 "\u{1f}" "(no genre)  (4)" 0
1 "\u{1f}\u{1f}alpha" "Alpha  (1)" 0
2 "\u{1f}\u{1f}alpha\u{1f}a2" "A2" 1
/m/Alpha/A2/1.mp3
1 "\u{1f}\u{1f}unknown artist" "Unknown Artist  (2)" 0
2 "\u{1f}\u{1f}unknown artist\u{1f}unknown album" "Unknown Album" 2
/m/plain.mp3
/outside/loose.mp3
1 "\u{1f}\u{1f}кино" "Кино  (1)" 0
2 "\u{1f}\u{1f}кино\u{1f}звезда" "Звезда" 1
/n/nested/deep/x.mp3
matches 8 shown [3, 0, 1, 7, 2, 5, 6, 4]
== GenreArtistAlbum Artist desc false "rock"
0 "\u{1f}rock" "Rock  (3)" 0
1 "\u{1f}rock\u{1f}alpha" "Alpha  (2)" 0
2 "\u{1f}rock\u{1f}alpha\u{1f}a1" "A1" 2
/m/Alpha/A1/1.mp3
/m/Alpha/A1/2.mp3
1 "\u{1f}rock\u{1f}delta" "Delta  (1)" 0
2 "\u{1f}rock\u{1f}delta\u{1f}d1" "D1" 1
/n/root.mp3
matches 3 shown [0, 1, 7]
"#;
}
