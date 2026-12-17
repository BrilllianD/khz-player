//! Settings window (Ctrl+P): a section list (Library, Playback, Audio, Appearance, Downloads) and
//! one function per section.

use std::path::{Path, PathBuf};

use egui::{Id, Modal, RichText};

use crate::app::App;
use crate::config::Visualization;
use crate::dialog::Purpose;

#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(test, derive(Debug))]
enum Section {
    Library,
    Playback,
    Audio,
    Appearance,
    Downloads,
}

const SECTIONS: [(Section, &str); 5] = [
    (Section::Library, "Library"),
    (Section::Playback, "Playback"),
    (Section::Audio, "Audio"),
    (Section::Appearance, "Appearance"),
    (Section::Downloads, "Downloads"),
];

fn font_id() -> Id {
    Id::new("settings-font")
}

fn dl_folder_id() -> Id {
    Id::new("settings-dl-folder")
}

fn devices_id() -> Id {
    Id::new("settings-devices")
}

/// egui's `SeparatorStyle` default spacing (`widget_style.rs`).
const SPLIT_SPACING: f32 = 6.0;

/// Two columns with a vertical line between them. The line is painted over the row's own
/// height: `ui.separator()` in a horizontal layout asks for the whole available height and
/// stretches a modal past the window.
/// Returns the x of the painted line.
fn split_row(
    ui: &mut egui::Ui,
    left: impl FnOnce(&mut egui::Ui),
    right: impl FnOnce(&mut egui::Ui),
) -> f32 {
    let row = ui.horizontal_top(|ui| {
        ui.vertical(left);
        let x = ui.cursor().left() + SPLIT_SPACING / 2.0;
        // Like a widget, so the item spacing follows the slot as it did after `ui.separator()`.
        ui.allocate_space(egui::vec2(SPLIT_SPACING, 0.0));
        ui.vertical(right);
        x
    });
    let stroke = ui.visuals().widgets.noninteractive.bg_stroke;
    ui.painter().vline(row.inner, row.response.rect.y_range(), stroke);
    row.inner
}

/// What `section_split` laid out: the line and the list items, in `SECTIONS` order. Only the
/// tests read it.
#[cfg_attr(not(test), allow(dead_code))]
struct Split {
    line_x: f32,
    items: Vec<egui::Response>,
}

/// The section list on the left, the chosen section on the right. A click in the list shows
/// its section in the same frame.
fn section_split(
    ui: &mut egui::Ui,
    section: &mut Section,
    content: impl FnOnce(&mut egui::Ui, Section),
) -> Split {
    let sel = std::cell::Cell::new(*section);
    let mut items = Vec::with_capacity(SECTIONS.len());
    let line_x = split_row(
        ui,
        |ui| {
            // A selectable is frameless at rest and framed when hovered; egui sizes the framed
            // button 2 * stroke larger on both axes. Reserve the framed size so hover moves nothing.
            let size = SECTIONS
                .iter()
                .map(|(_, l)| steady_size(ui, l))
                .fold(egui::Vec2::ZERO, egui::Vec2::max);
            for (s, label) in SECTIONS {
                let r = ui.add(egui::Button::selectable(sel.get() == s, label).min_size(size));
                if r.clicked() {
                    sel.set(s);
                }
                items.push(r);
            }
        },
        |ui| content(ui, sel.get()),
    );
    *section = sel.get();
    Split { line_x, items }
}

/// The size of the framed selectable `text`: egui frames it when hovered or selected and then
/// sizes it by the stroke width on both sides and both axes, so reserve the widest stroke at
/// rest too. The height is clamped to `interact_size.y` as egui does.
fn steady_size(ui: &egui::Ui, text: &str) -> egui::Vec2 {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font, egui::Color32::PLACEHOLDER)
        .size();
    let w = &ui.visuals().widgets;
    let stroke = [w.inactive, w.hovered, w.active, w.open]
        .iter()
        .map(|v| v.bg_stroke.width)
        .fold(0.0, f32::max);
    let sp = ui.spacing();
    egui::vec2(
        galley.x + 2.0 * sp.button_padding.x + 2.0 * stroke,
        (galley.y + 2.0 * sp.button_padding.y + 2.0 * stroke).max(sp.interact_size.y),
    )
}

/// A selectable button whose size does not change when it is hovered (see `steady_size`).
fn steady_selectable(ui: &mut egui::Ui, selected: bool, text: &str) -> egui::Response {
    ui.add(egui::Button::selectable(selected, text).min_size(steady_size(ui, text)))
}

