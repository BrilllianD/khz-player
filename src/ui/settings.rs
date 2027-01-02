//! Settings window (Ctrl+P): a section list (Library, Playback, Audio, Appearance, Downloads) and
//! one function per section.

use std::path::{Path, PathBuf};

use egui::{Id, RichText};

use super::{dialog_frame, widgets};
use crate::app::{App, TOO_SMALL, zoom};
use crate::audio::{SPEED_MAX, SPEED_MIN, SPEED_STEP, SpeedMode};
use crate::config::{
    PLAYLIST_TEXT_DEFAULT, PLAYLIST_TEXT_MAX, PLAYLIST_TEXT_MIN, PLAYLIST_TEXT_STEP, UI_SCALE_MAX,
    UI_SCALE_MIN, UI_SCALE_STEP, Visualization,
};
use crate::dialog::Purpose;
use crate::shortcuts::Action;
use crate::theme::Theme;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Section {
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

fn font_check_id() -> Id {
    Id::new("settings-font-check")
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
    ui.painter()
        .vline(row.inner, row.response.rect.y_range(), stroke);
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
/// its section on the next frame; the click frame keeps the old body so a number being edited
/// there still sees the focus leave.
fn section_split(
    ui: &mut egui::Ui,
    theme: &Theme,
    section: &mut Section,
    content: impl FnOnce(&mut egui::Ui, Section),
) -> Split {
    let shown = *section;
    let sel = std::cell::Cell::new(shown);
    let mut items = Vec::with_capacity(SECTIONS.len());
    let line_x = split_row(
        ui,
        |ui| {
            // The section list has one common width: that of its widest item.
            let size = SECTIONS
                .iter()
                .map(|(_, l)| steady_size(ui, l))
                .fold(egui::Vec2::ZERO, egui::Vec2::max);
            for (s, label) in SECTIONS {
                let r = widgets::steady_selectable_min(ui, sel.get() == s, label, size);
                if r.clicked() {
                    sel.set(s);
                }
                items.push(r);
            }
        },
        |ui| {
            let h = body_height(ui);
            ui.set_min_size(egui::vec2(ui.available_width(), h));
            let area = egui::ScrollArea::both()
                .id_salt(("settings-body", shown))
                .auto_shrink([false, false])
                .max_height(h);
            widgets::scroll_body(ui, theme, area, |ui| content(ui, shown));
        },
    );
    *section = sel.get();
    if *section != shown {
        ui.ctx().request_repaint();
    }
    Split { line_x, items }
}

/// Rows of the fixed settings body; a section with more scrolls.
const BODY_ROWS: f32 = 13.0;

/// Minimum width of the label column of a settings grid.
const LABEL_WIDTH: f32 = 156.0;

/// Height of the settings body, the same for every section: `BODY_ROWS`, fewer in a low window,
/// at least three.
fn body_height(ui: &egui::Ui) -> f32 {
    let row = ui.spacing().interact_size.y + ui.spacing().item_spacing.y;
    (BODY_ROWS * row).min(dialog_frame::body_room(ui))
}

/// A two-column grid: labels left, controls in one column.
fn form(ui: &mut egui::Ui, id_salt: &str, add: impl FnOnce(&mut egui::Ui)) {
    egui::Grid::new(id_salt)
        .num_columns(2)
        .min_col_width(LABEL_WIDTH)
        .min_row_height(ui.spacing().interact_size.y)
        .spacing([8.0, 4.0])
        .show(ui, add);
}

/// One grid row: `label`, then the controls in one horizontal cell.
fn row<R>(
    ui: &mut egui::Ui,
    label: &str,
    control: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<R> {
    ui.label(label);
    let r = ui.horizontal(control);
    ui.end_row();
    r
}

/// A row with a textless checkbox named by the row label, so a screen reader reads the setting.
/// Returns whether the box was toggled.
fn row_check(ui: &mut egui::Ui, label: &str, value: &mut bool) -> bool {
    row_check_with(ui, label, value, |_| {})
}

/// `row_check` with `extra` controls after the checkbox.
fn row_check_with(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut bool,
    extra: impl FnOnce(&mut egui::Ui),
) -> bool {
    let name = ui.label(label);
    let r = ui.horizontal(|ui| {
        let changed = ui.checkbox(value, "").labelled_by(name.id).changed();
        extra(ui);
        changed
    });
    ui.end_row();
    r.inner
}

/// `row` whose label is greyed when `enabled` is false. The controls handle their own state.
fn row_enabled<R>(
    ui: &mut egui::Ui,
    enabled: bool,
    label: &str,
    control: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<R> {
    if enabled {
        ui.label(label);
    } else {
        let weak = ui.visuals().weak_text_color();
        ui.label(RichText::new(label).color(weak));
    }
    let r = ui.horizontal(control);
    ui.end_row();
    r
}

/// A dim, wrapped hint in the control column. Laid out top down: `row` centres its controls, so
/// a hint of several lines would run over the rows above and below.
fn hint(ui: &mut egui::Ui, text: impl Into<String>, color: egui::Color32) {
    ui.label("");
    ui.vertical(|ui| ui.add(egui::Label::new(RichText::new(text.into()).color(color)).wrap()));
    ui.end_row();
}

/// The size of the framed selectable `text`, stroke included on both sides and both axes, with
/// the height clamped to `interact_size.y` as egui does. It gives the section list its common
/// width.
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

/// The Visualization choices, in order; a click sets `*v`.
fn visualization_row(ui: &mut egui::Ui, v: &mut Visualization) -> Vec<egui::Response> {
    let mut out = Vec::with_capacity(3);
    for (choice, label) in [
        (Visualization::Bars, "Bars"),
        (Visualization::Scope, "Scope"),
        (Visualization::Off, "Off"),
    ] {
        let r = widgets::steady_selectable(ui, *v == choice, label);
        if r.clicked() {
            *v = choice;
        }
        out.push(r);
    }
    out
}

pub fn show(app: &mut App, ctx: &egui::Context) {
    if !app.ui.modals.settings_open {
        return;
    }
    let section_id = Id::new("settings-section");
    // A section asked for by `open_settings_at` goes before the one shown last, once.
    let mut section = app
        .ui
        .modals
        .settings_section
        .take()
        .or_else(|| ctx.data(|d| d.get_temp::<Section>(section_id)))
        .unwrap_or(Section::Library);
    let mut close = false;
    let theme = app.theme.clone();

    let resp = dialog_frame::modal(ctx, "settings", 560.0, "Settings", |ui| {
        ui.separator();

        section_split(ui, &theme, &mut section, |ui, s| match s {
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
        app.ui.modals.settings_open = false;
        app.ui.scale_drag = None;
        app.ui.speed_drag = None;
        ctx.data_mut(|d| {
            d.remove::<String>(font_id());
            d.remove::<(String, Option<String>)>(font_check_id());
            d.remove::<String>(dl_folder_id());
            d.remove::<Vec<(String, String)>>(devices_id());
        });
    }
}

fn library(app: &mut App, ui: &mut egui::Ui) {
    let scanning = app.scan_progress.is_some();
    let dim = app.theme.text_dim;
    let mut remove: Option<usize> = None;
    let mut add_folder = false;
    let mut rescan = false;
    let mut reread = false;
    let mut clear_covers = false;
    let mut watch = app.cfg.watch_library;
    let mut watch_toggled = false;

    form(ui, "settings-library", |ui| {
        if app.cfg.library_roots.is_empty() {
            row(ui, "Folders", |ui| {
                ui.label(RichText::new("None").color(dim))
            });
        }
        for (i, root) in app.cfg.library_roots.iter().enumerate() {
            row(ui, if i == 0 { "Folders" } else { "" }, |ui| {
                if ui.button("Remove").clicked() {
                    remove = Some(i);
                }
                ui.add(egui::Label::new(root.display().to_string()).truncate());
            });
        }
        row(ui, "", |ui| {
            if ui.button("Add folder…").clicked() {
                add_folder = true;
            }
        });
        watch_toggled = row_check(ui, "Watch folders", &mut watch);
        row(ui, "Scan", |ui| {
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
        });
        row(ui, "Loudness", |ui| match &app.loudness {
            Some(run) => {
                let (done, total) = run.progress;
                let cancelling = run.cancelling;
                ui.label(format!("Measuring {done}/{total}"));
                if ui
                    .add_enabled(!cancelling, egui::Button::new("Cancel"))
                    .clicked()
                {
                    app.cancel_loudness();
                }
            }
            None => super::library_panel::measure_button(app, ui),
        });
        row(ui, "Covers", |ui| {
            if ui.button("Clear cover cache").clicked() {
                clear_covers = true;
            }
        });
    });

    if let Some(i) = remove {
        app.update_cfg(|c| {
            c.library_roots.remove(i);
        });
    }
    if add_folder {
        app.open_dialog(Purpose::LibraryRoot);
    }
    if watch_toggled {
        app.set_watch_library(watch);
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

/// The speed slider's apply rule (D7), returning the new held value and the value to apply.
/// A drag shows the value and holds it; the release applies it once; a click, wheel notch or
/// arrow key applies at once.
pub(crate) fn slider_apply(
    dragged: bool,
    drag_stopped: bool,
    changed: bool,
    held: Option<f32>,
    s: f32,
) -> (Option<f32>, Option<f32>) {
    if dragged {
        (Some(s), None)
    } else if drag_stopped {
        (None, Some(held.unwrap_or(s)))
    } else if changed {
        (held, Some(s))
    } else {
        (held, None)
    }
}

fn playback(app: &mut App, ui: &mut egui::Ui) {
    let theme = app.theme.clone();
    let dim = theme.text_dim;
    let video_hint = match app.video_error() {
        Some(e) => format!("Video unavailable: {e}. Video files play as audio."),
        None => "Alt+V raises the video window.".to_string(),
    };
    let mut toggle = false;
    form(ui, "settings-playback", |ui| {
        let mut gapless = app.cfg.gapless;
        if row_check(ui, "Gapless playback", &mut gapless) {
            app.update_cfg(|c| c.gapless = gapless);
            app.refresh_prefetch();
        }
        row(ui, "Speed", |ui| {
            let mut s = app.ui.speed_drag.unwrap_or(app.cfg.speed);
            let slider = egui::Slider::new(&mut s, SPEED_MIN..=SPEED_MAX)
                .step_by(f64::from(SPEED_STEP))
                .fixed_decimals(2)
                .suffix("x");
            let resp = widgets::slider(ui, &theme, true, slider);
            let (held, apply) = slider_apply(
                resp.dragged(),
                resp.drag_stopped(),
                resp.changed(),
                app.ui.speed_drag,
                s,
            );
            app.ui.speed_drag = held;
            if let Some(v) = apply {
                app.speed_action(Action::SetSpeed(v));
            }
            if ui
                .add_enabled(app.cfg.speed != 1.0, egui::Button::new("Reset"))
                .clicked()
            {
                app.ui.speed_drag = None;
                app.speed_action(Action::SpeedReset);
            }
        });
        let mut mode = app.cfg.speed_mode;
        row(ui, "Speed mode", |ui| {
            let shown = match mode {
                SpeedMode::Varispeed => "Varispeed (pitch follows)",
                SpeedMode::Tempo => "Tempo (keeps pitch)",
            };
            egui::ComboBox::from_id_salt("speed-mode")
                .selected_text(shown)
                .show_ui(ui, |ui| {
                    widgets::steady_value(
                        ui,
                        &mut mode,
                        SpeedMode::Varispeed,
                        "Varispeed (pitch follows)",
                    );
                    widgets::steady_value(ui, &mut mode, SpeedMode::Tempo, "Tempo (keeps pitch)");
                });
        });
        if mode != app.cfg.speed_mode {
            app.set_speed_mode(mode);
        }
        hint(
            ui,
            match app.cfg.speed_mode {
                SpeedMode::Varispeed => {
                    "] faster, [ slower, Backspace resets. Pitch follows the speed. \
                     Shift+Backspace switches the mode."
                }
                SpeedMode::Tempo => {
                    "] faster, [ slower, Backspace resets. Pitch stays. \
                     Shift+Backspace switches the mode."
                }
            },
            dim,
        );
        let mut video_on = app.cfg.video.enabled;
        if row_check(ui, "Video window", &mut video_on) {
            app.set_video_enabled(video_on);
        }
        hint(ui, video_hint, dim);
        row(ui, "Sleep timer", |ui| {
            let mut m = app.cfg.sleep_minutes;
            if ui
                .add(
                    egui::DragValue::new(&mut m)
                        .range(1..=480)
                        .suffix(" min")
                        .update_while_editing(false),
                )
                .changed()
            {
                app.update_cfg(|c| c.sleep_minutes = m);
            }
            let label = if app.sleep_running() {
                "Cancel"
            } else {
                "Start"
            };
            toggle = ui.button(label).clicked();
        });
        hint(
            ui,
            "Ctrl+S starts or cancels. Fades out over 10 s, then pauses.",
            dim,
        );
        let mut notify = app.cfg.notify_track_change;
        if row_check(ui, "Notifications", &mut notify) {
            app.update_cfg(|c| c.notify_track_change = notify);
        }
        hint(
            ui,
            "On track change, only while the window is unfocused.",
            dim,
        );
    });
    if toggle {
        app.toggle_sleep();
    }
}

fn audio(app: &mut App, ui: &mut egui::Ui) {
    use crate::config::ReplayGainMode as M;
    let theme = app.theme.clone();
    let dim = theme.text_dim;
    let mut mode = app.cfg.replaygain.mode;
    let mut preamp = app.cfg.replaygain.preamp_db;
    let mut untagged = app.cfg.replaygain.untagged_db;
    let mut gain_changed = false;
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

    form(ui, "settings-audio", |ui| {
        row(ui, "ReplayGain", |ui| {
            let shown = match mode {
                M::Off => "Off",
                M::Track => "Track",
                M::Album => "Album",
                M::Auto => "Auto (album; track when shuffled)",
            };
            egui::ComboBox::from_id_salt("rg-mode")
                .selected_text(shown)
                .show_ui(ui, |ui| {
                    widgets::steady_value(ui, &mut mode, M::Off, "Off");
                    widgets::steady_value(ui, &mut mode, M::Track, "Track");
                    widgets::steady_value(ui, &mut mode, M::Album, "Album");
                    widgets::steady_value(
                        ui,
                        &mut mode,
                        M::Auto,
                        "Auto (album; track when shuffled)",
                    );
                });
        });
        let enabled = mode != M::Off;
        for (label, v) in [("Preamp", &mut preamp), ("Untagged tracks", &mut untagged)] {
            row_enabled(ui, enabled, label, |ui| {
                let slider = egui::Slider::new(v, -15.0..=15.0)
                    .step_by(0.5)
                    .suffix(" dB");
                gain_changed |= widgets::slider(ui, &theme, enabled, slider).changed();
            });
        }
        hint(ui, "Peaks are never clipped.", dim);
        row(ui, "Output device", |ui| {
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
                    widgets::steady_value(ui, &mut sel, None, "System default");
                    for (id, desc) in &devices {
                        widgets::steady_value(ui, &mut sel, Some(id.clone()), desc);
                    }
                });
            if ui.small_button("Refresh").clicked() {
                ui.ctx()
                    .data_mut(|d| d.remove::<Vec<(String, String)>>(devices_id()));
            }
        });
    });

    if mode != app.cfg.replaygain.mode {
        app.update_cfg(|c| c.replaygain.mode = mode);
        app.publish_replay_gain();
    }
    if gain_changed {
        app.update_cfg(|c| {
            c.replaygain.preamp_db = preamp;
            c.replaygain.untagged_db = untagged;
        });
        app.publish_replay_gain();
    }
    if sel != app.cfg.output_device {
        app.update_cfg(|c| c.output_device = sel);
        app.switch_output();
    }
}

fn appearance(app: &mut App, ui: &mut egui::Ui) {
    let theme = app.theme.clone();
    let dim = theme.text_dim;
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

    form(ui, "settings-appearance", |ui| {
        if row_check(ui, "Omarchy theme", &mut follow) {
            app.set_follow_theme(follow);
        }
        if app.cfg.follow_omarchy_theme && app.theme.is_builtin() {
            hint(
                ui,
                "No usable Omarchy colors.toml found; showing the Winamp colors",
                dim,
            );
        }
        interface_scale_row(app, ui);
        if app.window_too_small(ui.ctx()) {
            hint(ui, TOO_SMALL, app.theme.warn);
        }
        let mut double = app.cfg.double_size;
        if row_check_with(ui, "Double size", &mut double, |ui| {
            ui.label(RichText::new("Ctrl+D").color(dim));
        }) {
            app.update_cfg(|c| c.double_size = double);
        }
        playlist_text_row(app, ui);
        let mut effects = app.cfg.row_effects;
        if row_check(ui, "Playlist row effects", &mut effects) {
            app.update_cfg(|c| c.row_effects = effects);
        }
        hint(
            ui,
            "Removed rows fade out and the rest slide up. \
             A keyboard move enlarges the row under the cursor.",
            dim,
        );
        row(ui, "Frame rate", |ui| {
            let mut fps = app.cfg.animation_fps;
            let slider = egui::Slider::new(&mut fps, 10..=60);
            if widgets::slider(ui, &theme, true, slider).changed() {
                app.update_cfg(|c| c.animation_fps = fps);
            }
        });
        let mut remaining = app.cfg.time_remaining;
        if row_check(ui, "Remaining time", &mut remaining) {
            app.update_cfg(|c| c.time_remaining = remaining);
        }
        let mut cover = app.cfg.show_cover;
        if row_check(ui, "Cover", &mut cover) {
            app.update_cfg(|c| c.show_cover = cover);
        }
        row(ui, "Visualization", |ui| {
            let mut v = app.cfg.visualization;
            visualization_row(ui, &mut v);
            if v != app.cfg.visualization {
                app.update_cfg(|c| c.visualization = v);
            }
        });
        row(ui, "Font file", |ui| {
            let te = ui.add(
                egui::TextEdit::singleline(&mut font_text).desired_width(ui.available_width()),
            );
            if te.changed() {
                let t = font_text.trim();
                app.update_cfg(|c| c.font_path = (!t.is_empty()).then(|| PathBuf::from(t)));
            }
        });
        hint(
            ui,
            "Empty = automatic Nerd Font. Applies after restart.",
            dim,
        );
        let check_id = font_check_id();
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
            hint(ui, msg, app.theme.warn);
        }
    });
    ui.ctx().data_mut(|d| d.insert_temp(font_id(), font_text));
}

/// The scale applies on release or when the typed value is committed: the window resizes under
/// the pointer.
fn interface_scale_row(app: &mut App, ui: &mut egui::Ui) {
    // The `f32` step widened as it is would give values such as 1.1500001.
    let step = (f64::from(UI_SCALE_STEP) * 100.0).round() / 100.0;
    let theme = app.theme.clone();
    row(ui, "Interface scale", |ui| {
        let mut s = app.ui.scale_drag.unwrap_or(app.cfg.ui_scale);
        let slider = egui::Slider::new(&mut s, UI_SCALE_MIN..=UI_SCALE_MAX)
            .step_by(step)
            .fixed_decimals(2)
            .suffix("x");
        let resp = widgets::slider(ui, &theme, true, slider);
        let (held, apply) = slider_apply(
            resp.dragged(),
            resp.drag_stopped(),
            resp.changed(),
            app.ui.scale_drag,
            s,
        );
        app.ui.scale_drag = held;
        if let Some(v) = apply {
            app.update_cfg(|c| c.ui_scale = v);
        }
        if ui
            .add_enabled(zoom(&app.cfg) != 1.0, egui::Button::new("Reset"))
            .on_hover_text("Ctrl+0")
            .clicked()
        {
            app.reset_scale();
        }
    });
}

/// The size applies while dragging. A height change also moves the centred dialog, by half of
/// it, but not sideways, so the drag goes on working.
fn playlist_text_row(app: &mut App, ui: &mut egui::Ui) {
    let theme = app.theme.clone();
    row(ui, "Playlist text", |ui| {
        let mut s = app.cfg.playlist_text_size;
        let slider = egui::Slider::new(&mut s, PLAYLIST_TEXT_MIN..=PLAYLIST_TEXT_MAX)
            .step_by(f64::from(PLAYLIST_TEXT_STEP))
            .fixed_decimals(0);
        if widgets::slider(ui, &theme, true, slider).changed() {
            app.set_playlist_text_size(ui.ctx(), s);
        }
        let changed = app.cfg.playlist_text_size != PLAYLIST_TEXT_DEFAULT;
        if ui
            .add_enabled(changed, egui::Button::new("Reset"))
            .clicked()
        {
            app.set_playlist_text_size(ui.ctx(), PLAYLIST_TEXT_DEFAULT);
        }
    });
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
    form(ui, "settings-downloads", |ui| {
        row(ui, "Folder", |ui| {
            let te = ui.add(
                egui::TextEdit::singleline(&mut folder)
                    .hint_text("empty = <first library folder>/Downloads")
                    .desired_width(ui.available_width()),
            );
            if te.changed() {
                let t = folder.trim();
                app.update_cfg(|c| c.download.folder = (!t.is_empty()).then(|| PathBuf::from(t)));
            }
        });
        let mut keep_video = app.cfg.download.keep_video;
        if row_check_with(ui, "Keep video", &mut keep_video, |ui| {
            ui.label(RichText::new("default of the download prompt").color(dim));
        }) {
            app.update_cfg(|c| c.download.keep_video = keep_video);
        }
        row(ui, "Highest resolution", |ui| {
            let mut h = app.cfg.download.max_height;
            if ui
                .add(
                    egui::DragValue::new(&mut h)
                        .range(144..=4320)
                        .suffix("p")
                        .update_while_editing(false),
                )
                .changed()
            {
                app.update_cfg(|c| c.download.max_height = h);
            }
        });
        let mut playlist = app.cfg.download.playlist;
        if row_check(ui, "Whole playlists", &mut playlist) {
            app.update_cfg(|c| c.download.playlist = playlist);
        }
        hint(
            ui,
            "Off: a playlist URL downloads the linked item only.",
            dim,
        );
    });
    ui.ctx().data_mut(|d| d.insert_temp(dl_folder_id(), folder));
    ui.separator();
    super::widgets::title(ui, "Tools");
    let tools = super::jobs_dialog::tool_lines(app.tool_status());
    let theme = app.theme.clone();
    dialog_frame::tools_ui(ui, &tools[..2], &theme);
    ui.label(RichText::new("Your yt-dlp config file applies.").color(dim));
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modal, PointerButton, Pos2, Rect};

    const SCREEN: egui::Vec2 = egui::vec2(798.0, 1048.0);

    #[test]
    fn speed_slider_rule() {
        // (dragged, drag_stopped, changed, held, slider value) -> (held, apply)
        let cases = [
            ((true, false, false, None, 1.3), (Some(1.3), None)),
            ((true, false, false, Some(1.2), 1.3), (Some(1.3), None)),
            ((false, true, false, Some(1.5), 1.0), (None, Some(1.5))),
            ((false, true, false, None, 1.1), (None, Some(1.1))),
            ((false, false, true, None, 0.95), (None, Some(0.95))),
            ((false, false, false, Some(1.2), 1.0), (Some(1.2), None)),
            // `changed` comes with a drag or its release: the drag branches win.
            ((true, false, true, None, 1.3), (Some(1.3), None)),
            ((false, true, true, Some(1.5), 1.0), (None, Some(1.5))),
        ];
        for (input, want) in cases {
            let (dragged, stopped, changed, held, s) = input;
            let got = slider_apply(dragged, stopped, changed, held, s);
            assert_eq!(got, want, "{input:?}");
        }
    }

    /// One frame of the Settings window over `size`, with the texts it painted.
    fn settings_frame(
        app: &mut App,
        ctx: &egui::Context,
        size: egui::Vec2,
        events: Vec<Event>,
    ) -> Vec<(String, Rect)> {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            events,
            ..Default::default()
        };
        let out = ctx.run_ui(input, |ui| show(app, ui.ctx()));
        let found = crate::ui::painted_texts(&out);
        out.drop_without_applying_deltas();
        found
    }

    /// An open Settings window at the Appearance section, laid out over `size`.
    fn appearance_settings(app: &mut App, ctx: &egui::Context, size: egui::Vec2) {
        app.ui.modals.settings_open = true;
        ctx.data_mut(|d| d.insert_temp(Id::new("settings-section"), Section::Appearance));
        for _ in 0..4 {
            settings_frame(app, ctx, size, Vec::new());
        }
    }

    fn find(found: &[(String, Rect)], text: &str) -> Option<Rect> {
        found.iter().find(|(t, _)| t == text).map(|(_, r)| *r)
    }

    fn press(pos: Pos2, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn key(key: egui::Key, modifiers: egui::Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    #[test]
    fn scale_applies_on_release() {
        let (mut app, _ports) = App::for_test(crate::config::Config::default(), None);
        let ctx = ctx();
        appearance_settings(&mut app, &ctx, SCREEN);
        let found = settings_frame(&mut app, &ctx, SCREEN, Vec::new());
        // egui paints the number and the suffix "x" as two texts.
        let value = find(&found, "1.00").expect("the scale value is painted");
        let label = find(&found, "Interface scale").expect("the row label");
        let spacing = ctx.global_style().spacing.clone();
        // The slider rail ends one item spacing and the value button's padding left of the text.
        let rail_right = value.left() - spacing.button_padding.x - spacing.item_spacing.x;
        let from = Pos2::new(rail_right - spacing.slider_width * 0.75, label.center().y);
        let step = |app: &mut App, events| {
            settings_frame(app, &ctx, SCREEN, events);
        };
        step(&mut app, vec![Event::PointerMoved(from)]);
        step(&mut app, vec![press(from, true)]);
        for dx in [15.0, 30.0] {
            step(
                &mut app,
                vec![Event::PointerMoved(from + egui::vec2(dx, 0.0))],
            );
            assert!(app.ui.scale_drag.is_some(), "no drag at {from:?}");
        }
        assert_eq!(app.cfg.ui_scale, 1.0, "applied during the drag");
        let held = app.ui.scale_drag.unwrap();
        assert_ne!(held, 1.0);
        step(&mut app, vec![press(from + egui::vec2(30.0, 0.0), false)]);
        assert_eq!(app.cfg.ui_scale, held);
        assert_eq!(app.ui.scale_drag, None);
        let hundredths = (held * 100.0).round() as i32;
        assert_eq!(hundredths % 5, 0, "{held}");
        let saved = toml::to_string(&app.cfg).unwrap();
        let line = format!("ui_scale = {}", f64::from(hundredths) / 100.0);
        assert!(saved.lines().any(|l| l == line), "{line}: {saved}");
    }

    #[test]
    fn typed_scale_applies_on_enter() {
        let (mut app, _ports) = App::for_test(crate::config::Config::default(), None);
        let ctx = ctx();
        appearance_settings(&mut app, &ctx, SCREEN);
        let found = settings_frame(&mut app, &ctx, SCREEN, Vec::new());
        let at = find(&found, "1.00")
            .expect("the scale value is painted")
            .center();
        let step = |app: &mut App, events| {
            settings_frame(app, &ctx, SCREEN, events);
        };
        step(&mut app, vec![Event::PointerMoved(at)]);
        step(&mut app, vec![press(at, true)]);
        step(&mut app, vec![press(at, false)]);
        step(&mut app, Vec::new());
        step(&mut app, vec![key(egui::Key::A, egui::Modifiers::COMMAND)]);
        for c in ["1", ".", "5"] {
            step(&mut app, vec![Event::Text(c.to_owned())]);
            assert_eq!(app.cfg.ui_scale, 1.0, "applied while typing {c}");
        }
        step(&mut app, vec![key(egui::Key::Enter, egui::Modifiers::NONE)]);
        step(&mut app, Vec::new());
        assert_eq!(app.cfg.ui_scale, 1.5);
    }

    fn click(app: &mut App, ctx: &egui::Context, at: Pos2) {
        for events in [
            vec![Event::PointerMoved(at)],
            vec![press(at, true)],
            vec![press(at, false)],
            Vec::new(),
        ] {
            settings_frame(app, ctx, SCREEN, events);
        }
    }

    /// The text `text` on the line of the row labelled `label`.
    fn on_row(found: &[(String, Rect)], label: &str, text: &str) -> Rect {
        let y = find(found, label).expect("the row label").center().y;
        found
            .iter()
            .find(|(t, r)| t == text && (r.center().y - y).abs() < 6.0)
            .unwrap_or_else(|| panic!("no {text} beside {label}: {found:?}"))
            .1
    }

    /// Opens Settings at `section`, with no sound devices listed, and lays it out.
    fn settings_at(app: &mut App, ctx: &egui::Context, section: Section) {
        app.ui.modals.settings_open = true;
        ctx.data_mut(|d| d.insert_temp(Id::new("settings-section"), section));
        ctx.data_mut(|d| d.insert_temp(devices_id(), Vec::<(String, String)>::new()));
        for _ in 0..4 {
            settings_frame(app, ctx, SCREEN, Vec::new());
        }
    }

    #[derive(Clone, Copy)]
    enum Reading {
        Speed,
        Preamp,
        Untagged,
        FrameRate,
        MaxHeight,
        SleepTimer,
    }

    #[derive(Clone, Copy)]
    struct NumberField {
        section: Section,
        label: &'static str,
        shown: &'static str,
        typed: &'static str,
        old: f32,
        new: f32,
        read: Reading,
    }

    impl NumberField {
        fn check(&self, app: &App, ports: &crate::app::TestPorts, want: f32, at: &str) {
            let close = |got: f32| (got - want).abs() <= 1e-4;
            match self.read {
                Reading::Speed => {
                    assert!(
                        close(app.cfg.speed),
                        "{at}: speed {} != {want}",
                        app.cfg.speed
                    );
                }
                Reading::Preamp => {
                    let cfg = app.cfg.replaygain.preamp_db;
                    let engine = ports.shared.rg_preamp_db.load();
                    assert!(close(cfg), "{at}: config preamp {cfg} != {want}");
                    assert!(close(engine), "{at}: engine preamp {engine} != {want}");
                }
                Reading::Untagged => {
                    let cfg = app.cfg.replaygain.untagged_db;
                    let engine = ports.shared.rg_untagged_db.load();
                    assert!(close(cfg), "{at}: config untagged {cfg} != {want}");
                    assert!(close(engine), "{at}: engine untagged {engine} != {want}");
                }
                Reading::FrameRate => {
                    assert_eq!(app.cfg.animation_fps, want as u32, "{at}: frame rate");
                }
                Reading::MaxHeight => {
                    assert_eq!(app.cfg.download.max_height, want as u32, "{at}: max height");
                }
                Reading::SleepTimer => {
                    assert_eq!(app.cfg.sleep_minutes, want as u32, "{at}: sleep minutes");
                }
            }
        }
    }

    const NUMBER_FIELDS: [NumberField; 6] = [
        NumberField {
            section: Section::Playback,
            label: "Speed",
            shown: "1.00",
            typed: "0.75",
            old: 1.0,
            new: 0.75,
            read: Reading::Speed,
        },
        NumberField {
            section: Section::Audio,
            label: "Preamp",
            shown: "0.0",
            typed: "10",
            old: 0.0,
            new: 10.0,
            read: Reading::Preamp,
        },
        NumberField {
            section: Section::Audio,
            label: "Untagged tracks",
            shown: "0.0",
            typed: "5",
            old: 0.0,
            new: 5.0,
            read: Reading::Untagged,
        },
        NumberField {
            section: Section::Appearance,
            label: "Frame rate",
            shown: "30",
            typed: "45",
            old: 30.0,
            new: 45.0,
            read: Reading::FrameRate,
        },
        NumberField {
            section: Section::Downloads,
            label: "Highest resolution",
            shown: "1080",
            typed: "720",
            old: 1080.0,
            new: 720.0,
            read: Reading::MaxHeight,
        },
        NumberField {
            section: Section::Playback,
            label: "Sleep timer",
            shown: "30",
            typed: "45",
            old: 30.0,
            new: 45.0,
            read: Reading::SleepTimer,
        },
    ];

    #[derive(Clone, Copy, Debug)]
    enum Ending {
        Enter,
        Tab,
        Click,
        Escape,
        Section,
    }

    fn test_cfg() -> crate::config::Config {
        let mut cfg = crate::config::Config::default();
        cfg.replaygain.mode = crate::config::ReplayGainMode::Track;
        cfg
    }

    #[derive(Clone, Copy, Debug)]
    enum DragSlider {
        Preamp,
        Untagged,
        FrameRate,
        PlaylistText,
        Speed,
        InterfaceScale,
    }

    const DRAG_SLIDERS: [DragSlider; 6] = [
        DragSlider::Preamp,
        DragSlider::Untagged,
        DragSlider::FrameRate,
        DragSlider::PlaylistText,
        DragSlider::Speed,
        DragSlider::InterfaceScale,
    ];

    impl DragSlider {
        fn section(self) -> Section {
            match self {
                DragSlider::Preamp | DragSlider::Untagged => Section::Audio,
                DragSlider::FrameRate | DragSlider::PlaylistText | DragSlider::InterfaceScale => {
                    Section::Appearance
                }
                DragSlider::Speed => Section::Playback,
            }
        }

        fn label(self) -> &'static str {
            match self {
                DragSlider::Preamp => "Preamp",
                DragSlider::Untagged => "Untagged tracks",
                DragSlider::FrameRate => "Frame rate",
                DragSlider::PlaylistText => "Playlist text",
                DragSlider::Speed => "Speed",
                DragSlider::InterfaceScale => "Interface scale",
            }
        }

        fn shown(self) -> &'static str {
            match self {
                DragSlider::Preamp | DragSlider::Untagged => "0.0",
                DragSlider::FrameRate => "30",
                DragSlider::PlaylistText => "12",
                DragSlider::Speed | DragSlider::InterfaceScale => "1.00",
            }
        }

        fn old(self) -> f32 {
            match self {
                DragSlider::Preamp | DragSlider::Untagged => 0.0,
                DragSlider::FrameRate => 30.0,
                DragSlider::PlaylistText => 12.0,
                DragSlider::Speed | DragSlider::InterfaceScale => 1.0,
            }
        }

        fn step(self) -> f32 {
            match self {
                DragSlider::Preamp | DragSlider::Untagged => 0.5,
                DragSlider::FrameRate | DragSlider::PlaylistText => 1.0,
                DragSlider::Speed | DragSlider::InterfaceScale => 0.05,
            }
        }

        fn holds(self) -> bool {
            matches!(self, DragSlider::Speed | DragSlider::InterfaceScale)
        }

        fn held(self, app: &App) -> Option<f32> {
            match self {
                DragSlider::Speed => app.ui.speed_drag,
                DragSlider::InterfaceScale => app.ui.scale_drag,
                _ => None,
            }
        }

        fn value(self, app: &App) -> f32 {
            match self {
                DragSlider::Preamp => app.cfg.replaygain.preamp_db,
                DragSlider::Untagged => app.cfg.replaygain.untagged_db,
                DragSlider::FrameRate => app.cfg.animation_fps as f32,
                DragSlider::PlaylistText => app.cfg.playlist_text_size,
                DragSlider::Speed => app.cfg.speed,
                DragSlider::InterfaceScale => app.cfg.ui_scale,
            }
        }

        fn check(self, app: &App, ports: &crate::app::TestPorts, want: f32, at: &str) {
            let got = self.value(app);
            assert!(
                (got - want).abs() <= 1e-4,
                "{at}: {self:?} config {got} != {want}"
            );
            let engine = match self {
                DragSlider::Preamp => Some(ports.shared.rg_preamp_db.load()),
                DragSlider::Untagged => Some(ports.shared.rg_untagged_db.load()),
                _ => None,
            };
            if let Some(engine) = engine {
                assert!(
                    (engine - want).abs() <= 1e-4,
                    "{at}: {self:?} engine {engine} != {want}"
                );
            }
        }
    }

    /// Opens `field`, clicks its value, selects it and types `text`, one event per frame.
    /// Returns the app, ports and context.
    fn start_typing(field: &NumberField) -> (App, crate::app::TestPorts, egui::Context) {
        let (mut app, ports) = App::for_test(test_cfg(), None);
        let ctx = ctx();
        settings_at(&mut app, &ctx, field.section);
        let found = settings_frame(&mut app, &ctx, SCREEN, Vec::new());
        let at = on_row(&found, field.label, field.shown).center();
        click(&mut app, &ctx, at);
        settings_frame(
            &mut app,
            &ctx,
            SCREEN,
            vec![key(egui::Key::A, egui::Modifiers::COMMAND)],
        );
        (app, ports, ctx)
    }

    #[test]
    fn typed_values_wait_for_the_end() {
        for field in NUMBER_FIELDS {
            for ending in [
                Ending::Enter,
                Ending::Tab,
                Ending::Click,
                Ending::Escape,
                Ending::Section,
            ] {
                let at = format!("{} / {ending:?}", field.label);
                let (mut app, ports, ctx) = start_typing(&field);
                for (i, c) in field.typed.chars().enumerate() {
                    settings_frame(&mut app, &ctx, SCREEN, vec![Event::Text(c.to_string())]);
                    field.check(
                        &app,
                        &ports,
                        field.old,
                        &format!("{at}: applied while typing char {}", i + 1),
                    );
                }
                match ending {
                    Ending::Enter => {
                        settings_frame(
                            &mut app,
                            &ctx,
                            SCREEN,
                            vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
                        );
                    }
                    Ending::Tab => {
                        settings_frame(
                            &mut app,
                            &ctx,
                            SCREEN,
                            vec![key(egui::Key::Tab, egui::Modifiers::NONE)],
                        );
                    }
                    Ending::Click => {
                        let modal = ctx
                            .memory(|m| m.area_rect(Id::new("settings")))
                            .expect("the modal");
                        click(&mut app, &ctx, modal.left_top() + egui::vec2(2.0, 2.0));
                        assert!(app.ui.modals.settings_open, "{at}: click closed Settings");
                    }
                    Ending::Escape => {
                        settings_frame(
                            &mut app,
                            &ctx,
                            SCREEN,
                            vec![key(egui::Key::Escape, egui::Modifiers::NONE)],
                        );
                        assert!(!app.ui.modals.settings_open, "{at}: Escape did not close");
                        // A closed frame, as between the closing and the next opening.
                        settings_frame(&mut app, &ctx, SCREEN, Vec::new());
                        settings_at(&mut app, &ctx, field.section);
                        let found = settings_frame(&mut app, &ctx, SCREEN, Vec::new());
                        on_row(&found, field.label, field.shown);
                        field.check(&app, &ports, field.old, &format!("{at}: after reopening"));
                        continue;
                    }
                    Ending::Section => {
                        let target = if field.section == Section::Library {
                            Section::Playback
                        } else {
                            Section::Library
                        };
                        let label = SECTIONS
                            .iter()
                            .find(|(s, _)| *s == target)
                            .expect("a section label")
                            .1;
                        let found = settings_frame(&mut app, &ctx, SCREEN, Vec::new());
                        let at = find(&found, label)
                            .unwrap_or_else(|| panic!("{at}: no {label} in the section list"))
                            .center();
                        click(&mut app, &ctx, at);
                        assert!(
                            app.ui.modals.settings_open,
                            "{at}: the section click closed Settings"
                        );
                    }
                }
                settings_frame(&mut app, &ctx, SCREEN, Vec::new());
                field.check(
                    &app,
                    &ports,
                    field.new,
                    &format!("{at}: after confirmation"),
                );
                settings_frame(&mut app, &ctx, SCREEN, Vec::new());
                field.check(
                    &app,
                    &ports,
                    field.new,
                    &format!("{at}: after another frame"),
                );
            }
        }

        // Other cases for Preamp.
        let preamp = NUMBER_FIELDS[1];

        // "abc", then Enter: old value.
        let (mut app, ports, ctx) = start_typing(&preamp);
        for c in ["a", "b", "c"] {
            settings_frame(&mut app, &ctx, SCREEN, vec![Event::Text(c.to_owned())]);
            preamp.check(
                &app,
                &ports,
                0.0,
                "Preamp: applied while typing invalid text",
            );
        }
        settings_frame(
            &mut app,
            &ctx,
            SCREEN,
            vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
        );
        settings_frame(&mut app, &ctx, SCREEN, Vec::new());
        preamp.check(&app, &ports, 0.0, "Preamp: invalid text changed the value");
        let found = settings_frame(&mut app, &ctx, SCREEN, Vec::new());
        on_row(&found, "Preamp", "0.0");

        // Empty, then Enter: old value.
        let (mut app, ports, ctx) = start_typing(&preamp);
        settings_frame(
            &mut app,
            &ctx,
            SCREEN,
            vec![key(egui::Key::Backspace, egui::Modifiers::NONE)],
        );
        settings_frame(
            &mut app,
            &ctx,
            SCREEN,
            vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
        );
        settings_frame(&mut app, &ctx, SCREEN, Vec::new());
        preamp.check(&app, &ports, 0.0, "Preamp: empty text changed the value");
        let found = settings_frame(&mut app, &ctx, SCREEN, Vec::new());
        on_row(&found, "Preamp", "0.0");

        // "99", then Enter: the end of the range.
        let (mut app, ports, ctx) = start_typing(&preamp);
        for c in ["9", "9"] {
            settings_frame(&mut app, &ctx, SCREEN, vec![Event::Text(c.to_owned())]);
            preamp.check(&app, &ports, 0.0, "Preamp: applied while typing 99");
        }
        settings_frame(
            &mut app,
            &ctx,
            SCREEN,
            vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
        );
        settings_frame(&mut app, &ctx, SCREEN, Vec::new());
        preamp.check(&app, &ports, 15.0, "Preamp: 99 is not clamped to 15");

        // Up once in the field: one step at once.
        let (mut app, ports, ctx) = start_typing(&preamp);
        settings_frame(
            &mut app,
            &ctx,
            SCREEN,
            vec![key(egui::Key::ArrowUp, egui::Modifiers::NONE)],
        );
        preamp.check(&app, &ports, 0.5, "Preamp: Up once did not step at once");

        // Wheel over the rail: does nothing, as today.
        let (mut app, ports) = App::for_test(test_cfg(), None);
        let wheel_ctx = self::ctx();
        settings_at(&mut app, &wheel_ctx, Section::Audio);
        let found = settings_frame(&mut app, &wheel_ctx, SCREEN, Vec::new());
        let value = on_row(&found, "Preamp", "0.0");
        let spacing = wheel_ctx.global_style().spacing.clone();
        let rail_right = value.left() - spacing.button_padding.x - spacing.item_spacing.x;
        let on_rail = Pos2::new(rail_right - spacing.slider_width * 0.5, value.center().y);
        settings_frame(
            &mut app,
            &wheel_ctx,
            SCREEN,
            vec![Event::PointerMoved(on_rail)],
        );
        settings_frame(
            &mut app,
            &wheel_ctx,
            SCREEN,
            vec![Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -5.0),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        settings_frame(&mut app, &wheel_ctx, SCREEN, Vec::new());
        preamp.check(&app, &ports, 0.0, "Preamp: wheel over the rail changed it");
    }

    #[test]
    fn sleep_timer_drags_at_once_and_keeps_a_running_timer() {
        let (mut app, _ports) = App::for_test(test_cfg(), None);
        let ctx = ctx();
        settings_at(&mut app, &ctx, Section::Playback);
        let found = settings_frame(&mut app, &ctx, SCREEN, Vec::new());
        let at = on_row(&found, "Sleep timer", "30").center();
        settings_frame(&mut app, &ctx, SCREEN, vec![Event::PointerMoved(at)]);
        settings_frame(&mut app, &ctx, SCREEN, vec![press(at, true)]);
        let mut last = app.cfg.sleep_minutes;
        for dx in [15.0, 30.0] {
            let to = at + egui::vec2(dx, 0.0);
            settings_frame(&mut app, &ctx, SCREEN, vec![Event::PointerMoved(to)]);
            let got = app.cfg.sleep_minutes;
            assert!(got > last, "Sleep timer drag: {last} -> {got}");
            last = got;
        }
        settings_frame(
            &mut app,
            &ctx,
            SCREEN,
            vec![press(at + egui::vec2(30.0, 0.0), false)],
        );
        assert!(
            app.cfg.sleep_minutes > 30,
            "Sleep timer did not change on drag: {}",
            app.cfg.sleep_minutes
        );

        // A running timer keeps running while its number is edited; confirming the number
        // changes what the next timer starts with, not the one already counting.
        let (mut app, _ports) = App::for_test(test_cfg(), None);
        let ctx = self::ctx();
        settings_at(&mut app, &ctx, Section::Playback);
        app.toggle_sleep();
        assert!(app.sleep_running(), "Start did not run the timer");
        let found = settings_frame(&mut app, &ctx, SCREEN, Vec::new());
        assert!(
            find(&found, "Cancel").is_some(),
            "no Cancel for the running timer"
        );
        let at = on_row(&found, "Sleep timer", "30").center();
        click(&mut app, &ctx, at);
        settings_frame(
            &mut app,
            &ctx,
            SCREEN,
            vec![key(egui::Key::A, egui::Modifiers::COMMAND)],
        );
        for c in ["4", "5"] {
            settings_frame(&mut app, &ctx, SCREEN, vec![Event::Text(c.to_owned())]);
            assert!(app.sleep_running(), "typing {c} canceled the running timer");
            assert_eq!(
                app.cfg.sleep_minutes, 30,
                "typing {c} changed sleep minutes before confirmation"
            );
        }
        settings_frame(
            &mut app,
            &ctx,
            SCREEN,
            vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
        );
        settings_frame(&mut app, &ctx, SCREEN, Vec::new());
        assert_eq!(app.cfg.sleep_minutes, 45);
        assert!(
            app.sleep_running(),
            "confirming the number canceled the running timer"
        );
        let found = settings_frame(&mut app, &ctx, SCREEN, Vec::new());
        assert!(
            find(&found, "Cancel").is_some(),
            "Cancel gone after editing the number"
        );
    }

    /// The texts painted after scrolling the open Settings body to its end.
    fn settings_scrolled(app: &mut App, ctx: &egui::Context) -> Vec<(String, Rect)> {
        let over = Pos2::new(SCREEN.x / 2.0, SCREEN.y / 2.0);
        settings_frame(app, ctx, SCREEN, vec![Event::PointerMoved(over)]);
        let mut found = settings_frame(
            app,
            ctx,
            SCREEN,
            vec![Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -5000.0),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        for _ in 0..40 {
            found = settings_frame(app, ctx, SCREEN, Vec::new());
        }
        found
    }

    #[test]
    fn reopened_settings_check_the_font_again() {
        let dir = crate::config::test_dir("settings-font-reopen");
        let path = dir.join("a.ttf");
        let hack = egui::FontDefinitions::default().font_data["Hack"]
            .font
            .to_vec();
        std::fs::write(&path, b"not a font").unwrap();
        let cfg = crate::config::Config {
            font_path: Some(path.clone()),
            ..Default::default()
        };
        let (mut app, _ports) = App::for_test(cfg, None);
        let ctx = ctx();
        let rejected =
            |found: &[(String, Rect)]| found.iter().any(|(t, _)| t.starts_with("Rejected:"));
        let close = |app: &mut App| {
            settings_frame(
                app,
                &ctx,
                SCREEN,
                vec![key(egui::Key::Escape, egui::Modifiers::NONE)],
            );
            assert!(!app.ui.modals.settings_open);
        };

        appearance_settings(&mut app, &ctx, SCREEN);
        let found = settings_scrolled(&mut app, &ctx);
        assert!(rejected(&found), "broken font warning: {found:?}");
        close(&mut app);

        std::fs::write(&path, &hack).unwrap();
        appearance_settings(&mut app, &ctx, SCREEN);
        let found = settings_scrolled(&mut app, &ctx);
        assert!(!rejected(&found), "old warning after valid font: {found:?}");
        close(&mut app);

        std::fs::write(&path, b"not a font").unwrap();
        appearance_settings(&mut app, &ctx, SCREEN);
        let found = settings_scrolled(&mut app, &ctx);
        assert!(rejected(&found), "no warning after broken font: {found:?}");
    }

    #[test]
    fn settings_open_at_the_asked_section() {
        let (mut app, _ports) = App::for_test(crate::config::Config::default(), None);
        let ctx = ctx();
        let shown = |app: &mut App| {
            settings_frame(app, &ctx, SCREEN, Vec::new());
            let found = settings_frame(app, &ctx, SCREEN, Vec::new());
            let has = |text| find(&found, text).is_some();
            match (
                has("Add folder…"),
                has("Interface scale"),
                has("Gapless playback"),
            ) {
                (true, false, false) => Section::Library,
                (false, true, false) => Section::Appearance,
                (false, false, true) => Section::Playback,
                _ => panic!("{found:?}"),
            }
        };
        let choose = |app: &mut App, label| {
            let found = settings_frame(app, &ctx, SCREEN, Vec::new());
            let at = find(&found, label).expect("in the window").center();
            click(app, &ctx, at);
        };

        // Shown last at Appearance, and closed.
        appearance_settings(&mut app, &ctx, SCREEN);
        choose(&mut app, "Close");
        assert!(!app.ui.modals.settings_open);
        app.open_settings_at(Section::Library);
        assert_eq!(shown(&mut app), Section::Library);

        // Already open at another section.
        choose(&mut app, "Appearance");
        assert_eq!(shown(&mut app), Section::Appearance);
        app.open_settings_at(Section::Library);
        assert_eq!(shown(&mut app), Section::Library);

        // The asked section does not stick.
        choose(&mut app, "Playback");
        assert_eq!(shown(&mut app), Section::Playback);
        choose(&mut app, "Close");
        app.open_settings();
        assert_eq!(shown(&mut app), Section::Playback);
    }

    #[test]
    fn row_effects_switch() {
        let (mut app, _ports) = App::for_test(crate::config::Config::default(), None);
        let ctx = ctx();
        appearance_settings(&mut app, &ctx, SCREEN);
        assert!(app.cfg.row_effects);
        for on in [false, true] {
            let found = settings_frame(&mut app, &ctx, SCREEN, Vec::new());
            let label = find(&found, "Playlist row effects").expect("the row label");
            // The box starts the control column, where the hint below it starts too.
            let hint = find(
                &found,
                "Removed rows fade out and the rest slide up. \
                 A keyboard move enlarges the row under the cursor.",
            )
            .expect("the hint");
            let at = Pos2::new(hint.left() + 6.0, label.center().y);
            click(&mut app, &ctx, at);
            assert_eq!(app.cfg.row_effects, on);
        }
    }

    #[test]
    fn watch_folders_switch() {
        // No folders, so that the watcher turned on again watches nothing of the user's.
        let cfg = crate::config::Config {
            library_roots: Vec::new(),
            ..Default::default()
        };
        // The switch starts a watcher only with a database.
        let db = crate::library::db::open_memory().unwrap();
        let (mut app, _ports) = App::for_test(cfg, Some(db));
        let ctx = ctx();
        app.ui.modals.settings_open = true;
        ctx.data_mut(|d| d.insert_temp(Id::new("settings-section"), Section::Library));
        for _ in 0..4 {
            settings_frame(&mut app, &ctx, SCREEN, Vec::new());
        }
        assert!(app.cfg.watch_library);
        for on in [false, true] {
            let found = settings_frame(&mut app, &ctx, SCREEN, Vec::new());
            let label = find(&found, "Watch folders").expect("the row label");
            // The box starts the control column, as the word for no folders does.
            let none = find(&found, "None").expect("no folders");
            let at = Pos2::new(none.left() + 6.0, label.center().y);
            click(&mut app, &ctx, at);
            assert_eq!(app.cfg.watch_library, on);
            assert_eq!(app.watching(), (on, on), "watcher, start scan");
        }
    }

    #[test]
    fn the_library_section_starts_and_cancels_a_measurement() {
        let dir = crate::config::test_dir("settings-measure");
        let db = crate::library::db::open_memory().unwrap();
        let (mut app, _ports) = App::for_test(crate::config::Config::default(), Some(db));
        app.db_path = dir.join("library.db");
        let ctx = ctx();
        app.ui.modals.settings_open = true;
        ctx.data_mut(|d| d.insert_temp(Id::new("settings-section"), Section::Library));
        for _ in 0..4 {
            settings_frame(&mut app, &ctx, SCREEN, Vec::new());
        }
        let button = |app: &mut App, text: &str| {
            let found = settings_frame(app, &ctx, SCREEN, Vec::new());
            on_row(&found, "Loudness", text).center()
        };

        // Off with an empty library.
        let at = button(&mut app, "Measure loudness");
        click(&mut app, &ctx, at);
        assert!(app.loudness.is_none());

        app.library = vec![crate::library::Track {
            path: dir.join("gone.wav"),
            ..Default::default()
        }];
        settings_frame(&mut app, &ctx, SCREEN, Vec::new());
        click(&mut app, &ctx, at);
        assert!(app.loudness.is_some());
        settings_frame(&mut app, &ctx, SCREEN, Vec::new());
        let at = button(&mut app, "Cancel");
        let found = settings_frame(&mut app, &ctx, SCREEN, Vec::new());
        on_row(&found, "Loudness", "Measuring 0/0");
        click(&mut app, &ctx, at);
        assert!(app.loudness.as_ref().unwrap().cancelling);
    }

    #[test]
    fn playlist_text_applies_live_and_resets() {
        // Saved low, so a large text needs a higher window.
        let mut cfg = crate::config::Config::default();
        cfg.window.h = Some(crate::ui::MAIN_H + 200.0);
        let (mut app, _ports) = App::for_test(cfg, None);
        let ctx = ctx();
        appearance_settings(&mut app, &ctx, SCREEN);
        let frame = |app: &mut App, events| settings_frame(app, &ctx, SCREEN, events);
        let reset = |app: &mut App| {
            let found = frame(app, Vec::new());
            on_row(&found, "Playlist text", "Reset").center()
        };
        // Ends the wait for a window, so the next one shows a resize request.
        let end_settling = |app: &mut App| {
            let later = std::time::Instant::now() + std::time::Duration::from_secs(3);
            app.sync_zoom(&ctx, later);
            assert!(!app.window_settling());
        };
        // Disabled at the default.
        let at = reset(&mut app);
        click(&mut app, &ctx, at);
        assert!(!app.cfg_unsaved(), "Reset at 12 did something");

        let found = frame(&mut app, Vec::new());
        let value = on_row(&found, "Playlist text", "12");
        let spacing = ctx.global_style().spacing.clone();
        let rail_right = value.left() - spacing.button_padding.x - spacing.item_spacing.x;
        let from = Pos2::new(rail_right - spacing.slider_width * 0.5, value.center().y);
        end_settling(&mut app);
        frame(&mut app, vec![Event::PointerMoved(from)]);
        frame(&mut app, vec![press(from, true)]);
        for dx in [15.0, 30.0] {
            frame(
                &mut app,
                vec![Event::PointerMoved(from + egui::vec2(dx, 0.0))],
            );
        }
        // Applied before the release.
        let dragged = app.cfg.playlist_text_size;
        // Above 15 the least playlist height passes the saved one.
        assert!(dragged > 15.0 && dragged <= 24.0, "{dragged}");
        assert!(app.window_settling(), "the slider asked for no resize");
        assert_eq!(dragged.fract(), 0.0);
        assert!(app.cfg_unsaved());
        frame(&mut app, vec![press(from + egui::vec2(30.0, 0.0), false)]);
        assert_eq!(app.cfg.playlist_text_size, dragged);

        // Reset goes the same way to the window as the slider.
        app.update_cfg(|c| c.playlist_text_size = 24.0);
        end_settling(&mut app);
        let at = reset(&mut app);
        click(&mut app, &ctx, at);
        assert_eq!(app.cfg.playlist_text_size, 12.0);
        assert!(app.window_settling(), "Reset asked for no resize");

        // Reset from 24 leaves the interface scale alone, and the scale's Reset leaves the size.
        app.update_cfg(|c| (c.ui_scale, c.playlist_text_size) = (1.5, 24.0));
        let at = reset(&mut app);
        click(&mut app, &ctx, at);
        assert_eq!((app.cfg.playlist_text_size, app.cfg.ui_scale), (12.0, 1.5));
        app.update_cfg(|c| c.playlist_text_size = 20.0);
        let found = frame(&mut app, Vec::new());
        let at = on_row(&found, "Interface scale", "Reset").center();
        click(&mut app, &ctx, at);
        assert_eq!((app.cfg.playlist_text_size, app.cfg.ui_scale), (20.0, 1.0));

        // A typed value applies on Enter only.
        let found = frame(&mut app, Vec::new());
        let at = on_row(&found, "Playlist text", "20").center();
        click(&mut app, &ctx, at);
        frame(&mut app, vec![key(egui::Key::A, egui::Modifiers::COMMAND)]);
        for c in ["1", "6"] {
            frame(&mut app, vec![Event::Text(c.to_owned())]);
            assert_eq!(app.cfg.playlist_text_size, 20.0, "applied while typing {c}");
        }
        frame(&mut app, vec![key(egui::Key::Enter, egui::Modifiers::NONE)]);
        frame(&mut app, Vec::new());
        assert_eq!(app.cfg.playlist_text_size, 16.0);
    }

    #[test]
    fn dragged_settings_act_before_the_release() {
        let rail_at = |app: &mut App, ctx: &egui::Context, slider: DragSlider, frac: f32| -> Pos2 {
            let found = settings_frame(app, ctx, SCREEN, Vec::new());
            let value = on_row(&found, slider.label(), slider.shown());
            let spacing = ctx.global_style().spacing.clone();
            let rail_right = value.left() - spacing.button_padding.x - spacing.item_spacing.x;
            Pos2::new(
                rail_right - spacing.slider_width * (1.0 - frac),
                value.center().y,
            )
        };

        for slider in DRAG_SLIDERS {
            let at = format!("{slider:?}");
            let (mut app, ports) = App::for_test(test_cfg(), None);
            let ctx = ctx();
            settings_at(&mut app, &ctx, slider.section());
            let from = rail_at(&mut app, &ctx, slider, 0.5);
            let step = |app: &mut App, events| {
                settings_frame(app, &ctx, SCREEN, events);
            };
            step(&mut app, vec![Event::PointerMoved(from)]);
            step(&mut app, vec![press(from, true)]);
            let mut last = slider.value(&app);
            let mut last_held = slider.held(&app);
            if slider.holds() {
                slider.check(
                    &app,
                    &ports,
                    slider.old(),
                    &format!("{at}: applied on press"),
                );
                assert!(last_held.is_some(), "{at}: no held value on press");
            }
            for (i, dx) in [15.0, 30.0].into_iter().enumerate() {
                let at_move = format!("{at} move {}", i + 1);
                step(
                    &mut app,
                    vec![Event::PointerMoved(from + egui::vec2(dx, 0.0))],
                );
                if slider.holds() {
                    slider.check(
                        &app,
                        &ports,
                        slider.old(),
                        &format!("{at_move}: applied during the drag"),
                    );
                    let held = slider
                        .held(&app)
                        .unwrap_or_else(|| panic!("{at_move}: no held value"));
                    assert_ne!(
                        Some(held),
                        last_held,
                        "{at_move}: held value did not change"
                    );
                    last_held = Some(held);
                } else {
                    let got = slider.value(&app);
                    assert_ne!(
                        got, last,
                        "{at_move}: value {got} did not change from {last}"
                    );
                    slider.check(&app, &ports, got, &at_move);
                    last = got;
                }
            }
            let end = from + egui::vec2(30.0, 0.0);
            step(&mut app, vec![press(end, false)]);
            let want = if slider.holds() {
                last_held.unwrap()
            } else {
                last
            };
            slider.check(&app, &ports, want, &format!("{at}: after release"));
            step(&mut app, Vec::new());
            slider.check(&app, &ports, want, &format!("{at}: next frame"));
            if slider.holds() {
                assert_eq!(slider.held(&app), None, "{at}: held value after release");
            }
        }

        // A click on the rail without a move: applied by its release, Speed too.
        for slider in DRAG_SLIDERS {
            let at = format!("{slider:?} click");
            let (mut app, ports) = App::for_test(test_cfg(), None);
            let ctx = ctx();
            settings_at(&mut app, &ctx, slider.section());
            let point = rail_at(&mut app, &ctx, slider, 0.75);
            let step = |app: &mut App, events| {
                settings_frame(app, &ctx, SCREEN, events);
            };
            step(&mut app, vec![Event::PointerMoved(point)]);
            step(&mut app, vec![press(point, true)]);
            let held = slider.held(&app);
            let want = if slider.holds() {
                slider.check(
                    &app,
                    &ports,
                    slider.old(),
                    &format!("{at}: applied on press"),
                );
                let held = held.unwrap_or_else(|| panic!("{at}: no held value on press"));
                assert_ne!(held, slider.old(), "{at}: held {held} is the old value");
                step(&mut app, vec![press(point, false)]);
                slider.check(&app, &ports, held, &format!("{at}: after release"));
                held
            } else {
                let got = slider.value(&app);
                assert_ne!(got, slider.old(), "{at}: press changed nothing");
                slider.check(&app, &ports, got, &format!("{at}: press"));
                step(&mut app, vec![press(point, false)]);
                slider.check(&app, &ports, got, &format!("{at}: after release"));
                got
            };
            step(&mut app, Vec::new());
            slider.check(&app, &ports, want, &format!("{at}: next frame"));
        }

        // Arrow key on a focused slider: one step at once, Speed too.
        for slider in DRAG_SLIDERS {
            let at = format!("{slider:?} arrow");
            let (mut app, ports) = App::for_test(test_cfg(), None);
            let ctx = ctx();
            settings_at(&mut app, &ctx, slider.section());
            let point = rail_at(&mut app, &ctx, slider, 0.5);
            let mut focused = false;
            for _ in 0..100 {
                settings_frame(
                    &mut app,
                    &ctx,
                    SCREEN,
                    vec![key(egui::Key::Tab, egui::Modifiers::NONE)],
                );
                settings_frame(&mut app, &ctx, SCREEN, Vec::new());
                let Some(id) = ctx.memory(|m| m.focused()) else {
                    continue;
                };
                if ctx
                    .read_response(id)
                    .is_some_and(|r| r.rect.contains(point))
                {
                    focused = true;
                    break;
                }
            }
            assert!(focused, "{at}: Tab never focused the slider");
            settings_frame(
                &mut app,
                &ctx,
                SCREEN,
                vec![key(egui::Key::ArrowRight, egui::Modifiers::NONE)],
            );
            slider.check(
                &app,
                &ports,
                slider.old() + slider.step(),
                &format!("{at}: ArrowRight"),
            );
            settings_frame(
                &mut app,
                &ctx,
                SCREEN,
                vec![key(egui::Key::ArrowLeft, egui::Modifiers::NONE)],
            );
            slider.check(&app, &ports, slider.old(), &format!("{at}: ArrowLeft"));
        }
    }

    #[test]
    fn closing_settings_drops_a_held_scale() {
        let (mut app, _ports) = App::for_test(crate::config::Config::default(), None);
        let ctx = ctx();
        appearance_settings(&mut app, &ctx, SCREEN);
        app.ui.scale_drag = Some(1.5);
        app.ui.speed_drag = Some(1.5);
        settings_frame(
            &mut app,
            &ctx,
            SCREEN,
            vec![key(egui::Key::Escape, egui::Modifiers::NONE)],
        );
        assert!(!app.ui.modals.settings_open);
        assert_eq!(
            (app.ui.scale_drag, app.ui.speed_drag, app.cfg.ui_scale),
            (None, None, 1.0)
        );
    }

    #[test]
    fn settings_fit_small_window() {
        let sizes = [egui::vec2(480.0, 270.0), egui::vec2(560.0, 206.0), SCREEN];
        for (tall, size) in [false, true]
            .into_iter()
            .flat_map(|t| sizes.map(|s| (t, s)))
        {
            let (mut app, _ports) = App::for_test(crate::config::Config::default(), None);
            let ctx = if tall { tall_ctx() } else { ctx() };
            appearance_settings(&mut app, &ctx, size);
            let found = settings_frame(&mut app, &ctx, size, Vec::new());
            let window = Rect::from_min_size(Pos2::ZERO, size);
            let state = format!("{size:?}, tall {tall}");
            for text in ["Close"].into_iter().chain(SECTIONS.map(|(_, l)| l)) {
                let r = find(&found, text).unwrap_or_else(|| panic!("{state}: no {text}"));
                assert!(window.contains_rect(r), "{state}: {text} at {r:?}");
            }
            let modal = ctx
                .memory(|m| m.area_rect(Id::new("settings")))
                .expect("the modal");
            // In the lowest window a tall font makes the section list the height, and the
            // frame margin overhangs by a few points; Close and the list are inside (above).
            if size.y > crate::ui::MAIN_H || !tall {
                assert!(window.contains_rect(modal), "{state}: {modal:?}");
            }
            if size.y == 270.0 && !tall {
                let r = find(&found, "Interface scale").expect("the row without scrolling");
                assert!(window.contains_rect(r), "{state}: {r:?}");
            }
            if size == SCREEN {
                // As wide as before: 560 points and the frame around them.
                let frame = egui::Frame::popup(&ctx.global_style()).total_margin();
                assert_eq!(modal.width(), 560.0 + frame.sum().x, "{state}");
            }
        }
    }

    #[test]
    fn settings_warn_while_the_window_is_too_small() {
        for (scale, size, want) in [
            (2.0, egui::vec2(480.0, 1048.0), true),
            (2.0, SCREEN, false),
            (1.0, egui::vec2(480.0, 1048.0), false),
        ] {
            let cfg = crate::config::Config {
                ui_scale: scale,
                ..Default::default()
            };
            let (mut app, _ports) = App::for_test(cfg, None);
            let ctx = ctx();
            appearance_settings(&mut app, &ctx, size);
            let found = settings_frame(&mut app, &ctx, size, Vec::new());
            // The hint wraps, so only its start is matched.
            let shown = found
                .iter()
                .any(|(t, _)| t.starts_with("The window is too small"));
            assert_eq!(shown, want, "scale {scale}, {size:?}");
        }
    }

    #[test]
    fn wrapped_hint_stays_clear_of_the_next_row() {
        let cfg = crate::config::Config {
            ui_scale: 2.0,
            ..Default::default()
        };
        let (mut app, _ports) = App::for_test(cfg, None);
        let ctx = tall_ctx();
        let size = egui::vec2(480.0, 1048.0);
        appearance_settings(&mut app, &ctx, size);
        let found = settings_frame(&mut app, &ctx, size, Vec::new());
        let (_, hint) = found
            .iter()
            .find(|(t, _)| t.starts_with("The window is too small"))
            .expect("the hint");
        let above = find(&found, "Interface scale").expect("the scale row");
        let below = find(&found, "Ctrl+D").expect("the double size row");
        assert!(
            hint.height() > 2.0 * below.height(),
            "not wrapped: {hint:?}"
        );
        assert!(hint.top() >= above.bottom(), "{hint:?} over {above:?}");
        assert!(hint.bottom() <= below.top(), "{hint:?} over {below:?}");
    }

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
        ctx.run_ui(input, |ui| ui_fn(ui))
            .drop_without_applying_deltas();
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
        modal_frame_with(ctx, events, section, &|ui, _| ui.label("right column"))
    }

    /// `modal_frame` with `body` as the content of the right column. `Rects::right` is the
    /// rect of the response `body` returns.
    fn modal_frame_with(
        ctx: &egui::Context,
        events: Vec<Event>,
        section: &mut Section,
        body: &dyn Fn(&mut egui::Ui, Section) -> egui::Response,
    ) -> Rects {
        let mut out = None;
        frame(ctx, events, |ui| {
            let r = Modal::new(Id::new("t")).show(ui.ctx(), |ui| {
                ui.set_width(560.0);
                ui.label("Settings");
                ui.separator();
                let mut right = Rect::NOTHING;
                let mut shown = Section::Library;
                let split = section_split(ui, &Theme::winamp(), section, |ui, s| {
                    shown = s;
                    right = body(ui, s).rect;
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
        let r = settle(
            &ctx,
            vec![Event::PointerMoved(item(&rest, widest(&ctx).0))],
            &mut section,
        );
        let st = ctx.global_style();
        let body_height = BODY_ROWS * (st.spacing.interact_size.y + st.spacing.item_spacing.y);
        assert!(
            r.modal.height() < body_height + 120.0,
            "modal too tall: {:?}",
            r.modal
        );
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
        let w = &st.visuals.widgets;
        let stroke = [w.inactive, w.hovered, w.active, w.open]
            .iter()
            .map(|v| v.bg_stroke.width)
            .fold(0.0, f32::max);
        let left_right =
            r.close.left() + widest(&ctx).1 + 2.0 * st.spacing.button_padding.x + 2.0 * stroke;
        let line = left_right + st.spacing.item_spacing.x + SPLIT_SPACING / 2.0;
        assert!(
            (r.line_x - line).abs() < 1.0,
            "line at {}, want {line}",
            r.line_x
        );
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
            assert!(
                hovered.items[i].contains(pointer),
                "pointer outside item {i}"
            );
            assert_eq!(hovered.hover_count, 1, "not exactly one item hovered");
            assert_eq!(hovered.hovered, Some(i), "egui hovers another item");
            assert_eq!(
                Rects {
                    hovered: None,
                    hover_count: 0,
                    ..hovered
                },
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
            assert_eq!(
                hovered.hover_count, 1,
                "item {i}: not exactly one item hovered"
            );
            assert_eq!(hovered.hovered, Some(i), "egui hovers another item");
            assert_eq!(
                Rects {
                    hovered: None,
                    hover_count: 0,
                    ..hovered
                },
                rest,
                "hover on {i} changed the layout"
            );
        }
    }

    #[test]
    fn click_shows_the_section_in_the_next_frame() {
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
        assert_eq!(r.shown, SECTIONS[0].0, "body changed in the click frame");
        assert_eq!(section, SECTIONS[2].0);
        let r = modal_frame(&ctx, Vec::new(), &mut section);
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
                    out = Some(
                        ui.horizontal(|ui| {
                            ui.label("Visualization");
                            let rs = visualization_row(ui, &mut v);
                            let after = ui.label("after").rect;
                            (
                                rs.iter().map(|r| (r.rect, r.hovered())).collect::<Vec<_>>(),
                                after,
                            )
                        })
                        .inner,
                    );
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

    /// Stub bodies of very different sizes, one per section.
    fn stub_body(ui: &mut egui::Ui, s: Section) -> egui::Response {
        match s {
            Section::Library => {
                let first = ui.label("line 0");
                for i in 1..40 {
                    ui.label(format!("line {i}"));
                }
                first
            }
            Section::Playback => ui.label("one"),
            Section::Audio => ui.allocate_response(egui::vec2(900.0, 10.0), egui::Sense::hover()),
            Section::Appearance => ui.add(egui::Label::new("word ".repeat(120)).wrap()),
            Section::Downloads => ui.allocate_response(egui::Vec2::ZERO, egui::Sense::hover()),
        }
    }

    fn modal_is_one_size_in(ctx: egui::Context) {
        let mut section = Section::Library;
        let mut last = settle_with(&ctx, Vec::new(), &mut section);
        let mut modals = Vec::new();
        for (i, (want, _)) in SECTIONS.iter().enumerate() {
            let target = item(&last, i);
            let button = |pressed| Event::PointerButton {
                pos: target,
                button: PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            modal_frame_with(
                &ctx,
                vec![Event::PointerMoved(target)],
                &mut section,
                &stub_body,
            );
            modal_frame_with(&ctx, vec![button(true)], &mut section, &stub_body);
            modal_frame_with(&ctx, vec![button(false)], &mut section, &stub_body);
            assert_eq!(section, *want, "click on item {i} did not switch");
            let mut r = modal_frame_with(&ctx, Vec::new(), &mut section, &stub_body);
            for _ in 0..4 {
                r = modal_frame_with(&ctx, Vec::new(), &mut section, &stub_body);
            }
            modals.push(r.modal);
            last = r;
        }
        for (i, m) in modals.iter().enumerate() {
            assert_eq!(*m, modals[0], "section {i} has another modal rect");
            assert!(
                Rect::from_min_size(Pos2::ZERO, SCREEN).contains_rect(*m),
                "modal off screen in section {i}: {m:?}"
            );
        }
    }

    fn settle_with(ctx: &egui::Context, events: Vec<Event>, section: &mut Section) -> Rects {
        let mut r = modal_frame_with(ctx, events, section, &stub_body);
        for _ in 0..4 {
            r = modal_frame_with(ctx, Vec::new(), section, &stub_body);
        }
        r
    }

    #[test]
    fn modal_is_one_size_for_every_section() {
        modal_is_one_size_in(ctx());
    }

    #[test]
    fn modal_is_one_size_for_every_section_with_a_tall_font() {
        modal_is_one_size_in(tall_ctx());
    }

    #[test]
    fn form_controls_share_one_left_edge() {
        let ctx = ctx();
        let mut lefts: Vec<(&str, f32)> = Vec::new();
        for _ in 0..3 {
            lefts.clear();
            frame(&ctx, Vec::new(), |ui| {
                // The left edge of the first control of a row, as the control closure sees it.
                let mut edge = |ui: &mut egui::Ui, name, label, add: &dyn Fn(&mut egui::Ui)| {
                    let mut x = 0.0;
                    row(ui, label, |ui| {
                        x = ui.cursor().left();
                        add(ui);
                    });
                    lefts.push((name, x));
                };
                form(ui, "t-a", |ui| {
                    edge(ui, "checkbox", "", &|ui| {
                        ui.checkbox(&mut false, "");
                    });
                    edge(ui, "sleep", "Sleep timer", &|ui| {
                        ui.add(egui::DragValue::new(&mut 5).suffix(" min"));
                        let _ = ui.button("Start");
                    });
                    edge(ui, "slider", "Highest resolution", &|ui| {
                        ui.add(egui::Slider::new(&mut 1.0_f64, 0.0..=2.0));
                    });
                });
                form(ui, "t-b", |ui| {
                    edge(ui, "cover", "Cover", &|ui| {
                        ui.checkbox(&mut false, "");
                    });
                    edge(ui, "combo", "Output device", &|ui| {
                        egui::ComboBox::from_id_salt("dev")
                            .selected_text("default")
                            .show_ui(ui, |ui| {
                                ui.label("x");
                            });
                    });
                });
            });
        }
        let first = lefts[0].1;
        for (name, x) in &lefts {
            assert!(
                (x - first).abs() < 0.5,
                "{name} control starts at {x}, want {first}: {lefts:?}"
            );
        }
    }

    #[test]
    fn controls_start_at_one_x_in_every_section() {
        let size = egui::vec2(798.0, 1048.0);
        let (mut app, _ports) = App::for_test(crate::config::Config::default(), None);
        app.set_tool_status(crate::download::ToolStatus {
            ytdlp: Some(Ok("2026.12.12".into())),
            ffmpeg: Some(Ok("ffmpeg version n9.0".into())),
            mpv: Some(Ok("v0.42.0".into())),
        });
        let ctx = ctx();
        // As wide as the app's Nerd Font, so that the longest label is over 140.
        ctx.all_styles_mut(|st| {
            for ts in [egui::TextStyle::Button, egui::TextStyle::Body] {
                st.text_styles.insert(ts, egui::FontId::monospace(13.0));
            }
        });
        app.ui.modals.settings_open = true;
        let pad = ctx.global_style().spacing.button_padding.x.round();
        // One text of the control column per section, and how far into that column it starts.
        let probes = [
            (Section::Library, "Add folder…", pad),
            (Section::Playback, "On track change", 0.0),
            (Section::Audio, "Peaks are never clipped.", 0.0),
            (Section::Appearance, "Removed rows fade out", 0.0),
            (Section::Downloads, "Off: a playlist URL", 0.0),
        ];
        let lefts = probes.map(|(section, text, inset)| {
            ctx.data_mut(|d| d.insert_temp(Id::new("settings-section"), section));
            let mut found = Vec::new();
            for _ in 0..5 {
                found = settings_frame(&mut app, &ctx, size, Vec::new());
            }
            let (_, r) = found
                .iter()
                .find(|(t, _)| t.starts_with(text))
                .unwrap_or_else(|| panic!("{text:?} is not painted: {found:?}"));
            if section == Section::Appearance {
                let label = find(&found, "Playlist row effects").expect("the label");
                assert!(label.width() > 140.0, "too narrow a font: {label:?}");
            }
            (section, r.left() - inset)
        });
        for (section, x) in lefts {
            assert!(
                // Glyph boxes: a side bearing is up to a point.
                (x - lefts[0].1).abs() <= 1.5,
                "{section:?} controls start at {x}: {lefts:?}"
            );
        }
    }

    #[test]
    fn hover_frame_inside_reserved_size() {
        let ctx = tall_ctx();
        // Padding above the stroke width, so a missing padding term shows.
        ctx.all_styles_mut(|st| st.spacing.button_padding.y = 4.0);
        frame(&ctx, Vec::new(), |_| {});
        let (i, _) = widest(&ctx);
        let mut checked = false;
        frame(&ctx, Vec::new(), |ui| {
            let font = egui::TextStyle::Button.resolve(ui.style());
            let galley = ui
                .painter()
                .layout_no_wrap(SECTIONS[i].1.to_owned(), font, egui::Color32::PLACEHOLDER)
                .size();
            let framed = galley.y + 2.0 * ui.spacing().button_padding.y;
            let reserved = steady_size(ui, SECTIONS[i].1).y;
            assert!(
                reserved >= framed,
                "reserved height {reserved} < framed height {framed}"
            );
            checked = true;
        });
        assert!(checked);
    }
}
