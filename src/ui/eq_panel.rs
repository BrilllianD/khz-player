//! 10-band equalizer window.

use egui::{Align2, FontId, Rect, Sense, Slider, Stroke, TextStyle, Ui, pos2, vec2};

use super::widgets;
use crate::app::{App, PromptKind};
use crate::audio::dsp::BAND_LABELS;
use crate::config::BANDS;
use crate::eq_presets::{MAX_DB, Preset};

/// Width of the preamp's column; the ten bands share what is right of the dB scale.
const PRE_W: f32 = 40.0;

/// Gap between the controls of the top row, and the side padding of the presets box, when the
/// row is too narrow for a box with text.
const NARROW_GAP: f32 = 2.0;
const NARROW_PAD: f32 = 2.0;

/// Whether the top row holds every control and a presets box wide enough for "…" and its arrow.
fn row_has_room_for_preset_name(ui: &Ui) -> bool {
    let font = TextStyle::Button.resolve(ui.style());
    let text = |s: &str| {
        ui.painter()
            .layout_no_wrap(s.to_owned(), font.clone(), egui::Color32::PLACEHOLDER)
            .size()
            .x
    };
    let sp = ui.spacing();
    let pad = 2.0 * sp.button_padding.x;
    let toggles: f32 = ["ON", "AUTO"]
        .map(|s| widgets::led_toggle_width(ui, s))
        .iter()
        .sum();
    let buttons: f32 = ["Reset", "Save…", "Delete"]
        .map(|s| text(s) + pad)
        .iter()
        .sum();
    let preset_box = text("…") + sp.icon_spacing + sp.icon_width + pad;
    toggles + buttons + preset_box + 5.0 * sp.item_spacing.x <= ui.available_width()
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let theme = app.theme.clone();
    let r = ui.max_rect().shrink(8.0);

    // --- header row: ON / AUTO / presets ------------------------------------
    let header = Rect::from_min_size(r.min, vec2(r.width(), 20.0));
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(header)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
        |ui| {
            let narrow = !row_has_room_for_preset_name(ui);
            if narrow {
                ui.spacing_mut().item_spacing.x = NARROW_GAP;
            }
            if widgets::led_toggle(ui, app.cfg.eq.enabled, "ON", &theme).clicked() {
                app.update_cfg(|c| c.eq.enabled = !c.eq.enabled);
                app.push_eq();
            }
            if widgets::led_toggle(ui, app.cfg.eq.auto, "AUTO", &theme)
                .on_hover_text("Remember the chosen preset per track")
                .clicked()
            {
                app.update_cfg(|c| c.eq.auto = !c.eq.auto);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let user = app.user_presets.iter().any(|p| p.name == app.cfg.eq.preset);
                if ui
                    .add_enabled(user, egui::Button::new("Delete"))
                    .on_hover_text("Delete this user preset")
                    .clicked()
                {
                    let name = app.cfg.eq.preset.clone();
                    app.delete_user_preset(&name);
                }
                if ui.button("Save…").clicked() {
                    app.open_prompt(PromptKind::SavePreset, app.cfg.eq.preset.clone());
                }
                if ui.button("Reset").clicked() {
                    app.reset_eq();
                }
                let mut chosen: Option<Preset> = None;
                let label = if app.cfg.eq.preset.is_empty() {
                    "Presets".to_string()
                } else {
                    app.cfg.eq.preset.clone()
                };
                // Without room for text the box is its arrow, and the tooltip names the preset.
                let (shown, width) = if narrow {
                    ui.spacing_mut().button_padding.x = NARROW_PAD;
                    ui.spacing_mut().icon_spacing = 0.0;
                    (String::new(), 0.0)
                } else {
                    (label.clone(), ui.available_width().min(170.0))
                };
                let combo = egui::ComboBox::from_id_salt("eq-presets")
                    .selected_text(shown)
                    .width(width)
                    .truncate()
                    .height(400.0)
                    .show_ui(ui, |ui| {
                        if !app.user_presets.is_empty() {
                            ui.label(egui::RichText::new("User").color(theme.text_dim));
                            for p in &app.user_presets {
                                if widgets::steady_selectable(
                                    ui,
                                    app.cfg.eq.preset == p.name,
                                    &p.name,
                                )
                                .clicked()
                                {
                                    chosen = Some(p.clone());
                                }
                            }
                            ui.separator();
                        }
                        for p in app
                            .builtin_presets
                            .iter()
                            .filter(|b| !app.user_presets.iter().any(|u| u.name == b.name))
                        {
                            if widgets::steady_selectable(ui, app.cfg.eq.preset == p.name, &p.name)
                                .clicked()
                            {
                                chosen = Some(p.clone());
                            }
                        }
                    });
                if narrow {
                    combo.response.on_hover_text(label);
                }
                if let Some(p) = chosen {
                    app.apply_preset(&p);
                }
            });
        },
    );

    // --- sliders ------------------------------------------------------------
    let body = Rect::from_min_max(pos2(r.left(), header.bottom() + 8.0), r.max);
    let slider_h = body.height() - 18.0;
    let mut changed = false;

    // Response curve behind the band sliders.
    let bands_left = body.left() + PRE_W + 24.0;
    let bands_right = body.right();
    let col_w = (bands_right - bands_left) / BANDS as f32;
    let curve_r = Rect::from_min_max(
        pos2(bands_left, body.top()),
        pos2(bands_right, body.top() + slider_h),
    );
    widgets::lcd(ui, curve_r, &theme);
    let mid = curve_r.center().y;
    let y_of = |db: f32| mid - db / MAX_DB * (slider_h / 2.0 - 8.0);
    {
        let p = ui.painter().with_clip_rect(curve_r);
        p.hline(curve_r.x_range(), mid, Stroke::new(1.0, theme.frame));
        let pts: Vec<egui::Pos2> = (0..BANDS)
            .map(|i| {
                pos2(
                    bands_left + col_w * (i as f32 + 0.5),
                    y_of(app.cfg.eq.bands[i]),
                )
            })
            .collect();
        let color = if app.cfg.eq.enabled {
            theme.accent
        } else {
            theme.muted
        };
        p.line(pts, Stroke::new(1.5, color.gamma_multiply(0.6)));
    }

    let slider_at = |ui: &mut Ui, x: f32, col_w, value: &mut f32, label: &str, color| -> bool {
        // egui's own thickness of a slider: a vertical one puts its rail in the middle of that
        // width, at the left of the space it gets. Its rail is 8 points shorter than the curve
        // box, so 4 points down it is centred on the 0 line.
        let thickness = ui
            .text_style_height(&TextStyle::Body)
            .max(ui.spacing().interact_size.y);
        let col = Rect::from_min_max(
            pos2(x + (col_w - thickness) / 2.0, body.top() + 4.0),
            pos2(x + (col_w + thickness) / 2.0, body.bottom()),
        );
        let mut changed = false;
        ui.scope_builder(
            egui::UiBuilder::new()
                .max_rect(col)
                .layout(egui::Layout::top_down(egui::Align::Center)),
            |ui| {
                ui.spacing_mut().slider_width = slider_h - 8.0;
                ui.spacing_mut().item_spacing.y = 2.0;
                let slider = Slider::new(value, -MAX_DB..=MAX_DB)
                    .vertical()
                    .show_value(false)
                    .trailing_fill(false);
                let resp = widgets::slider(ui, &theme, true, slider);
                changed |= resp.changed();
                // The slider senses drags only, and egui reports no double click without a
                // click sense.
                let resp = resp
                    .interact(Sense::click())
                    .on_hover_text(format!("{label}: {value:+.1} dB"));
                if resp.double_clicked() {
                    *value = 0.0;
                    changed = true;
                }
            },
        );
        ui.painter().text(
            pos2(x + col_w / 2.0, body.bottom() - 6.0),
            Align2::CENTER_CENTER,
            label,
            FontId::monospace(10.0),
            color,
        );
        changed
    };

    let mut preamp = app.cfg.eq.preamp;
    if slider_at(
        ui,
        body.left(),
        PRE_W,
        &mut preamp,
        "PRE",
        theme.text_bright,
    ) {
        changed = true;
    }
    let mut bands = app.cfg.eq.bands;
    for i in 0..BANDS {
        let x = bands_left + col_w * i as f32;
        if slider_at(ui, x, col_w, &mut bands[i], BAND_LABELS[i], theme.text) {
            changed = true;
        }
    }
    if changed {
        app.set_eq_curve(preamp, bands);
    }

    // dB scale labels.
    let scale_x = bands_left - 4.0;
    for (text, db) in scale_labels(MAX_DB) {
        let y = y_of(db);
        widgets::small_label(
            ui,
            pos2(scale_x, y),
            Align2::RIGHT_CENTER,
            &text,
            theme.text_dim,
        );
    }
}