/// The Visualization choices, in order; a click sets `*v`.
fn visualization_row(ui: &mut egui::Ui, v: &mut Visualization) -> Vec<egui::Response> {
    let mut out = Vec::with_capacity(3);
    for (choice, label) in [
        (Visualization::Bars, "Bars"),
        (Visualization::Scope, "Scope"),
        (Visualization::Off, "Off"),
    ] {
        let r = steady_selectable(ui, *v == choice, label);
        if r.clicked() {
            *v = choice;
        }
        out.push(r);
    }
    out
}

pub fn show(app: &mut App, ctx: &egui::Context) {
    if !app.settings_open {
        return;
    }
    let section_id = Id::new("settings-section");
    let mut section = ctx
        .data(|d| d.get_temp::<Section>(section_id))
        .unwrap_or(Section::Library);
    let mut close = false;

    let resp = Modal::new(Id::new("settings")).show(ctx, |ui| {
        ui.set_width(560.0);
        ui.label(RichText::new("Settings").strong());
        ui.separator();

        section_split(ui, &mut section, |ui, s| match s {
            Section::Library => library(app, ui),
            Section::Playback => playback(app, ui),
            Section::Audio => audio(app, ui),
            Section::Appearance => appearance(app, ui),
            Section::Downloads => downloads(app, ui),
        });

        ui.separator();
        if ui.button("Close").clicked() {
            close = true;
        }
    });

    ctx.data_mut(|d| d.insert_temp(section_id, section));
    if close || resp.should_close() {
        app.settings_open = false;
        ctx.data_mut(|d| {
            d.remove::<String>(font_id());
            d.remove::<String>(dl_folder_id());
            d.remove::<Vec<(String, String)>>(devices_id());
        });
    }
}

fn library(app: &mut App, ui: &mut egui::Ui) {
    let scanning = app.scan_progress.is_some();
    let mut remove: Option<usize> = None;
    let mut add_folder = false;
    let mut rescan = false;
    let mut reread = false;
    let mut clear_covers = false;

    ui.label(RichText::new("Library folders").strong());
    for (i, root) in app.cfg.library_roots.iter().enumerate() {
        ui.horizontal(|ui| {
            if ui.button("Remove").clicked() {
                remove = Some(i);
            }
            ui.label(root.display().to_string());
        });
    }
    ui.horizontal(|ui| {
        if ui.button("Add folder…").clicked() {
            add_folder = true;
        }
        if ui
            .add_enabled(!scanning, egui::Button::new("Rescan now"))
            .clicked()
        {
            rescan = true;
        }
        if ui
            .add_enabled(!scanning, egui::Button::new("Re-read all tags"))
            .on_hover_text(
                "Read the tags of every file again, also files whose size and time did not change",
            )
            .clicked()
        {
            reread = true;
        }
        if ui.button("Clear cover cache").clicked() {
            clear_covers = true;
        }
    });

    if let Some(i) = remove {
        app.cfg.library_roots.remove(i);
        app.mark_cfg();
    }
    if add_folder {
        app.open_dialog(Purpose::LibraryRoot);
    }
    if rescan {
        app.rescan();
    }
    if reread {
        app.reread_tags();
    }
    if clear_covers {
        match crate::library::art::clear_cache(app.cover.as_deref()) {
            Ok(()) => app.notice("Cover cache cleared"),
            Err(e) => app.toast(format!("Clear cover cache: {e}")),
        }
    }
}

fn playback(app: &mut App, ui: &mut egui::Ui) {
    if ui.checkbox(&mut app.cfg.gapless, "Gapless playback").changed() {
        app.mark_cfg();
        app.refresh_prefetch();
    }
    let mut video_on = app.cfg.video.enabled;
    if ui.checkbox(&mut video_on, "Play video in a separate window").changed() {
        app.set_video_enabled(video_on);
    }
    let video_hint = match app.video_error() {
        Some(e) => format!("Video unavailable: {e}. Video files play as audio."),
        None => "Alt+V raises the video window.".to_string(),
    };
    ui.label(RichText::new(video_hint).color(app.theme.text_dim));
    let mut toggle = false;
    ui.horizontal(|ui| {
        ui.label("Sleep timer");
        let mut m = app.cfg.sleep_minutes;
        if ui
            .add(egui::DragValue::new(&mut m).range(1..=480).suffix(" min"))
            .changed()
        {
            app.cfg.sleep_minutes = m;
            app.mark_cfg();
        }
        let label = if app.sleep_running() { "Cancel" } else { "Start" };
        toggle = ui.button(label).clicked();
    });
    ui.label(
        RichText::new("Ctrl+S starts or cancels. Fades out over 10 s, then pauses.")
            .color(app.theme.text_dim),
    );
    if toggle {
        app.toggle_sleep();
    }
    if ui
        .checkbox(&mut app.cfg.notify_track_change, "Notify on track change")
        .changed()
    {
        app.mark_cfg();
    }
    ui.label(RichText::new("Only while the window is unfocused.").color(app.theme.text_dim));
}

