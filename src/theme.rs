//! Colors: Omarchy `colors.toml` when available, classic Winamp palette otherwise.

use std::path::PathBuf;

use egui::{Color32, CornerRadius, Stroke, Visuals};

#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    pub name: String,
    pub bg: Color32,
    pub bg_dark: Color32,
    pub bg_darker: Color32,
    pub panel: Color32,
    pub frame: Color32,
    pub text: Color32,
    pub text_dim: Color32,
    pub text_bright: Color32,
    pub digits: Color32,
    pub accent: Color32,
    pub selection: Color32,
    /// Text painted on `selection`: `text_bright`, pushed only as far as contrast needs.
    pub selection_text: Color32,
    pub muted: Color32,
    pub spectrum_lo: Color32,
    pub spectrum_hi: Color32,
    pub peak: Color32,
    pub warn: Color32,
    pub dark: bool,
    /// Rails of sliders, outlines of switches and of the seek, volume and balance bars, and the
    /// scroll bar handles of dialogs (`widgets::scroll_body`): `frame`, pushed only as far as
    /// `MARK_CONTRAST` on every ground they lie on needs.
    pub control: Color32,
    /// Translucent tints painted over a list background: odd row, hovered row, current track.
    pub row_alt: Color32,
    pub row_hover: Color32,
    pub row_current: Color32,
}

/// What a list row is, for [`Theme::row_fill`].
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct RowState {
    pub selected: bool,
    pub hovered: bool,
    pub current: bool,
    pub odd: bool,
}

/// How far each row colour stands from the list background (`distance`).
const STRIPE_DISTANCE: f32 = 12.0;
const HOVER_DISTANCE: f32 = 28.0;
const CURRENT_DISTANCE: f32 = 44.0;
/// How far a selected row stands from every other row ground.
const SELECTION_DISTANCE: f32 = 20.0;