/// Labels for the dB scale beside the curve, top to bottom, each with the dB it marks.
fn scale_labels(max_db: f32) -> [(String, f32); 3] {
    [
        (format!("+{max_db}"), max_db),
        ("0".to_string(), 0.0),
        (format!("-{max_db}"), -max_db),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use egui::{Event, PointerButton, Pos2, Shape};

    const WIDTHS: [f32; 3] = [300.0, 560.0, 860.0];

    struct Panel {
        app: App,
        ports: crate::app::TestPorts,
        ctx: egui::Context,
        width: f32,
        time: f64,
    }

    /// What a frame painted: the texts, and the slider rails as the thin tall rects.
    struct Painted {
        texts: Vec<(String, Rect)>,
        rails: Vec<Rect>,
        rects: Vec<Rect>,
        looks: Vec<(String, TextLook)>,
    }

    /// How a label is painted: a disabled button is faded.
    type TextLook = (egui::Color32, Option<egui::Color32>, f32);

    fn text_looks(out: &egui::FullOutput) -> Vec<(String, TextLook)> {
        fn collect(shape: &egui::Shape, clip: Rect, out: &mut Vec<(String, TextLook)>) {
            match shape {
                egui::Shape::Text(t) => {
                    if clip.intersects(t.visual_bounding_rect()) {
                        out.push((
                            t.galley.text().to_owned(),
                            (t.fallback_color, t.override_text_color, t.opacity_factor),
                        ));
                    }
                }
                egui::Shape::Vec(v) => v.iter().for_each(|s| collect(s, clip, out)),
                _ => {}
            }
        }
        let mut found = Vec::new();
        for c in &out.shapes {
            collect(&c.shape, c.clip_rect, &mut found);
        }
        found
    }

    impl Painted {
        fn text(&self, text: &str) -> Rect {
            self.texts
                .iter()
                .find(|(t, _)| t == text)
                .unwrap_or_else(|| panic!("{text:?} is not painted: {:?}", self.texts))
                .1
        }

        fn look(&self, text: &str) -> TextLook {
            self.looks
                .iter()
                .find(|(t, _)| t == text)
                .unwrap_or_else(|| panic!("{text:?} is not painted"))
                .1
        }
    }

    impl Panel {
        fn new(width: f32) -> Self {
            let (app, ports) = App::for_test(Config::default(), None);
            let ctx = egui::Context::default();
            app.theme.apply(&ctx);
            let mut panel = Panel {
                app,
                ports,
                ctx,
                width,
                time: 0.0,
            };
            panel.frame(Vec::new());
            panel
        }

        fn frame(&mut self, events: Vec<Event>) -> Painted {
            self.time += 0.05;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    Pos2::ZERO,
                    vec2(self.width, crate::ui::EQ_H),
                )),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let app = &mut self.app;
            let out = self.ctx.run_ui(input, |ui| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ui, |ui| show(app, ui));
            });
            let texts = crate::ui::painted_texts(&out);
            let rails = out
                .shapes
                .iter()
                .filter_map(|c| match &c.shape {
                    Shape::Rect(r) if r.rect.width() == 4.0 && r.rect.height() > 50.0 => {
                        Some(r.rect)
                    }
                    _ => None,
                })
                .collect();
            let rects = out
                .shapes
                .iter()
                .filter_map(|c| match &c.shape {
                    Shape::Rect(r) => Some(r.rect),
                    _ => None,
                })
                .collect();
            let looks = text_looks(&out);
            out.drop_without_applying_deltas();
            Painted {
                texts,
                rails,
                rects,
                looks,
            }
        }

        fn painted_rects(&mut self) -> Vec<Rect> {
            self.frame(Vec::new()).rects
        }

        /// The interface text in egui's monospace font, as the app has it in the system's.
        fn use_mono_font(&mut self) {
            let mut fonts = egui::FontDefinitions::default();
            let mono = fonts.families[&egui::FontFamily::Monospace].clone();
            fonts.families.insert(egui::FontFamily::Proportional, mono);
            self.ctx.set_fonts(fonts);
            self.frame(Vec::new());
        }

        /// A click at `pos`, long enough after the last one not to make a double click.
        fn click(&mut self, pos: Pos2) {
            self.time += 1.0;
            self.press_and_release(pos);
        }

        fn press_and_release(&mut self, pos: Pos2) {
            let button = |pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            self.frame(vec![Event::PointerMoved(pos)]);
            self.frame(vec![button(true)]);
            self.frame(vec![button(false)]);
        }

        /// The preamp for column 0, then the bands.
        fn value(&self, column: usize) -> f32 {
            match column {
                0 => self.app.cfg.eq.preamp,
                i => self.app.cfg.eq.bands[i - 1],
            }
        }

        /// The curve the audio engine has, checked against the config.
        fn assert_curve(&self, at: &str) {
            let params = self.ports.shared.eq_params();
            assert_eq!(params.enabled, self.app.cfg.eq.enabled, "{at}: enabled");
            for (column, label) in columns() {
                let want = self.value(column);
                let engine = match column {
                    0 => params.preamp_db,
                    i => params.bands_db[i - 1],
                };
                assert!(
                    (engine - want).abs() <= 1e-5,
                    "{at} {label}: engine {engine}, config {want}"
                );
            }
        }
    }

    fn columns() -> impl Iterator<Item = (usize, &'static str)> {
        std::iter::once("PRE").chain(BAND_LABELS).enumerate()
    }

    #[test]
    fn bands_fill_the_panel() {
        for width in WIDTHS {
            let painted = Panel::new(width).frame(Vec::new());
            // The panel's margin is 8, the preamp column 40 and the scale 24.
            let (bands_left, right) = (8.0 + 40.0 + 24.0, width - 8.0);
            let col_w = (right - bands_left) / BANDS as f32;
            for (i, label) in BAND_LABELS.iter().enumerate() {
                let x = painted.text(label).center().x;
                let want = bands_left + col_w * (i as f32 + 0.5);
                assert!((x - want).abs() <= 1.0, "{width} {label}: {x}, not {want}");
            }
            let last = painted.text(BAND_LABELS[BANDS - 1]).right();
            assert!(last <= right, "{width}: {last} passes {right}");
        }
    }

    #[test]
    fn sliders_stand_on_their_labels_and_the_scale() {
        for width in WIDTHS {
            let mut panel = Panel::new(width);
            let painted = panel.frame(Vec::new());
            assert_eq!(
                painted.rails.len(),
                BANDS + 1,
                "{width}: {:?}",
                painted.rails
            );
            let zero = painted.text("0").center().y;
            let top = painted.text("+12").center().y;
            let bottom = painted.text("-12").center().y;
            for (column, label) in columns() {
                let x = painted.text(label).center().x;
                let rail = painted.rails[column].center().x;
                assert!(
                    (rail - x).abs() <= 1.0,
                    "{width} {label}: rail {rail}, label {x}"
                );
                for (y, want, within) in
                    [(top, MAX_DB, 0.5), (zero, 0.0, 0.3), (bottom, -MAX_DB, 0.5)]
                {
                    panel.click(pos2(x, y));
                    let got = panel.value(column);
                    assert!(
                        (got - want).abs() <= within,
                        "{width} {label}: {got}, not {want}"
                    );
                }
                panel.click(pos2(x, top));
                panel.press_and_release(pos2(x, top));
                let got = panel.value(column);
                assert_eq!(got, 0.0, "{width} {label}: double click");
            }
        }
    }

    #[test]
    fn a_dragged_slider_acts_before_the_release() {
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let key = |key| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };

        // Each column: two moves in one drag, each in force before the next, and kept after release.
        for (column, label) in columns() {
            let at = format!("{label} drag");
            let mut panel = Panel::new(560.0);
            let painted = panel.frame(Vec::new());
            let x = painted.rails[column].center().x;
            let zero = painted.text("0").center().y;
            let top = painted.text("+12").center().y;
            let start = pos2(x, zero);
            panel.frame(vec![Event::PointerMoved(start)]);
            panel.frame(vec![button(start, true)]);
            let mut last = panel.value(column);
            for (i, frac) in [0.3, 0.7].into_iter().enumerate() {
                let y = zero + (top - zero) * frac;
                panel.frame(vec![Event::PointerMoved(pos2(x, y))]);
                let got = panel.value(column);
                assert!(
                    got > last,
                    "{at} move {}: {got} did not rise from {last}",
                    i + 1
                );
                let engine = panel.ports.shared.eq_params();
                let param = match column {
                    0 => engine.preamp_db,
                    i => engine.bands_db[i - 1],
                };
                assert!(
                    (param - got).abs() <= 1e-5,
                    "{at} move {}: engine {param} != {got}",
                    i + 1
                );
                panel.assert_curve(&format!("{at} move {}", i + 1));
                last = got;
            }
            let end = pos2(x, zero + (top - zero) * 0.7);
            panel.frame(vec![button(end, false)]);
            assert_eq!(panel.value(column), last, "{at}: release changed the value");
            panel.assert_curve(&format!("{at} release"));
            panel.frame(Vec::new());
            assert_eq!(
                panel.value(column),
                last,
                "{at}: the next frame changed the value"
            );
            panel.assert_curve(&format!("{at} next frame"));
        }

        // Dragged past the top and past the bottom: the ends of the range.
        {
            let mut panel = Panel::new(560.0);
            let painted = panel.frame(Vec::new());
            let (column, label) = (1, BAND_LABELS[0]);
            let x = painted.rails[column].center().x;
            let zero = painted.text("0").center().y;
            let top = painted.text("+12").center().y;
            let bottom = painted.text("-12").center().y;
            let start = pos2(x, zero);
            panel.frame(vec![Event::PointerMoved(start)]);
            panel.frame(vec![button(start, true)]);
            let past_top = pos2(x, top - 25.0);
            panel.frame(vec![Event::PointerMoved(past_top)]);
            let high = panel.value(column);
            assert!((high - MAX_DB).abs() <= 1e-4, "{label} past top: {high}");
            panel.assert_curve("past top");
            let past_bottom = pos2(x, bottom + 25.0);
            panel.frame(vec![Event::PointerMoved(past_bottom)]);
            let low = panel.value(column);
            assert!((low + MAX_DB).abs() <= 1e-4, "{label} past bottom: {low}");
            panel.assert_curve("past bottom");
            panel.frame(vec![button(past_bottom, false)]);
            assert!(
                (panel.value(column) + MAX_DB).abs() <= 1e-4,
                "{label} release past bottom: {}",
                panel.value(column)
            );
            panel.assert_curve("past bottom release");
        }

        // Arrow key on a Tab-focused slider: one step at once.
        {
            let mut panel = Panel::new(560.0);
            let painted = panel.frame(Vec::new());
            let x = painted.rails[0].center().x;
            let zero = painted.text("0").center().y;
            let target = pos2(x, zero);
            let mut focused = false;
            for _ in 0..40 {
                panel.frame(vec![key(egui::Key::Tab)]);
                panel.frame(Vec::new());
                let Some(id) = panel.ctx.memory(|m| m.focused()) else {
                    continue;
                };
                if panel
                    .ctx
                    .read_response(id)
                    .is_some_and(|r| r.rect.contains(target))
                {
                    focused = true;
                    break;
                }
            }
            assert!(focused, "Tab never reached the PRE slider");
            let old = panel.value(0);
            let step = 0.2;
            panel.frame(vec![key(egui::Key::ArrowDown)]);
            let down = panel.value(0);
            assert!(
                ((old - down) - step).abs() <= 1e-4,
                "ArrowDown: {old} -> {down}, want one step of {step}"
            );
            panel.assert_curve("arrow down");
            panel.frame(vec![key(egui::Key::ArrowUp)]);
            let up = panel.value(0);
            assert!(
                ((up - down) - step).abs() <= 1e-4,
                "ArrowUp: {down} -> {up}, want one step of {step}"
            );
            panel.assert_curve("arrow up");
        }

        // Double click: the slider returns to 0 dB.
        {
            let mut panel = Panel::new(560.0);
            let painted = panel.frame(Vec::new());
            let x = painted.rails[0].center().x;
            let top = painted.text("+12").center().y;
            let at = pos2(x, top);
            panel.click(at);
            let high = panel.value(0);
            assert!(high > 6.0, "a click near the top: {high}");
            panel.press_and_release(at);
            assert_eq!(panel.value(0), 0.0, "double click");
            panel.assert_curve("double click");
        }

        // Equalizer off: the curve is still sent, with `enabled` false.
        {
            let mut panel = Panel::new(560.0);
            panel.app.update_cfg(|c| c.eq.enabled = false);
            let painted = panel.frame(Vec::new());
            let (column, label) = (1, BAND_LABELS[0]);
            let x = painted.rails[column].center().x;
            let zero = painted.text("0").center().y;
            let top = painted.text("+12").center().y;
            let start = pos2(x, zero);
            panel.frame(vec![Event::PointerMoved(start)]);
            panel.frame(vec![button(start, true)]);
            let moved = pos2(x, zero + (top - zero) * 0.5);
            panel.frame(vec![Event::PointerMoved(moved)]);
            let value = panel.value(column);
            assert!(value > 0.0, "{label} while off: {value}");
            let params = panel.ports.shared.eq_params();
            assert!(!params.enabled, "equalizer off was sent as enabled");
            assert!(
                (params.bands_db[column - 1] - value).abs() <= 1e-5,
                "equalizer off: engine {:?}, config {value}",
                params.bands_db
            );
            panel.assert_curve("equalizer off");
            panel.frame(vec![button(moved, false)]);
            panel.assert_curve("equalizer off release");
        }
    }

    /// The frames of the top row's controls, left to right: the rects painted there that are as
    /// high as a control.
    fn row_controls(panel: &mut Panel) -> Vec<Rect> {
        let mut found: Vec<Rect> = Vec::new();
        for r in panel.painted_rects() {
            if r.top() < 28.0 && (16.0..=20.0).contains(&r.height()) && !found.contains(&r) {
                found.push(r);
            }
        }
        found.sort_by(|a, b| a.left().total_cmp(&b.left()));
        found
    }

    #[test]
    fn preset_box_stays_clear_of_auto() {
        let name = "a very long preset name ".repeat(3)[..60].to_owned();
        // 278 is the inside of a window 280 wide, between the section's 1 point borders.
        for width in [278.0, 300.0, 560.0, 860.0] {
            // The app's interface font is the system's monospace one, wider than egui's own.
            for mono in [false, true] {
                for preset in ["", name.as_str()] {
                    let at = format!("{width}, mono {mono}, preset {preset:?}");
                    let mut panel = Panel::new(width);
                    if mono {
                        panel.use_mono_font();
                    }
                    panel.app.update_cfg(|c| c.eq.preset = preset.to_owned());
                    panel.frame(Vec::new());
                    // ON, AUTO, the box, Reset, Save…, Delete.
                    let controls = row_controls(&mut panel);
                    assert_eq!(controls.len(), 6, "{at}: {controls:?}");
                    for pair in controls.windows(2) {
                        assert!(
                            pair[0].right() <= pair[1].left(),
                            "{at}: {:?} covers {:?}",
                            pair[1],
                            pair[0]
                        );
                    }
                    assert!(controls[0].left() >= 8.0, "{at}: {controls:?}");
                    assert!(controls[5].right() <= width - 8.0, "{at}: {controls:?}");

                    let auto = controls[1];
                    for x in [auto.left() + 0.5, auto.right() - 0.5] {
                        let was = panel.app.cfg.eq.auto;
                        panel.click(pos2(x, auto.center().y));
                        assert_eq!(panel.app.cfg.eq.auto, !was, "{at}: click at {x}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_box_without_room_for_text_names_the_preset_on_hover() {
        for (width, shown) in [(278.0, false), (560.0, true)] {
            let mut panel = Panel::new(width);
            panel.use_mono_font();
            panel.app.update_cfg(|c| c.eq.preset = "Rock".to_owned());
            panel.frame(Vec::new());
            let painted = panel.frame(Vec::new());
            let in_row = |painted: &Painted, text: &str| {
                painted
                    .texts
                    .iter()
                    .any(|(t, r)| t == text && r.top() < 28.0)
            };
            assert_eq!(in_row(&painted, "Rock"), shown, "{width}");
            if shown {
                continue;
            }
            let preset_box = row_controls(&mut panel)[2];
            panel.time += 1.0;
            panel.frame(vec![Event::PointerMoved(preset_box.center())]);
            panel.time += 1.0;
            panel.frame(Vec::new());
            let painted = panel.frame(Vec::new());
            assert!(
                painted.texts.iter().any(|(t, _)| t == "Rock"),
                "{width}: {:?}",
                painted.texts
            );
            // The box still opens the list.
            panel.click(preset_box.center());
            let painted = panel.frame(Vec::new());
            assert!(
                painted.texts.iter().any(|(t, _)| t == "Flat"),
                "{width}: {:?}",
                painted.texts
            );
        }
    }

    #[test]
    fn scale_labels_follow_range() {
        let l = scale_labels(12.0);
        assert_eq!(l.clone().map(|(t, _)| t), ["+12", "0", "-12"]);
        assert_eq!(l.map(|(_, d)| d), [12.0, 0.0, -12.0]);
        assert_eq!(scale_labels(7.5)[0].0, "+7.5");
    }

    #[test]
    fn a_deleted_preset_is_no_longer_painted() {
        let mut panel = Panel::new(560.0);
        panel.app.user_presets.push(Preset {
            name: "Rock".into(),
            preamp: 1.0,
            bands: [1.0; BANDS],
        });
        panel.app.update_cfg(|c| c.eq.preset = "Rock".into());
        let painted = panel.frame(Vec::new());
        assert_eq!(
            painted.look("Delete"),
            painted.look("Save…"),
            "Delete is on for a user preset"
        );
        assert!(painted.text("Rock").top() < 28.0);
        let at = painted.text("Delete").center();
        panel.click(at);
        let painted = panel.frame(Vec::new());
        assert!(
            painted
                .texts
                .iter()
                .any(|(t, r)| t == "Presets" && r.top() < 28.0),
            "{:?}",
            painted.texts
        );
        assert!(
            !painted.texts.iter().any(|(t, _)| t == "Rock"),
            "{:?}",
            painted.texts
        );
        assert_ne!(
            painted.look("Delete"),
            painted.look("Save…"),
            "Delete is still on with no preset"
        );

        // Sliders moved after choosing a preset: the name is empty and Delete is off.
        panel.app.user_presets.push(Preset {
            name: "Mine".into(),
            preamp: 1.0,
            bands: [1.0; BANDS],
        });
        panel.app.update_cfg(|c| c.eq.preset = "Mine".into());
        let painted = panel.frame(Vec::new());
        assert_eq!(
            painted.look("Delete"),
            painted.look("Save…"),
            "Delete is on for the chosen preset"
        );
        assert!(painted.text("Mine").top() < 28.0);
        panel.app.set_eq_curve(1.0, [1.0; BANDS]);
        let painted = panel.frame(Vec::new());
        assert_eq!(panel.app.cfg.eq.preset, "");
        assert!(
            painted
                .texts
                .iter()
                .any(|(t, r)| t == "Presets" && r.top() < 28.0),
            "{:?}",
            painted.texts
        );
        assert!(
            !painted.texts.iter().any(|(t, _)| t == "Mine"),
            "{:?}",
            painted.texts
        );
        assert_ne!(
            painted.look("Delete"),
            painted.look("Save…"),
            "Delete is still on after a slider move"
        );
    }
}