fn audio(app: &mut App, ui: &mut egui::Ui) {
    use crate::config::ReplayGainMode as M;
    ui.label(RichText::new("ReplayGain").strong());
    let mut mode = app.cfg.replaygain.mode;
    ui.horizontal(|ui| {
        ui.label("Mode");
        let shown = match mode {
            M::Off => "Off",
            M::Track => "Track",
            M::Album => "Album",
            M::Auto => "Auto (album; track when shuffled)",
        };
        egui::ComboBox::from_id_salt("rg-mode")
            .selected_text(shown)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut mode, M::Off, "Off");
                ui.selectable_value(&mut mode, M::Track, "Track");
                ui.selectable_value(&mut mode, M::Album, "Album");
                ui.selectable_value(&mut mode, M::Auto, "Auto (album; track when shuffled)");
            });
    });
    if mode != app.cfg.replaygain.mode {
        app.cfg.replaygain.mode = mode;
        app.mark_cfg();
        app.publish_replay_gain();
    }
    ui.add_enabled_ui(mode != M::Off, |ui| {
        let mut preamp = app.cfg.replaygain.preamp_db;
        let mut untagged = app.cfg.replaygain.untagged_db;
        let mut changed = false;
        for (label, v) in [("Preamp", &mut preamp), ("Untagged tracks", &mut untagged)] {
            ui.horizontal(|ui| {
                ui.label(label);
                changed |= ui
                    .add(egui::Slider::new(v, -15.0..=15.0).step_by(0.5).suffix(" dB"))
                    .changed();
            });
        }
        if changed {
            app.cfg.replaygain.preamp_db = preamp;
            app.cfg.replaygain.untagged_db = untagged;
            app.mark_cfg();
            app.publish_replay_gain();
        }
    });
    ui.label(RichText::new("Peaks are never clipped.").color(app.theme.text_dim));
    ui.separator();
    // Listing makes a new sound-server client: once per settings session, not per frame.
    let cached = ui
        .ctx()
        .data_mut(|d| d.get_temp::<Vec<(String, String)>>(devices_id()));
    let devices = cached.unwrap_or_else(|| {
        let list = crate::audio::output::list_devices();
        ui.ctx()
            .data_mut(|d| d.insert_temp(devices_id(), list.clone()));
        list
    });
    let mut sel = app.cfg.output_device.clone();
    ui.horizontal(|ui| {
        ui.label("Output device");
        let shown = match &sel {
            None => "System default".to_owned(),
            Some(id) => devices
                .iter()
                .find(|(i, _)| i == id)
                .map(|(_, desc)| desc.clone())
                .unwrap_or_else(|| format!("{id} (not available)")),
        };
        egui::ComboBox::from_id_salt("output-device")
            .selected_text(shown)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut sel, None, "System default");
                for (id, desc) in &devices {
                    ui.selectable_value(&mut sel, Some(id.clone()), desc);
                }
            });
        if ui.small_button("Refresh").clicked() {
            ui.ctx()
                .data_mut(|d| d.remove::<Vec<(String, String)>>(devices_id()));
        }
    });
    if sel != app.cfg.output_device {
        app.cfg.output_device = sel;
        app.mark_cfg();
        app.switch_output();
    }
}