const fn hex(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

impl Theme {
    /// Contrast floor for names (WCAG AA).
    pub const TEXT_CONTRAST: f32 = 4.5;
    /// Contrast floor for numbers, marks and greyed names (WCAG for graphics).
    pub const MARK_CONTRAST: f32 = 3.0;

    pub fn winamp() -> Self {
        let mut t = Self {
            name: "winamp".into(),
            bg: hex(0x000000),
            bg_dark: hex(0x000000),
            bg_darker: hex(0x000000),
            panel: hex(0x1e2a3a),
            frame: hex(0x3b4b6b),
            text: hex(0x00ff00),
            text_dim: hex(0x00a000),
            text_bright: hex(0xffffff),
            digits: hex(0x00ff00),
            accent: hex(0x00ff00),
            selection: hex(0x0000c6),
            selection_text: Color32::TRANSPARENT,
            muted: hex(0x5a6a8a),
            spectrum_lo: hex(0x00ff00),
            spectrum_hi: hex(0xffff00),
            peak: hex(0xc0c0c0),
            warn: hex(0xff4040),
            dark: true,
            control: Color32::TRANSPARENT,
            row_alt: Color32::TRANSPARENT,
            row_hover: Color32::TRANSPARENT,
            row_current: Color32::TRANSPARENT,
        };
        t.finish_rows();
        t
    }

    /// Parses Omarchy `colors.toml`. Non-hex values are skipped and each missing
    /// role falls back to the Winamp palette.
    pub fn from_omarchy(text: &str, name: &str) -> anyhow::Result<Self> {
        let table: toml::Table = toml::from_str(text)?;
        let get = |key: &str| -> Option<Color32> {
            table.get(key).and_then(|v| v.as_str()).and_then(parse_hex)
        };
        let mut t = Self::winamp();
        t.name = name.to_string();
        let mut found = 0;
        let mut set = |dst: &mut Color32, keys: &[&str]| {
            if let Some(c) = keys.iter().find_map(|k| get(k)) {
                *dst = c;
                found += 1;
            }
        };
        set(&mut t.bg, &["background"]);
        set(&mut t.bg_dark, &["dark_background", "background"]);
        set(
            &mut t.bg_darker,
            &["darker_background", "dark_background", "background"],
        );
        set(&mut t.panel, &["lighter_background", "selection"]);
        set(&mut t.frame, &["muted", "color8"]);
        set(&mut t.text, &["foreground"]);
        set(&mut t.text_dim, &["dark_foreground", "muted", "color8"]);
        set(
            &mut t.text_bright,
            &["bright_foreground", "light_foreground", "foreground"],
        );
        set(&mut t.digits, &["accent", "foreground"]);
        set(&mut t.accent, &["accent", "blue", "color4"]);
        set(&mut t.selection, &["selection", "selection_background"]);
        set(&mut t.muted, &["muted", "color8"]);
        set(&mut t.spectrum_lo, &["green", "color2"]);
        set(&mut t.spectrum_hi, &["bright_yellow", "yellow", "color11"]);
        set(&mut t.peak, &["light_foreground", "foreground"]);
        set(&mut t.warn, &["red", "color1"]);
        if found == 0 {
            anyhow::bail!("no usable colors");
        }
        t.dark = mode_dark(table.get("mode").and_then(|v| v.as_str()), t.bg);
        t.finish_rows();
        Ok(t)
    }

    /// Computes the row tints from the palette, then moves a `selection` that is too close to
    /// another row ground toward `text`, picks the text colour for it, and derives `control`
    /// from `frame`.
    fn finish_rows(&mut self) {
        let bgs = [self.bg, self.bg_darker];
        // Just opaque enough to move the closer background by `target`, at most half opaque.
        let tint = |color: Color32, target: f32| {
            let near = bgs
                .iter()
                .map(|&bg| distance(bg.blend(color), bg))
                .fold(f32::INFINITY, f32::min);
            color.gamma_multiply((target / near.max(1.0)).min(0.5))
        };
        self.row_alt = tint(self.text, STRIPE_DISTANCE);
        self.row_hover = tint(self.text, HOVER_DISTANCE);
        self.row_current = tint(self.accent, CURRENT_DISTANCE);

        let grounds = bgs.map(|bg| {
            [
                bg,
                bg.blend(self.row_alt),
                bg.blend(self.row_hover),
                bg.blend(self.row_current),
            ]
        });
        let apart = |c: &Color32| {
            bgs.iter().all(|&bg| {
                grounds
                    .as_flattened()
                    .iter()
                    .all(|&other| distance(bg.blend(*c), other) >= SELECTION_DISTANCE)
            })
        };
        if let Some(c) = (0..=20)
            .map(|i| self.selection.lerp_to_gamma(self.text, i as f32 / 20.0))
            .find(apart)
        {
            self.selection = c;
        }
        self.selection_text = Self::readable(
            self.text_bright,
            self.bg.blend(self.selection),
            Self::TEXT_CONTRAST,
        );
        self.control = Self::readable_on(
            self.frame,
            &[self.bg, self.bg_dark, self.panel, self.bg_darker],
            Self::MARK_CONTRAST,
        );
    }

    /// The one fill of a list row, painted over the list background.
    pub fn row_fill(&self, s: RowState) -> Option<Color32> {
        if s.selected {
            Some(self.selection)
        } else if s.hovered {
            Some(self.row_hover)
        } else if s.current {
            Some(self.row_current)
        } else if s.odd {
            Some(self.row_alt)
        } else {
            None
        }
    }

    /// `fg`, pushed toward white or black only as far as `min` contrast on `ground` needs.
    pub fn readable(fg: Color32, ground: Color32, min: f32) -> Color32 {
        Self::readable_on(fg, &[ground], min)
    }

    /// `readable` for a colour used on several grounds. When none passes on all of them, the tried
    /// colour whose worst contrast is best.
    pub fn readable_on(fg: Color32, grounds: &[Color32], min: f32) -> Color32 {
        let worst = |c: Color32| {
            grounds
                .iter()
                .map(|&g| contrast(g.blend(c), g))
                .fold(f32::INFINITY, f32::min)
        };
        let mut poles = [Color32::BLACK, Color32::WHITE];
        if worst(Color32::WHITE) > worst(Color32::BLACK) {
            poles.reverse();
        }
        let tried = poles
            .into_iter()
            .flat_map(|pole| (0..=16).map(move |i| fg.lerp_to_gamma(pole, i as f32 / 16.0)));
        tried
            .clone()
            .find(|&c| worst(c) >= min)
            .or_else(|| tried.max_by(|&a, &b| worst(a).total_cmp(&worst(b))))
            .unwrap_or(fg)
    }

    /// Winamp, a dark and a light Omarchy theme.
    #[cfg(test)]
    pub(crate) fn test_palettes() -> [Theme; 3] {
        let omarchy = |text, name| Self::from_omarchy(text, name).expect("test palette");
        [
            Self::winamp(),
            omarchy(OSAKA, "osaka-jade"),
            omarchy(ROSE_PINE, "rose-pine"),
        ]
    }

    pub fn omarchy_dir() -> Option<PathBuf> {
        directories::BaseDirs::new().map(|b| b.home_dir().join(".local/state/omarchy/current"))
    }

    /// Loads the current Omarchy theme, or the Winamp palette.
    pub fn load() -> Self {
        let Some(dir) = Self::omarchy_dir() else {
            return Self::winamp();
        };
        let path = dir.join("theme/colors.toml");
        let name = std::fs::read_to_string(dir.join("theme.name"))
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| "omarchy".into());
        match std::fs::read_to_string(&path) {
            Ok(text) => match Self::from_omarchy(&text, &name) {
                Ok(t) => t,
                Err(e) => {
                    tracing::warn!("theme {}: {e}; using Winamp colors", path.display());
                    Self::winamp()
                }
            },
            Err(e) => {
                if e.kind() == std::io::ErrorKind::NotFound {
                    tracing::info!("theme {}: not found; using Winamp colors", path.display());
                } else {
                    tracing::warn!("theme {}: {e}; using Winamp colors", path.display());
                }
                Self::winamp()
            }
        }
    }

    /// True when this is the built-in Winamp palette, not an Omarchy theme.
    pub fn is_builtin(&self) -> bool {
        *self == Self::winamp()
    }

    pub fn visuals(&self) -> Visuals {
        let mut v = if self.dark {
            Visuals::dark()
        } else {
            Visuals::light()
        };
        let r = CornerRadius::ZERO;
        // No `override_text_color`: it would beat `hovered.fg_stroke` on button labels.
        v.panel_fill = self.bg;
        v.window_fill = self.bg_dark;
        v.window_stroke = Stroke::new(1.0, self.frame);
        v.window_corner_radius = r;
        v.menu_corner_radius = r;
        v.extreme_bg_color = self.bg_darker;
        v.faint_bg_color = self.bg_dark;
        v.code_bg_color = self.bg_dark;
        v.hyperlink_color = self.accent;
        v.warn_fg_color = self.warn;
        v.error_fg_color = self.warn;
        v.selection.bg_fill = self.selection;
        v.selection.stroke = Stroke::new(1.0, self.selection_text);
        v.striped = false;

        let w = &mut v.widgets;
        w.noninteractive.bg_fill = self.bg;
        w.noninteractive.weak_bg_fill = self.bg;
        w.noninteractive.bg_stroke = Stroke::new(1.0, self.frame);
        w.noninteractive.fg_stroke = Stroke::new(1.0, self.text);
        w.inactive.bg_fill = self.panel;
        w.inactive.weak_bg_fill = self.panel;
        w.inactive.bg_stroke = Stroke::new(1.0, self.frame);
        w.inactive.fg_stroke = Stroke::new(1.0, self.text);
        w.hovered.bg_fill = self.selection;
        w.hovered.weak_bg_fill = self.selection;
        w.hovered.bg_stroke = Stroke::new(1.0, self.accent);
        w.hovered.fg_stroke = Stroke::new(1.0, self.selection_text);
        w.active.bg_fill = self.accent;
        w.active.weak_bg_fill = self.accent;
        w.active.bg_stroke = Stroke::new(1.0, self.text_bright);
        // The text of a pressed or focused button, on the accent fill.
        let on_accent = Self::readable(
            self.bg_darker,
            self.bg.blend(self.accent),
            Self::TEXT_CONTRAST,
        );
        w.active.fg_stroke = Stroke::new(1.0, on_accent);
        w.open.bg_fill = self.panel;
        w.open.weak_bg_fill = self.panel;
        w.open.bg_stroke = Stroke::new(1.0, self.accent);
        w.open.fg_stroke = Stroke::new(1.0, self.text_bright);
        for wv in [
            &mut w.noninteractive,
            &mut w.inactive,
            &mut w.hovered,
            &mut w.active,
            &mut w.open,
        ] {
            wv.corner_radius = r;
            wv.expansion = 0.0;
        }
        v
    }

    pub fn apply(&self, ctx: &egui::Context) {
        let visuals = self.visuals();
        ctx.all_styles_mut(|s| {
            s.visuals = visuals.clone();
            s.spacing.item_spacing = egui::vec2(4.0, 3.0);
            s.spacing.button_padding = egui::vec2(5.0, 1.0);
            s.spacing.interact_size.y = 18.0;
            s.spacing.slider_rail_height = 4.0;
            s.spacing.window_margin = egui::Margin::same(4);
            s.spacing.menu_margin = egui::Margin::same(3);
        });
    }
}

