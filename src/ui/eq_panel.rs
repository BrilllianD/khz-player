//! 10-band equalizer window.

use egui::{Align2, FontId, Rect, Sense, Slider, Stroke, TextStyle, Ui, pos2, vec2};

use super::widgets;
use crate::app::{App, PromptKind};
use crate::audio::dsp::BAND_LABELS;
use crate::config::BANDS;
use crate::eq_presets::{MAX_DB, Preset};

/// Width of the preamp's column; the ten bands share what is right of the dB scale.
const PRE_W: f32 = 40.0;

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
                    app.apply_preset(&Preset {
                        name: "Flat".into(),
                        preamp: 0.0,
                        bands: [0.0; BANDS],
                    });
                }
                let mut chosen: Option<Preset> = None;
                let label = if app.cfg.eq.preset.is_empty() {
                    "Presets".to_string()
                } else {
                    app.cfg.eq.preset.clone()
                };
                egui::ComboBox::from_id_salt("eq-presets")
                    .selected_text(label)
                    .width(ui.available_width().min(170.0))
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
        _ports: Box<dyn std::any::Any>,
        ctx: egui::Context,
        width: f32,
        time: f64,
    }

    /// What a frame painted: the texts, and the slider rails as the thin tall rects.
    struct Painted {
        texts: Vec<(String, Rect)>,
        rails: Vec<Rect>,
    }

    impl Painted {
        fn text(&self, text: &str) -> Rect {
            self.texts
                .iter()
                .find(|(t, _)| t == text)
                .unwrap_or_else(|| panic!("{text:?} is not painted: {:?}", self.texts))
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
                _ports: Box::new(ports),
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
            out.drop_without_applying_deltas();
            Painted { texts, rails }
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
    fn preset_box_stays_clear_of_auto() {
        let name = "a very long preset name ".repeat(3)[..60].to_owned();
        for width in WIDTHS {
            for preset in ["", name.as_str()] {
                let mut panel = Panel::new(width);
                panel.app.update_cfg(|c| c.eq.preset = preset.to_owned());
                panel.frame(Vec::new());
                let painted = panel.frame(Vec::new());
                // AUTO's toggle ends 6 points after its text, the box starts its padding before.
                let auto = painted.text("AUTO").right() + 6.0;
                let padding = panel.ctx.global_style().spacing.button_padding.x;
                let (text, rect) = painted
                    .texts
                    .iter()
                    .find(|(t, _)| t == "Presets" || t.starts_with("a very"))
                    .expect("the preset box shows its text");
                assert!(
                    rect.left() - padding >= auto,
                    "{width}: {text:?} at {rect:?} covers AUTO, which ends at {auto}"
                );
                assert!(rect.height() < 18.0, "{width}: {text:?} wraps: {rect:?}");
            }
        }
    }

    #[test]
    fn scale_labels_follow_range() {
        let l = scale_labels(12.0);
        assert_eq!(l.clone().map(|(t, _)| t), ["+12", "0", "-12"]);
        assert_eq!(l.map(|(_, d)| d), [12.0, 0.0, -12.0]);
        assert_eq!(scale_labels(7.5)[0].0, "+7.5");
    }
}