fn appearance(app: &mut App, ui: &mut egui::Ui) {
    let dim = app.theme.text_dim;
    let mut follow = app.cfg.follow_omarchy_theme;
    let mut font_text: String = ui.ctx().data_mut(|d| {
        d.get_temp_mut_or_insert_with(font_id(), || {
            app.cfg
                .font_path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default()
        })
        .clone()
    });

    if ui.checkbox(&mut follow, "Follow Omarchy theme").changed() {
        app.set_follow_theme(follow);
    }
    if app.cfg.follow_omarchy_theme && app.theme.is_builtin() {
        ui.label(
            RichText::new("No usable Omarchy colors.toml found; showing the Winamp colors")
                .small()
                .color(dim),
        );
    }
    if ui.checkbox(&mut app.cfg.double_size, "Double size (Ctrl+D)").changed() {
        app.mark_cfg();
    }
    ui.horizontal(|ui| {
        ui.label("Animation frame rate");
        let mut fps = app.cfg.animation_fps;
        if ui.add(egui::Slider::new(&mut fps, 10..=60)).changed() {
            app.cfg.animation_fps = fps;
            app.mark_cfg();
        }
    });
    if ui
        .checkbox(&mut app.cfg.time_remaining, "Show remaining time")
        .changed()
    {
        app.mark_cfg();
    }
    if ui.checkbox(&mut app.cfg.show_cover, "Show cover").changed() {
        app.mark_cfg();
    }
    ui.horizontal(|ui| {
        ui.label("Visualization");
        let mut v = app.cfg.visualization;
        visualization_row(ui, &mut v);
        if v != app.cfg.visualization {
            app.cfg.visualization = v;
            app.mark_cfg();
        }
    });
    ui.horizontal(|ui| {
        ui.label("Font file");
        ui.label(RichText::new("applies after restart").color(dim));
    });
    let te = ui.add(
        egui::TextEdit::singleline(&mut font_text)
            .hint_text("empty = automatic Nerd Font")
            .desired_width(f32::INFINITY),
    );
    if te.changed() {
        let t = font_text.trim();
        app.cfg.font_path = (!t.is_empty()).then(|| PathBuf::from(t));
        app.mark_cfg();
    }
    let check_id = Id::new("settings-font-check");
    let text = font_text.trim();
    let cached: Option<(String, Option<String>)> = ui.ctx().data(|d| d.get_temp(check_id));
    let rejected = match cached {
        Some((t, r)) if t == text => r,
        _ => {
            let r = (!text.is_empty())
                .then(|| crate::fonts::rejection(Path::new(text)))
                .flatten();
            ui.ctx()
                .data_mut(|d| d.insert_temp(check_id, (text.to_owned(), r.clone())));
            r
        }
    };
    if let Some(msg) = rejected {
        ui.label(RichText::new(msg).color(app.theme.warn));
    }
    ui.ctx().data_mut(|d| d.insert_temp(font_id(), font_text));
}