fn parse_hex(s: &str) -> Option<Color32> {
    let h = s.trim().strip_prefix('#')?;
    if !h.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
    match h.len() {
        6 => Some(Color32::from_rgb(byte(0)?, byte(2)?, byte(4)?)),
        8 => Some(Color32::from_rgba_unmultiplied(
            byte(0)?,
            byte(2)?,
            byte(4)?,
            byte(6)?,
        )),
        _ => None,
    }
}

/// Dark or light from the `mode` key (case-blind, trimmed); a missing or unknown value
/// falls back to the background brightness.
fn mode_dark(mode: Option<&str>, bg: Color32) -> bool {
    match mode.map(str::trim) {
        Some(m) if m.eq_ignore_ascii_case("light") => false,
        Some(m) if m.eq_ignore_ascii_case("dark") => true,
        Some(m) => {
            tracing::warn!("theme mode {m:?} unknown; using background brightness");
            luminance(bg) < 0.5
        }
        None => luminance(bg) < 0.5,
    }
}

fn luminance(c: Color32) -> f32 {
    (0.2126 * c.r() as f32 + 0.7152 * c.g() as f32 + 0.0722 * c.b() as f32) / 255.0
}

/// Euclidean distance of two opaque colours in 8-bit sRGB.
fn distance(a: Color32, b: Color32) -> f32 {
    [(a.r(), b.r()), (a.g(), b.g()), (a.b(), b.b())]
        .into_iter()
        .map(|(x, y)| (f32::from(x) - f32::from(y)).powi(2))
        .sum::<f32>()
        .sqrt()
}

/// WCAG contrast ratio of two opaque colours, 1 to 21.
pub(crate) fn contrast(a: Color32, b: Color32) -> f32 {
    let relative = |c: Color32| {
        let l = egui::Rgba::from(c);
        0.2126 * l.r() + 0.7152 * l.g() + 0.0722 * l.b()
    };
    let (a, b) = (relative(a), relative(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[cfg(test)]
const OSAKA: &str = r##"
mode = "dark"
accent = "#509475"
selection = "#32473B"
muted = "#53685B"
background = "#111c18"
dark_background = "#0c1512"
darker_background = "#090f0d"
lighter_background = "#23372B"
foreground = "#C1C497"
dark_foreground = "#81B8A8"
light_foreground = "#D6D5BC"
bright_foreground = "#F7E8B2"
red = "#FF5345"
green = "#549e6a"
bright_yellow = "#E5C736"
hyprland_active_border = "rgba(509475ee) 45deg"
"##;

#[cfg(test)]
const ROSE_PINE: &str = r##"
mode = "light"
accent = "#56949f"
selection = "#dfdad9"
muted = "#cecacd"
background = "#faf4ed"
dark_background = "#ede7e1"
darker_background = "#e1dbd5"
lighter_background = "#f2e9e1"
foreground = "#575279"
dark_foreground = "#9893a5"
light_foreground = "#6e6a86"
bright_foreground = "#575279"
red = "#b4637a"
green = "#286983"
bright_yellow = "#ea9d34"
"##;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_osaka_jade() {
        let t = Theme::from_omarchy(OSAKA, "osaka-jade").unwrap();
        assert_eq!(t.bg, hex(0x111c18));
        assert_eq!(t.accent, hex(0x509475));
        assert_eq!(t.digits, hex(0x509475));
        assert_eq!(t.spectrum_hi, hex(0xE5C736));
        assert_eq!(t.text_bright, hex(0xF7E8B2));
        assert!(t.dark);
    }

    #[test]
    fn partial_falls_back_per_role() {
        let t =
            Theme::from_omarchy("background = \"#102030\"\nfoo = \"rgba(1,2,3)\"\n", "x").unwrap();
        assert_eq!(t.bg, hex(0x102030));
        assert_eq!(t.text, Theme::winamp().text);
    }

    #[test]
    fn garbage_fails() {
        assert!(Theme::from_omarchy("not = [toml", "x").is_err());
        assert!(Theme::from_omarchy("a = 1\n", "x").is_err());
    }

    #[test]
    fn mode_parse_is_case_blind_and_falls_back() {
        let (white, black) = (Color32::WHITE, Color32::BLACK);
        assert!(!mode_dark(Some("Light"), black));
        assert!(mode_dark(Some(" dark "), white));
        assert!(!mode_dark(Some("auto"), white));
        assert!(mode_dark(Some("auto"), black));
        assert!(!mode_dark(None, white));
    }

    #[test]
    fn builtin_only_for_winamp_palette() {
        assert!(Theme::winamp().is_builtin());
        assert!(
            !Theme::from_omarchy(OSAKA, "osaka-jade")
                .unwrap()
                .is_builtin()
        );
    }

    #[test]
    fn hex_parsing() {
        assert_eq!(parse_hex("#ff0000"), Some(Color32::from_rgb(255, 0, 0)));
        assert_eq!(parse_hex("#ff000080").map(|c| c.a()), Some(128));
        assert_eq!(parse_hex("ff0000"), None);
        assert_eq!(parse_hex("#ff00"), None);
        assert_eq!(parse_hex("#ééé"), None);
    }

    /// Grounds of the plain, striped, hovered, current and selected row on `bg`.
    fn grounds(t: &Theme, bg: Color32) -> [Color32; 5] {
        [
            bg,
            bg.blend(t.row_alt),
            bg.blend(t.row_hover),
            bg.blend(t.row_current),
            bg.blend(t.selection),
        ]
    }

    fn assert_tints_visible(t: &Theme) {
        for bg in [t.bg, t.bg_darker] {
            let [plain, alt, hover, current, _] = grounds(t, bg);
            for (what, a, b, min) in [
                ("alt/plain", alt, plain, 10.0),
                ("hover/plain", hover, plain, 24.0),
                ("current/plain", current, plain, 36.0),
            ] {
                let d = distance(a, b);
                assert!(d >= min, "{} on {bg:?}: {what} {d} < {min}", t.name);
            }
        }
    }

    fn assert_rows_distinct(t: &Theme) {
        assert_tints_visible(t);
        for bg in [t.bg, t.bg_darker] {
            let [plain, alt, hover, current, selected] = grounds(t, bg);
            for (what, a, b, min) in [
                ("hover/alt", hover, alt, 14.0),
                ("hover/current", hover, current, 14.0),
                ("selected/plain", selected, plain, 18.0),
                ("selected/alt", selected, alt, 18.0),
                ("selected/hover", selected, hover, 18.0),
                ("selected/current", selected, current, 18.0),
            ] {
                let d = distance(a, b);
                assert!(d >= min, "{} on {bg:?}: {what} {d} < {min}", t.name);
            }
        }
    }

    #[test]
    fn row_colours_are_distinct_in_every_test_palette() {
        let palettes = Theme::test_palettes();
        for t in &palettes {
            assert_rows_distinct(t);
        }
        let [winamp, osaka, rose] = palettes;
        assert_eq!(winamp.selection, hex(0x0000c6));
        assert_eq!(osaka.selection, hex(0x32473b));
        assert_ne!(rose.selection, hex(0xdfdad9));
    }

    #[test]
    fn translucent_selection_is_separated_after_blending() {
        let text = ROSE_PINE.replace("#dfdad9", "#dfdad940");
        assert_rows_distinct(&Theme::from_omarchy(&text, "translucent").unwrap());
    }

    #[test]
    fn row_tints_follow_the_merged_palette() {
        let t = Theme::from_omarchy("background = \"#ffffff\"\n", "white").unwrap();
        let w = Theme::winamp();
        assert_ne!(t.row_alt, w.row_alt);
        assert_ne!(t.row_hover, w.row_hover);
        assert_ne!(t.row_current, w.row_current);
        assert_tints_visible(&t);
    }

    #[test]
    fn row_tints_stay_translucent_when_text_is_the_background() {
        let text = "background = \"#000000\"\nforeground = \"#000000\"\naccent = \"#000000\"\n";
        let t = Theme::from_omarchy(text, "blank").unwrap();
        for tint in [t.row_alt, t.row_hover, t.row_current] {
            assert!(tint.a() <= 128, "{tint:?}");
        }
    }

    #[test]
    fn row_fill_takes_the_first_state_that_applies() {
        let t = Theme::winamp();
        let (sel, hov, cur, alt) = (
            Some(t.selection),
            Some(t.row_hover),
            Some(t.row_current),
            Some(t.row_alt),
        );
        // selected, hovered, current, odd
        let table = [
            (false, false, false, false, None),
            (false, false, false, true, alt),
            (false, false, true, false, cur),
            (false, false, true, true, cur),
            (false, true, false, false, hov),
            (false, true, false, true, hov),
            (false, true, true, false, hov),
            (false, true, true, true, hov),
            (true, false, false, false, sel),
            (true, false, false, true, sel),
            (true, false, true, false, sel),
            (true, false, true, true, sel),
            (true, true, false, false, sel),
            (true, true, false, true, sel),
            (true, true, true, false, sel),
            (true, true, true, true, sel),
        ];
        for (selected, hovered, current, odd, fill) in table {
            let s = RowState {
                selected,
                hovered,
                current,
                odd,
            };
            assert_eq!(t.row_fill(s), fill, "{s:?}");
        }
    }

    /// Contrast of `c`, blended over each ground that sliders and switches lie on.
    fn on_control_grounds(t: &Theme, c: Color32) -> [f32; 4] {
        [t.bg, t.bg_dark, t.panel, t.bg_darker].map(|g| contrast(g.blend(c), g))
    }

    fn assert_stands_out(t: &Theme) {
        let ratios = on_control_grounds(t, t.control);
        assert!(
            ratios.iter().all(|&r| r >= Theme::MARK_CONTRAST),
            "{}: {:?} has {ratios:.2?}",
            t.name,
            t.control
        );
    }

    #[test]
    fn control_stands_out_on_every_ground() {
        let expected = [
            (hex(0x3b4b6b), hex(0x6c7890)),
            (hex(0x53685b), hex(0x73847a)),
            (hex(0xcecacd), hex(0x747273)),
        ];
        for (t, (frame, control)) in Theme::test_palettes().iter().zip(expected) {
            assert_stands_out(t);
            assert_eq!(t.control, control, "{}", t.name);
            assert_eq!(t.frame, frame, "{}", t.name);
        }

        let muted = |m: &str| {
            let text = OSAKA.replace("#53685B", m);
            Theme::from_omarchy(&text, m).unwrap()
        };
        let passing = muted("#8e8e93");
        assert_eq!(passing.control, passing.frame);
        assert_stands_out(&muted("#8e8e93f0"));
    }

    #[test]
    fn control_copes_with_a_mixed_palette() {
        let white = Theme::from_omarchy("background = \"#ffffff\"\n", "white").unwrap();
        assert_stands_out(&white);

        let text = "background = \"#ffffff\"\ndark_background = \"#000000\"\n\
                    darker_background = \"#808080\"\n";
        let t = Theme::from_omarchy(text, "mixed").unwrap();
        let worst = |c| {
            on_control_grounds(&t, c)
                .into_iter()
                .fold(f32::INFINITY, f32::min)
        };
        assert!(worst(t.control) >= worst(t.frame), "{:?}", t.control);
    }

    #[test]
    fn text_on_the_accent_is_readable() {
        // An accent with a low alpha is read as blended over `bg`.
        let text = ROSE_PINE.replace("#56949f", "#56949f40");
        let faint = Theme::from_omarchy(&text, "faint accent").unwrap();
        assert!(faint.accent.a() < 255);
        for t in Theme::test_palettes().into_iter().chain([faint]) {
            let color = t.visuals().widgets.active.fg_stroke.color;
            let ratio = contrast(color, t.bg.blend(t.accent));
            assert!(
                ratio >= Theme::TEXT_CONTRAST,
                "{}: {color:?} is {ratio}",
                t.name
            );
            if t.dark {
                assert_eq!(color, t.bg_darker, "{}", t.name);
            }
        }
    }

    #[test]
    fn readable_moves_only_a_weak_colour() {
        let (white, black) = (Color32::WHITE, Color32::BLACK);
        assert!((contrast(black, white) - 21.0).abs() < 0.1);
        assert_eq!(Theme::readable(black, white, Theme::TEXT_CONTRAST), black);

        // A mid-grey ground, and a dark one as a light theme's selection may be.
        for ground in [hex(0x767676), hex(0x26233a)] {
            let c = Theme::readable(ground, ground, Theme::TEXT_CONTRAST);
            assert!(contrast(c, ground) >= Theme::TEXT_CONTRAST, "{ground:?}");
        }

        let t = Theme::winamp();
        assert!(contrast(t.muted, t.selection) < Theme::MARK_CONTRAST);
        let fixed = Theme::readable(t.muted, t.selection, Theme::MARK_CONTRAST);
        assert!(contrast(fixed, t.selection) >= Theme::MARK_CONTRAST);
    }
}