fn downloads(app: &mut App, ui: &mut egui::Ui) {
    let dim = app.theme.text_dim;
    let mut folder: String = ui.ctx().data_mut(|d| {
        d.get_temp_mut_or_insert_with(dl_folder_id(), || {
            app.cfg
                .download
                .folder
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default()
        })
        .clone()
    });
    ui.label("Download folder");
    let te = ui.add(
        egui::TextEdit::singleline(&mut folder)
            .hint_text("empty = <first library folder>/Downloads")
            .desired_width(f32::INFINITY),
    );
    if te.changed() {
        let t = folder.trim();
        app.cfg.download.folder = (!t.is_empty()).then(|| PathBuf::from(t));
        app.mark_cfg();
    }
    ui.ctx().data_mut(|d| d.insert_temp(dl_folder_id(), folder));
    if ui
        .checkbox(
            &mut app.cfg.download.keep_video,
            "Keep video by default (prompt checkbox)",
        )
        .changed()
    {
        app.mark_cfg();
    }
    ui.horizontal(|ui| {
        ui.label("Highest video height");
        let mut h = app.cfg.download.max_height;
        if ui
            .add(egui::DragValue::new(&mut h).range(144..=4320).suffix("p"))
            .changed()
        {
            app.cfg.download.max_height = h;
            app.mark_cfg();
        }
    });
    if ui
        .checkbox(&mut app.cfg.download.playlist, "Download whole playlists")
        .changed()
    {
        app.mark_cfg();
    }
    ui.label(RichText::new("Off: a playlist URL downloads the linked item only.").color(dim));
    ui.separator();
    ui.label(RichText::new("Tools").strong());
    let tools = app.tool_status().map(super::jobs_dialog::tool_lines);
    let theme = app.theme.clone();
    super::jobs_dialog::tools_ui(ui, tools, &theme);
    ui.label(RichText::new("Your yt-dlp config file applies.").color(dim));
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, PointerButton, Pos2, Rect};

    const SCREEN: egui::Vec2 = egui::vec2(798.0, 1048.0);

    /// Index and width of the widest `SECTIONS` label: only hovering it can widen the list.
    fn widest(ctx: &egui::Context) -> (usize, f32) {
        let font = egui::TextStyle::Button.resolve(&ctx.global_style());
        let mut best = (0, 0.0);
        for (i, (_, label)) in SECTIONS.iter().enumerate() {
            let w = ctx
                .fonts_mut(|f| {
                    f.layout_no_wrap((*label).to_owned(), font.clone(), egui::Color32::WHITE)
                })
                .size()
                .x;
            if w > best.1 {
                best = (i, w);
            }
        }
        best
    }

    /// A context styled like the app: its visuals (stroke widths decide how egui sizes a framed
    /// button) and spacing.
    fn ctx() -> egui::Context {
        let ctx = egui::Context::default();
        crate::theme::Theme::winamp().apply(&ctx);
        ctx
    }

    /// `ctx()` with a font taller than `interact_size.y`, as the app's Nerd Font is: both the
    /// framed and the unframed button heights are then decided by the text, not the clamp.
    fn tall_ctx() -> egui::Context {
        let ctx = ctx();
        ctx.all_styles_mut(|st| {
            for ts in [egui::TextStyle::Button, egui::TextStyle::Body] {
                st.text_styles.insert(ts, egui::FontId::proportional(18.0));
            }
        });
        ctx
    }

    fn frame(ctx: &egui::Context, events: Vec<Event>, ui_fn: impl FnMut(&mut egui::Ui)) {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, SCREEN)),
            events,
            ..Default::default()
        };
        let mut ui_fn = ui_fn;
        ctx.run_ui(input, |ui| ui_fn(ui)).drop_without_applying_deltas();
    }

    /// Rects of the interesting widgets of one modal frame.
    #[derive(PartialEq, Debug)]
    struct Rects {
        modal: Rect,
        right: Rect,
        close: Rect,
        shown: Section,
        items: Vec<Rect>,
        line_x: f32,
        /// Index of the list item egui reports hovered.
        hovered: Option<usize>,
        /// How many list items egui reports hovered.
        hover_count: usize,
    }

    fn modal_frame(ctx: &egui::Context, events: Vec<Event>, section: &mut Section) -> Rects {
        let mut out = None;
        frame(ctx, events, |ui| {
            let r = Modal::new(Id::new("t")).show(ui.ctx(), |ui| {
                ui.set_width(560.0);
                ui.label("Settings");
                ui.separator();
                let mut right = Rect::NOTHING;
                let mut shown = Section::Library;
                let split = section_split(ui, section, |ui, s| {
                    shown = s;
                    right = ui.label("right column").rect;
                });
                ui.separator();
                let close = ui.button("Close").rect;
                (right, close, shown, split)
            });
            let (right, close, shown, split) = r.inner;
            out = Some(Rects {
                modal: r.response.rect,
                right,
                close,
                shown,
                items: split.items.iter().map(|i| i.rect).collect(),
                line_x: split.line_x,
                hovered: split.items.iter().position(|i| i.hovered()),
                hover_count: split.items.iter().filter(|i| i.hovered()).count(),
            });
        });
        out.unwrap()
    }

    fn settle(ctx: &egui::Context, events: Vec<Event>, section: &mut Section) -> Rects {
        let mut r = modal_frame(ctx, events, section);
        for _ in 0..4 {
            r = modal_frame(ctx, Vec::new(), section);
        }
        r
    }

    /// Center of the section list item `i`, from the rendered rects.
    fn item(r: &Rects, i: usize) -> Pos2 {
        r.items[i].center()
    }

    #[test]
    fn split_row_modal_fits_screen() {
        let ctx = ctx();
        let mut section = Section::Library;
        let rest = settle(&ctx, Vec::new(), &mut section);
        // With `ui.separator()` the modal grows once a list item is hovered.
        let r = settle(&ctx, vec![Event::PointerMoved(item(&rest, widest(&ctx).0))], &mut section);
        assert!(r.modal.height() < 300.0, "modal too tall: {:?}", r.modal);
        assert!(
            Rect::from_min_size(Pos2::ZERO, SCREEN).contains_rect(r.modal),
            "modal off screen: {:?}",
            r.modal
        );
    }

    #[test]
    fn right_column_keeps_its_gap_to_the_line() {
        let ctx = ctx();
        let mut section = Section::Library;
        let r = settle(&ctx, Vec::new(), &mut section);
        // Left column (its framed width), item spacing, then half the slot to the line, and the
        // other half plus item spacing to the right column.
        let st = ctx.global_style();
        let stroke = 1.0; // the app visuals' widest `bg_stroke`, as in `steady_size`
        let left_right =
            r.close.left() + widest(&ctx).1 + 2.0 * st.spacing.button_padding.x + 2.0 * stroke;
        let line = left_right + st.spacing.item_spacing.x + SPLIT_SPACING / 2.0;
        assert!((r.line_x - line).abs() < 1.0, "line at {}, want {line}", r.line_x);
        let gap = SPLIT_SPACING / 2.0 + st.spacing.item_spacing.x;
        assert!(
            (r.right.left() - r.line_x - gap).abs() < 1.0,
            "gap right of the line {}, want {gap}",
            r.right.left() - r.line_x
        );
    }

    #[test]
    fn hover_moves_nothing() {
        let ctx = ctx();
        let mut section = Section::Library;
        let rest = settle(&ctx, Vec::new(), &mut section);
        for i in 0..SECTIONS.len() {
            let pointer = item(&rest, i);
            let hovered = settle(&ctx, vec![Event::PointerMoved(pointer)], &mut section);
            assert!(hovered.items[i].contains(pointer), "pointer outside item {i}");
            assert_eq!(hovered.hover_count, 1, "not exactly one item hovered");
            assert_eq!(hovered.hovered, Some(i), "egui hovers another item");
            assert_eq!(
                Rects { hovered: None, hover_count: 0, ..hovered },
                rest,
                "hover on {i} changed the layout"
            );
        }
    }

    #[test]
    fn hover_moves_no_row_with_a_tall_font() {
        let ctx = tall_ctx();
        let mut section = Section::Library;
        let rest = settle(&ctx, Vec::new(), &mut section);
        for i in 0..SECTIONS.len() {
            let pointer = item(&rest, i);
            let hovered = settle(&ctx, vec![Event::PointerMoved(pointer)], &mut section);
            assert_eq!(hovered.hover_count, 1, "item {i}: not exactly one item hovered");
            assert_eq!(hovered.hovered, Some(i), "egui hovers another item");
            assert_eq!(
                Rects { hovered: None, hover_count: 0, ..hovered },
                rest,
                "hover on {i} changed the layout"
            );
        }
    }

    #[test]
    fn click_shows_the_section_in_the_same_frame() {
        let ctx = ctx();
        let mut section = Section::Library;
        let rest = settle(&ctx, Vec::new(), &mut section);
        let target = item(&rest, 2);
        let button = |pressed| Event::PointerButton {
            pos: target,
            button: PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        modal_frame(&ctx, vec![Event::PointerMoved(target)], &mut section);
        modal_frame(&ctx, vec![button(true)], &mut section);
        let r = modal_frame(&ctx, vec![button(false)], &mut section);
        assert_eq!(r.shown, SECTIONS[2].0, "right column lagged the click");
        assert_eq!(section, SECTIONS[2].0);
    }

    #[test]
    fn visualization_hover_moves_nothing() {
        visualization_hover_moves_nothing_in(ctx());
    }

    #[test]
    fn visualization_hover_moves_nothing_with_a_tall_font() {
        visualization_hover_moves_nothing_in(tall_ctx());
    }

    fn visualization_hover_moves_nothing_in(ctx: egui::Context) {
        let run = |events: Vec<Event>| {
            let mut out = None;
            {
                frame(&ctx, events.clone(), |ui| {
                    let mut v = Visualization::Scope;
                    out = Some(ui.horizontal(|ui| {
                        ui.label("Visualization");
                        let rs = visualization_row(ui, &mut v);
                        let after = ui.label("after").rect;
                        (rs.iter().map(|r| (r.rect, r.hovered())).collect::<Vec<_>>(), after)
                    }).inner);
                });
            }
            out.unwrap()
        };
        let settle = |events: Vec<Event>| {
            let mut r = run(events);
            for _ in 0..4 {
                r = run(Vec::new());
            }
            r
        };
        let (rest, rest_after) = settle(Vec::new());
        for i in [0, 2] {
            let pointer = rest[i].0.center();
            let (hovered, after) = settle(vec![Event::PointerMoved(pointer)]);
            assert!(hovered[i].1, "button {i} not hovered");
            let rects: Vec<Rect> = hovered.iter().map(|h| h.0).collect();
            let rest_rects: Vec<Rect> = rest.iter().map(|h| h.0).collect();
            assert_eq!(rects, rest_rects, "hover on {i} moved a button");
            assert_eq!(after, rest_after, "hover on {i} moved what follows");
        }
    }
}
