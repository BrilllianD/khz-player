//! Custom-painted Winamp-style widgets.

use egui::text::{LayoutJob, TextWrapping};
use egui::{
    Align2, AsId, Color32, CornerRadius, FontId, IntoAtoms, Painter, Pos2, Rect, Response, Sense,
    Stroke, StrokeKind, Ui, Vec2, pos2, vec2,
};

use crate::audio::spectrum::BARS;
use crate::theme::{RowState, Theme};

/// A dialog title in the theme's bright text colour. `RichText::strong` takes the stroke of a
/// pressed widget, which this app's themes make as dark as the dialog.
pub fn title(ui: &mut Ui, text: impl Into<String>) -> Response {
    let bright = ui.visuals().widgets.open.fg_stroke.color;
    ui.label(egui::RichText::new(text).color(bright))
}

/// A selectable label with the same size at rest, hovered and pressed. Use it instead of
/// `Ui::selectable_label`.
pub fn steady_selectable<'a>(ui: &mut Ui, selected: bool, text: impl IntoAtoms<'a>) -> Response {
    steady_selectable_min(ui, selected, text, Vec2::ZERO)
}

/// `steady_selectable` with a minimum size. egui takes the border stroke width off the button's
/// inner margin and gives it back only when the frame is drawn, which an unselected selectable
/// does not do at rest. So the resting stroke, never visible there, is removed while such a
/// button is added.
pub fn steady_selectable_min<'a>(
    ui: &mut Ui,
    selected: bool,
    text: impl IntoAtoms<'a>,
    min_size: Vec2,
) -> Response {
    let rest = ui.visuals().widgets.inactive.bg_stroke;
    if !selected {
        ui.visuals_mut().widgets.inactive.bg_stroke = Stroke::NONE;
    }
    let r = ui.add(
        egui::Button::new(text)
            .selected(selected)
            .frame_when_inactive(selected)
            .frame(true)
            .min_size(min_size),
    );
    if !selected {
        ui.visuals_mut().widgets.inactive.bg_stroke = rest;
    }
    r
}

/// Marks the control with the keyboard: a ring inside `rect`, readable on each of `grounds`.
pub fn focus_ring(p: &egui::Painter, rect: Rect, grounds: &[Color32], theme: &Theme) {
    let color = Theme::readable_on(theme.accent, grounds, Theme::MARK_CONTRAST);
    p.rect_stroke(
        rect,
        CornerRadius::ZERO,
        Stroke::new(2.0, color),
        StrokeKind::Inside,
    );
}

/// `Ui::selectable_value` built on `steady_selectable`.
pub fn steady_value<'a, V: PartialEq>(
    ui: &mut Ui,
    current: &mut V,
    value: V,
    text: impl IntoAtoms<'a>,
) -> Response {
    let mut r = steady_selectable(ui, *current == value, text);
    if r.clicked() && *current != value {
        *current = value;
        r.mark_changed();
    }
    r
}

/// A slider with a visible rail and knob; use it instead of adding an `egui::Slider`. egui paints
/// the rail and the resting knob in the resting fill of widgets, which checkboxes need for
/// themselves, so the fill is changed only while the slider is added. The resting knob, the one
/// outlined rect then painted in it (the rail has no outline), is repainted in the text colour.
/// A disabled slider's colours are faded, so it stays as egui paints it.
pub fn slider(ui: &mut Ui, theme: &Theme, enabled: bool, slider: egui::Slider<'_>) -> Response {
    let rest = ui.visuals().widgets.inactive.bg_fill;
    ui.visuals_mut().widgets.inactive.bg_fill = theme.control;
    let layer = ui.layer_id();
    let next = |g: &mut egui::layers::GraphicLayers| g.entry(layer).next_idx().0;
    let from = ui.ctx().graphics_mut(next);
    let r = ui.add_enabled(enabled, slider.update_while_editing(false));
    ui.ctx().graphics_mut(|g| {
        let to = next(g);
        for i in from..to {
            g.entry(layer)
                .mutate_shape(egui::layers::ShapeIdx(i), |c| match &mut c.shape {
                    egui::Shape::Rect(knob)
                        if knob.fill == theme.control && !knob.stroke.is_empty() =>
                    {
                        knob.fill = theme.text;
                    }
                    _ => {}
                });
        }
    });
    ui.visuals_mut().widgets.inactive.bg_fill = rest;
    if r.has_focus() && !ui.ctx().text_edit_focused() {
        let grounds = [theme.bg, theme.bg_dark, theme.panel, theme.bg_darker];
        focus_ring(ui.painter(), r.rect, &grounds, theme);
    }
    r
}

/// Shows `area` with a thin bar that is visible without the mouse and takes its own room.
/// Only the bar is styled: the content keeps the style `ui` had.
pub(super) fn scroll_body<R>(
    ui: &mut Ui,
    theme: &Theme,
    area: egui::ScrollArea,
    add: impl FnOnce(&mut Ui) -> R,
) -> egui::scroll_area::ScrollAreaOutput<R> {
    with_bar(ui, theme, |ui, content| {
        area.show(ui, |ui| {
            ui.set_style(content);
            add(ui)
        })
    })
}

/// `scroll_body` for `rows` rows of `height` points, of which only the visible ones are added.
pub(super) fn scroll_rows<R>(
    ui: &mut Ui,
    theme: &Theme,
    area: egui::ScrollArea,
    height: f32,
    rows: usize,
    add: impl FnOnce(&mut Ui, std::ops::Range<usize>) -> R,
) -> egui::scroll_area::ScrollAreaOutput<R> {
    with_bar(ui, theme, |ui, content| {
        area.show_rows(ui, height, rows, |ui, range| {
            ui.set_style(content);
            add(ui, range)
        })
    })
}

/// Runs `show` with the style of a visible scroll bar, and gives it the style `ui` had.
fn with_bar<T>(
    ui: &mut Ui,
    theme: &Theme,
    show: impl FnOnce(&mut Ui, std::sync::Arc<egui::Style>) -> T,
) -> T {
    let kept = ui.style().clone();
    ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
    let widgets = &mut ui.visuals_mut().widgets;
    // The handle takes these fills.
    for state in [
        &mut widgets.inactive,
        &mut widgets.hovered,
        &mut widgets.active,
    ] {
        state.bg_fill = theme.control;
    }
    let out = show(ui, kept.clone());
    ui.set_style(kept);
    out
}

/// "1 track", "2 tracks".
pub(super) fn tracks(n: usize) -> String {
    format!("{n} {}", if n == 1 { "track" } else { "tracks" })
}

/// Scrolls an area shown by `scroll_body` in `width` points so that the line starting `y` points
/// below the top of its content is the first in view, as far as the content allows. True once it
/// is there and the layout is final: not in a measuring pass, and with the bar at full width.
/// Until then lines can wrap anew, so call it again in the next frame.
pub(super) fn scroll_to_line<R>(
    ui: &Ui,
    out: egui::scroll_area::ScrollAreaOutput<R>,
    y: f32,
    width: f32,
) -> bool {
    let view = out.inner_rect.size();
    // The same comparison as egui's own for showing the bar.
    let bar = if out.content_size.y > view.y.ceil() {
        egui::style::ScrollStyle::solid().allocated_width()
    } else {
        0.0
    };
    let end = (out.content_size.y - view.y).max(0.0);
    let offset = (y - ui.spacing().item_spacing.y).clamp(0.0, end);
    let there = (out.state.offset.y - offset).abs() < 0.5;
    if !there {
        let mut state = out.state;
        state.offset.y = offset;
        state.store(ui.ctx(), out.id);
        ui.ctx().request_repaint();
    }
    there && !ui.is_sizing_pass() && (width - view.x - bar).abs() < 0.5
}

/// Paints the one fill of a list row, if its state has one, over the list background `base`,
/// and returns the opaque ground the row's text then lies on, for `Theme::readable`.
pub fn row_ground(
    p: &egui::Painter,
    rect: Rect,
    base: Color32,
    theme: &Theme,
    state: RowState,
) -> Color32 {
    match theme.row_fill(state) {
        Some(fill) => {
            p.rect_filled(rect, CornerRadius::ZERO, fill);
            base.blend(fill)
        }
        None => base,
    }
}

/// Inset "LCD" background.
pub fn lcd(ui: &Ui, rect: Rect, theme: &Theme) {
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::ZERO, theme.bg_darker);
    p.rect_stroke(
        rect,
        CornerRadius::ZERO,
        Stroke::new(1.0, theme.frame),
        StrokeKind::Inside,
    );
}

/// Segment mask for a seven-segment cell: a=bit 0 (top), b, c, d (bottom), e, f, g=bit 6 (middle).
fn segments(c: char) -> u8 {
    match c {
        '0' => 0x3F,
        '1' => 0x06,
        '2' => 0x5B,
        '3' => 0x4F,
        '4' => 0x66,
        '5' => 0x6D,
        '6' => 0x7D,
        '7' => 0x07,
        '8' => 0x7F,
        '9' => 0x6F,
        '-' => 0x40,
        _ => 0,
    }
}

/// Cell rects for `text`, left to right, right-aligned 10 px from the rect's right edge.
/// Unsupported characters become blank digit cells.
fn lcd_cells(text: &str, rect: Rect) -> Vec<(char, Rect)> {
    let chars: Vec<char> = text
        .chars()
        .map(|c| {
            if c.is_ascii_digit() || c == ':' || c == '-' {
                c
            } else {
                ' '
            }
        })
        .collect();
    let widths = |h: f32| -> Vec<f32> {
        chars
            .iter()
            .map(|&c| if c == ':' { 0.25 * h } else { 0.55 * h })
            .collect()
    };
    let total = |h: f32| -> f32 {
        let n = chars.len();
        widths(h).iter().sum::<f32>() + 0.15 * h * n.saturating_sub(1) as f32
    };
    let mut h = rect.height() * 0.6;
    let avail = rect.width() - 36.0 - 10.0; // room left of the play glyph, minus the right margin
    let t = total(h);
    if t > avail && t > 0.0 {
        h *= avail / t;
    }
    let ws = widths(h);
    let gap = 0.15 * h;
    let top = rect.center().y - h / 2.0;
    let mut right = rect.right() - 10.0;
    let mut out = Vec::with_capacity(chars.len());
    for (&c, &w) in chars.iter().zip(&ws).rev() {
        out.push((c, Rect::from_min_size(pos2(right - w, top), vec2(w, h))));
        right -= w + gap;
    }
    out.reverse();
    out
}

/// Union of the digit cell rects of `text` in `rect`; `Rect::NOTHING` when there are none.
#[cfg(test)]
pub(crate) fn lcd_digits_rect(text: &str, rect: Rect) -> Rect {
    lcd_cells(text, rect)
        .into_iter()
        .fold(Rect::NOTHING, |u, (_, c)| u.union(c))
}

/// Large seven-segment time readout; unlit segments stay faintly visible.
pub fn digits(ui: &mut Ui, rect: Rect, text: &str, theme: &Theme) -> Response {
    let resp = ui.allocate_rect(rect, Sense::click());
    lcd(ui, rect, theme);
    let p = ui.painter();
    let lit = theme.digits;
    let dim = theme.digits.gamma_multiply(0.12);
    for (c, cell) in lcd_cells(text, rect) {
        // Same thickness for every cell: 0.16 of a digit cell's width (0.55 of its height).
        let t = 0.16 * 0.55 * cell.height();
        if c == ':' {
            for f in [1.0 / 3.0, 2.0 / 3.0] {
                let ctr = pos2(cell.center().x, cell.top() + cell.height() * f);
                p.rect_filled(
                    Rect::from_center_size(ctr, vec2(t, t)),
                    CornerRadius::ZERO,
                    lit,
                );
            }
            continue;
        }
        let (l, r, tp, b) = (cell.left(), cell.right(), cell.top(), cell.bottom());
        let mid = cell.center().y;
        let half = cell.height() / 2.0 - t;
        let hbar = |y: f32| Rect::from_min_size(pos2(l + t, y), vec2(cell.width() - 2.0 * t, t));
        let vbar = |x: f32, y: f32| Rect::from_min_size(pos2(x, y), vec2(t, half));
        let segs = [
            hbar(tp),
            vbar(r - t, tp + t * 0.5),
            vbar(r - t, mid + t * 0.5),
            hbar(b - t),
            vbar(l, mid + t * 0.5),
            vbar(l, tp + t * 0.5),
            hbar(mid - t / 2.0),
        ];
        let mask = segments(c);
        for (i, s) in segs.iter().enumerate() {
            let col = if mask & (1 << i) != 0 { lit } else { dim };
            p.rect_filled(s.shrink(0.5), CornerRadius::ZERO, col);
        }
    }
    if resp.has_focus() {
        focus_ring(p, rect, &[theme.bg_darker], theme);
    }
    resp
}

/// `text` with each control character (a line break, a tab) replaced by a space, so a title
/// with a line break still scrolls on one line.
pub(super) fn one_line(text: &str) -> std::borrow::Cow<'_, str> {
    if text.chars().any(char::is_control) {
        text.chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect::<String>()
            .into()
    } else {
        text.into()
    }
}

/// Paints `text` on one line from `left_center`, at most `width` wide, ending in "…" when it is
/// cut; true when it was cut. Without room for one character nothing is painted.
pub(super) fn elided(
    p: &Painter,
    left_center: Pos2,
    width: f32,
    text: &str,
    font: FontId,
    color: Color32,
) -> bool {
    // egui paints its "…" also where there is no room for it.
    if width < p.fonts_mut(|f| f.glyph_width(&font, '…')) {
        return !text.is_empty();
    }
    let mut job = LayoutJob::simple_singleline(one_line(text).into_owned(), font, color);
    job.wrap = TextWrapping::truncate_at_width(width);
    let galley = p.layout_job(job);
    let cut = galley.elided;
    let at = pos2(left_center.x, left_center.y - galley.size().y / 2.0);
    p.galley(at, galley, color);
    cut
}

/// Whether the row `key` under the pointer may show its tooltip now: only a row the pointer
/// reached by moving, or by turning the wheel, not one that came under it while it rested.
pub(super) fn row_tip(resp: &Response, key: impl AsId) -> bool {
    if !resp.hovered() {
        return false;
    }
    let slot = egui::Id::new("row-tip");
    let (down, moved) = resp.ctx.input(|i| {
        let moved = i.pointer.time_since_last_movement() < TIP_REACH
            || i.time_since_last_scroll() < TIP_REACH;
        (i.pointer.any_down(), moved)
    });
    let key = egui::Id::new(key);
    resp.ctx.data_mut(|d| {
        if down {
            d.remove::<egui::Id>(slot);
            return false;
        }
        if moved {
            d.insert_temp(slot, key);
        }
        let reached = d.get_temp::<egui::Id>(slot) == Some(key);
        // Another row came under the resting pointer: the reached one is forgotten, so it
        // shows nothing when it comes back.
        if !reached {
            d.remove::<egui::Id>(slot);
        }
        reached
    })
}

/// Seconds after a movement or a wheel turn in which the row under the pointer counts as reached.
const TIP_REACH: f32 = 0.2;

/// Scrolling title. Scrolls only when the text does not fit.
pub fn marquee(ui: &mut Ui, rect: Rect, text: &str, elapsed: f32, theme: &Theme) {
    let text = one_line(text);
    lcd(ui, rect, theme);
    let font = FontId::monospace(13.0);
    let painter = ui.painter().with_clip_rect(rect.shrink(2.0));
    let galley = painter.layout_no_wrap(text.to_string(), font.clone(), theme.text);
    let w = galley.size().x;
    let avail = rect.width() - 12.0;
    let y = rect.center().y - galley.size().y / 2.0;
    if w <= avail {
        painter.galley(pos2(rect.left() + 6.0, y), galley, theme.text);
        return;
    }
    let sep = "  ***  ";
    let gap = painter
        .layout_no_wrap(sep.to_string(), font.clone(), theme.text)
        .size()
        .x;
    let cycle = w + gap;
    // Hold still for a moment before scrolling starts.
    let t = (elapsed - 1.5).max(0.0);
    let off = (t * 40.0) % cycle;
    let full = format!("{text}{sep}{text}{sep}");
    let g = painter.layout_no_wrap(full, font, theme.text);
    painter.galley(pos2(rect.left() + 6.0 - off, y), g, theme.text);
}

/// Step and gap of the horizontal stripes of a spectrum bar, in points: about 3 and 1, each a
/// whole number of pixels, so the stripes stay even at any scale.
fn stripes(ppp: f32) -> (f32, f32) {
    (
        (3.0 * ppp).round().max(2.0) / ppp,
        ppp.round().max(1.0) / ppp,
    )
}

pub fn spectrum(ui: &mut Ui, rect: Rect, bars: &[f32; BARS], peaks: &[f32; BARS], theme: &Theme) {
    lcd(ui, rect, theme);
    let p = ui.painter().with_clip_rect(rect.shrink(1.0));
    let inner = rect.shrink2(vec2(4.0, 3.0));
    let gap = 2.0;
    let bw = (inner.width() - gap * (BARS as f32 - 1.0)) / BARS as f32;
    // Segmented bars: draw in horizontal slices for the gradient look.
    let (seg, seg_gap) = stripes(ui.ctx().pixels_per_point());
    let n_seg = (inner.height() / seg).floor().max(1.0) as usize;
    for k in 0..BARS {
        let x = inner.left() + k as f32 * (bw + gap);
        let lit = (bars[k].clamp(0.0, 1.0) * n_seg as f32).round() as usize;
        for s in 0..lit {
            let t = s as f32 / n_seg as f32;
            let y1 = inner.bottom() - s as f32 * seg;
            let r = Rect::from_min_max(pos2(x, y1 - seg + seg_gap), pos2(x + bw, y1));
            p.rect_filled(
                r,
                CornerRadius::ZERO,
                theme.spectrum_lo.lerp_to_gamma(theme.spectrum_hi, t),
            );
        }
        if peaks[k] > 0.01 {
            let y = inner.bottom() - peaks[k].clamp(0.0, 1.0) * inner.height();
            p.line_segment([pos2(x, y), pos2(x + bw, y)], Stroke::new(2.0, theme.peak));
        }
    }
}

/// Oscilloscope line of mono samples (-1..1) inside an LCD.
pub fn scope(ui: &mut Ui, rect: Rect, samples: &[f32], theme: &Theme) {
    lcd(ui, rect, theme);
    let p = ui.painter().with_clip_rect(rect.shrink(1.0));
    let inner = rect.shrink2(vec2(4.0, 3.0));
    let c = inner.center().y;
    p.line_segment(
        [pos2(inner.left(), c), pos2(inner.right(), c)],
        Stroke::new(1.0, theme.spectrum_lo.gamma_multiply(0.3)),
    );
    p.line(
        scope_points(inner, samples),
        Stroke::new(1.0, theme.spectrum_hi),
    );
}

fn scope_points(inner: Rect, samples: &[f32]) -> Vec<Pos2> {
    let c = inner.center().y;
    if samples.is_empty() {
        return vec![pos2(inner.left(), c), pos2(inner.right(), c)];
    }
    let w = inner.width().max(1.0) as usize;
    (0..=w)
        .map(|x| {
            let s = samples[x * (samples.len() - 1) / w];
            let px = inner.left() + inner.width() * x as f32 / w as f32;
            pos2(px, c - s.clamp(-1.0, 1.0) * inner.height() / 2.0)
        })
        .collect()
}

fn led_font() -> FontId {
    FontId::monospace(11.0)
}

/// The width `led_toggle` takes with `label`.
pub fn led_toggle_width(ui: &Ui, label: &str) -> f32 {
    let g = ui
        .painter()
        .layout_no_wrap(label.to_string(), led_font(), egui::Color32::PLACEHOLDER);
    g.size().x + 20.0
}

/// Small LED-style toggle button.
pub fn led_toggle(ui: &mut Ui, on: bool, label: &str, theme: &Theme) -> Response {
    let color = if on {
        theme.text_bright
    } else {
        theme.text_dim
    };
    let g = ui
        .painter()
        .layout_no_wrap(label.to_string(), led_font(), color);
    let size = vec2(led_toggle_width(ui, label), 18.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let p = ui.painter();
    let bg = if resp.hovered() {
        theme.panel
    } else {
        theme.bg_dark
    };
    p.rect_filled(rect, CornerRadius::ZERO, bg);
    p.rect_stroke(
        rect,
        CornerRadius::ZERO,
        Stroke::new(1.0, theme.control),
        StrokeKind::Inside,
    );
    let led = Rect::from_center_size(pos2(rect.left() + 8.0, rect.center().y), vec2(5.0, 5.0));
    p.rect_filled(
        led,
        CornerRadius::ZERO,
        if on {
            theme.accent
        } else {
            theme.muted.gamma_multiply(0.5)
        },
    );
    p.galley(
        pos2(rect.left() + 14.0, rect.center().y - g.size().y / 2.0),
        g,
        color,
    );
    if resp.has_focus() {
        focus_ring(p, rect, &[bg], theme);
    }
    resp
}

/// Flat transport button with an icon glyph.
pub fn button(ui: &mut Ui, size: Vec2, glyph: &str, active: bool, theme: &Theme) -> Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    paint_button(
        ui,
        rect,
        &resp,
        glyph,
        FontId::proportional(14.0),
        active,
        theme,
    );
    resp
}

/// A `button` at a fixed rect with its own id and glyph font (title-bar buttons).
pub fn button_at(
    ui: &mut Ui,
    rect: Rect,
    id: egui::Id,
    glyph: &str,
    font: FontId,
    theme: &Theme,
) -> Response {
    let resp = ui.interact(rect, id, Sense::click());
    paint_button(ui, rect, &resp, glyph, font, false, theme);
    resp
}

fn paint_button(
    ui: &Ui,
    rect: Rect,
    resp: &Response,
    glyph: &str,
    font: FontId,
    active: bool,
    theme: &Theme,
) {
    let p = ui.painter();
    let (bg, fg) = if resp.is_pointer_button_down_on() {
        (theme.accent, ui.visuals().widgets.active.fg_stroke.color)
    } else if resp.hovered() {
        (theme.selection, theme.selection_text)
    } else if active {
        let lit = Theme::readable(theme.accent, theme.panel, Theme::MARK_CONTRAST);
        (theme.panel, lit)
    } else {
        (theme.bg_dark, theme.text)
    };
    p.rect_filled(rect, CornerRadius::ZERO, bg);
    p.rect_stroke(
        rect,
        CornerRadius::ZERO,
        Stroke::new(1.0, theme.frame),
        StrokeKind::Inside,
    );
    p.text(rect.center(), Align2::CENTER_CENTER, glyph, font, fg);
    if resp.has_focus() {
        focus_ring(p, rect, &[bg], theme);
    }
}

/// The place of `x` on a `bar` drawn in `rect`: 0 at its left end, 1 at its right.
pub fn bar_frac(rect: Rect, x: f32) -> f32 {
    ((x - rect.left()) / rect.width()).clamp(0.0, 1.0)
}

/// Horizontal bar slider (seek / volume / balance). Returns the new fraction while
/// dragging or on click, plus the response.
pub fn bar(
    ui: &mut Ui,
    rect: Rect,
    frac: f32,
    centered: bool,
    theme: &Theme,
) -> (Response, Option<f32>) {
    let resp = ui.allocate_rect(rect, Sense::click_and_drag());
    let p = ui.painter();
    let track = Rect::from_center_size(
        rect.center(),
        vec2(rect.width(), 6.0_f32.min(rect.height())),
    );
    p.rect_filled(track, CornerRadius::ZERO, theme.bg_darker);
    p.rect_stroke(
        track,
        CornerRadius::ZERO,
        Stroke::new(1.0, theme.control),
        StrokeKind::Inside,
    );
    let f = frac.clamp(0.0, 1.0);
    let x = track.left() + f * track.width();
    let fill = if centered {
        let c = track.center().x;
        Rect::from_min_max(
            pos2(c.min(x), track.top() + 1.0),
            pos2(c.max(x), track.bottom() - 1.0),
        )
    } else {
        Rect::from_min_max(
            track.left_top() + vec2(1.0, 1.0),
            pos2(x, track.bottom() - 1.0),
        )
    };
    p.rect_filled(fill, CornerRadius::ZERO, theme.accent.gamma_multiply(0.7));
    let knob = Rect::from_center_size(pos2(x, rect.center().y), vec2(8.0, rect.height().min(14.0)));
    let kc = if resp.hovered() || resp.dragged() {
        theme.text_bright
    } else {
        theme.text
    };
    p.rect_filled(knob, CornerRadius::ZERO, kc);
    p.rect_stroke(
        knob,
        CornerRadius::ZERO,
        Stroke::new(1.0, theme.bg_darker),
        StrokeKind::Inside,
    );
    if resp.has_focus() {
        let grounds = [theme.bg, theme.bg_dark, theme.panel, theme.bg_darker];
        focus_ring(p, rect, &grounds, theme);
    }

    let new = if resp.dragged() || resp.clicked() || resp.drag_started() {
        resp.interact_pointer_pos()
            .map(|pos: Pos2| bar_frac(rect, pos.x))
    } else {
        None
    };
    (resp, new)
}

pub fn small_label(ui: &Ui, pos: Pos2, align: Align2, text: &str, color: Color32) -> Rect {
    ui.painter()
        .text(pos, align, text, FontId::monospace(11.0), color)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{UI_SCALE_MAX, UI_SCALE_MIN, UI_SCALE_STEP};

    /// One frame with an unselected and a selected button and a label in a row: their rects and
    /// the two buttons' responses.
    fn selectable_row(ctx: &egui::Context, events: Vec<egui::Event>) -> ([Rect; 3], [Response; 2]) {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 200.0))),
            events,
            ..Default::default()
        };
        let mut out = None;
        ctx.run_ui(input, |ui| {
            ui.horizontal(|ui| {
                let rest = ui.visuals().widgets.inactive.bg_stroke;
                let off = steady_selectable(ui, false, "Folders");
                let on = steady_selectable(ui, true, "Tracks");
                assert_eq!(ui.visuals().widgets.inactive.bg_stroke, rest);
                let after = ui.label("after");
                out = Some(([off.rect, on.rect, after.rect], [off, on]));
            });
        })
        .drop_without_applying_deltas();
        out.unwrap()
    }

    /// The shapes painted by the last of the frames that `add` is run in, one frame per entry
    /// of `frames`.
    fn painted_shapes(
        theme: &Theme,
        frames: Vec<Vec<egui::Event>>,
        mut add: impl FnMut(&mut Ui),
    ) -> Vec<egui::Shape> {
        let ctx = egui::Context::default();
        theme.apply(&ctx);
        let mut shapes = Vec::new();
        for events in frames {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 200.0))),
                events,
                ..Default::default()
            };
            let out = ctx.run_ui(input, &mut add);
            shapes = out.shapes.iter().map(|c| c.shape.clone()).collect();
            out.drop_without_applying_deltas();
        }
        shapes
    }

    /// The rects of `painted_shapes`.
    fn painted_rects(
        theme: &Theme,
        frames: Vec<Vec<egui::Event>>,
        add: impl FnMut(&mut Ui),
    ) -> Vec<egui::epaint::RectShape> {
        painted_shapes(theme, frames, add)
            .into_iter()
            .filter_map(|s| match s {
                egui::Shape::Rect(r) => Some(r),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn scroll_body_styles_only_the_bar() {
        for theme in Theme::test_palettes() {
            painted_shapes(&theme, vec![Vec::new()], |ui| {
                let before = ui.style().clone();
                let area = egui::ScrollArea::vertical().max_height(40.0);
                let out = scroll_body(ui, &theme, area, |ui| ui.style().clone());
                assert_eq!(out.inner, before, "{}: inside", theme.name);
                assert_eq!(*ui.style(), before, "{}: after", theme.name);
            });
        }
    }

    #[test]
    fn slider_paints_its_rail_only() {
        for theme in Theme::test_palettes() {
            // The knob of the value 0.5 is in the middle of a slider without a value field.
            let mut middle = Pos2::ZERO;
            painted_shapes(&theme, vec![Vec::new()], |ui| {
                let mut value = 0.5_f32;
                let s = egui::Slider::new(&mut value, 0.0..=1.0).show_value(false);
                middle = slider(ui, &theme, true, s).rect.center();
            });
            let moved = vec![egui::Event::PointerMoved(middle)];
            let press = vec![egui::Event::PointerButton {
                pos: middle,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            }];
            let states = [
                ("rest", vec![Vec::new()], theme.text),
                (
                    "hovered",
                    vec![Vec::new(), moved.clone(), Vec::new()],
                    theme.selection,
                ),
                (
                    "pressed",
                    vec![Vec::new(), moved, press, Vec::new()],
                    theme.accent,
                ),
            ];
            for (state, frames, knob) in states {
                let at = format!("{}, {state}", theme.name);
                let mut check = Rect::NOTHING;
                let mut pointer = (false, false);
                let shapes = painted_shapes(&theme, frames, |ui| {
                    let before = ui.visuals().clone();
                    let mut value = 0.5_f32;
                    let s = egui::Slider::new(&mut value, 0.0..=1.0).show_value(false);
                    let r = slider(ui, &theme, true, s);
                    pointer = (r.hovered(), r.is_pointer_button_down_on());
                    assert_eq!(*ui.visuals(), before, "{at}");
                    check = ui.checkbox(&mut true, "").rect;
                });
                assert_eq!(pointer, (state != "rest", state == "pressed"), "{at}");
                let rects = shapes.iter().filter_map(|s| match s {
                    egui::Shape::Rect(r) => Some(r),
                    _ => None,
                });
                // The knob is the slider's outlined rect.
                let knobs: Vec<_> = rects
                    .clone()
                    .filter(|r| !r.stroke.is_empty() && !check.contains_rect(r.rect))
                    .map(|r| r.fill)
                    .collect();
                assert_eq!(knobs, [knob], "{at}");
                let rail: Vec<_> = rects
                    .clone()
                    .filter(|r| r.rect.height() == 4.0)
                    .map(|r| r.fill)
                    .collect();
                assert_eq!(rail, [theme.control], "{at}");
                let boxes: Vec<_> = rects
                    .filter(|r| check.contains_rect(r.rect) && r.fill != Color32::TRANSPARENT)
                    .map(|r| r.fill)
                    .collect();
                // The pointer is on the slider, so the checkbox rests in every state.
                assert_eq!(boxes, [theme.panel], "{at}");
            }
        }
    }

    #[test]
    fn slider_ring_leaves_the_value_being_edited() {
        for theme in Theme::test_palettes() {
            let ctx = egui::Context::default();
            theme.apply(&ctx);
            let run = |events: Vec<egui::Event>| {
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 200.0))),
                    events,
                    ..Default::default()
                };
                let mut rect = Rect::NOTHING;
                let out = ctx.run_ui(input, |ui| {
                    let mut value = 0.5_f32;
                    let s = egui::Slider::new(&mut value, 0.0..=1.0).show_value(true);
                    rect = slider(ui, &theme, true, s).rect;
                });
                let ring = out
                    .shapes
                    .iter()
                    .any(|c| matches!(&c.shape, egui::Shape::Rect(r) if r.stroke.width == 2.0));
                out.drop_without_applying_deltas();
                (ring, rect)
            };
            let tab = vec![egui::Event::Key {
                key: egui::Key::Tab,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }];
            run(Vec::new());
            run(tab);
            let (rail_ring, rect) = run(Vec::new());
            assert!(rail_ring, "{}: no ring with the rail focused", theme.name);
            assert!(
                !ctx.text_edit_focused(),
                "{}: rail focus is not a text edit",
                theme.name
            );
            let at = pos2(rect.right() - 10.0, rect.center().y);
            let press = |pressed| {
                vec![egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                }]
            };
            run(vec![egui::Event::PointerMoved(at)]);
            run(press(true));
            run(press(false));
            let (editing_ring, _) = run(Vec::new());
            assert!(
                ctx.text_edit_focused(),
                "{}: value field has no focus",
                theme.name
            );
            assert!(
                !editing_ring,
                "{}: ring around the slider while its number is edited",
                theme.name
            );
        }
    }

    /// Stroke colours of the rects painted in `rect`'s exact place.
    fn outlines(rects: &[egui::epaint::RectShape], rect: Rect) -> Vec<Color32> {
        rects
            .iter()
            .filter(|r| r.rect == rect && !r.stroke.is_empty())
            .map(|r| r.stroke.color)
            .collect()
    }

    #[test]
    fn switch_outline_uses_the_control_colour() {
        for theme in Theme::test_palettes() {
            for (on, hover) in [(false, false), (false, true), (true, false), (true, true)] {
                let mut rect = Rect::NOTHING;
                let mut hovered = false;
                let pointer = vec![egui::Event::PointerMoved(pos2(20.0, 15.0))];
                let frames = if hover {
                    vec![Vec::new(), pointer, Vec::new()]
                } else {
                    vec![Vec::new()]
                };
                let rects = painted_rects(&theme, frames, |ui| {
                    let r = led_toggle(ui, on, "SHUF", &theme);
                    rect = r.rect;
                    hovered = r.hovered();
                });
                let at = format!("{} on={on} hover={hover}", theme.name);
                assert_eq!(hovered, hover, "{at}");
                assert_eq!(outlines(&rects, rect), [theme.control], "{at}");
            }
        }
    }

    #[test]
    fn track_outline_uses_the_control_colour() {
        let place = Rect::from_min_size(pos2(20.0, 20.0), vec2(100.0, 12.0));
        let track = Rect::from_center_size(place.center(), vec2(place.width(), 6.0));
        for theme in Theme::test_palettes() {
            for centred in [false, true] {
                let rects = painted_rects(&theme, vec![Vec::new()], |ui| {
                    bar(ui, place, 0.3, centred, &theme);
                });
                let at = format!("{} centred={centred}", theme.name);
                assert_eq!(outlines(&rects, track), [theme.control], "{at}");
            }
        }
    }

    /// The contrast of the 2-point focus ring in `shapes` to the fill painted under it.
    #[track_caller]
    fn ring_contrast(theme: &Theme, shapes: &[egui::Shape], what: &str) {
        let at = shapes
            .iter()
            .position(|s| matches!(s, egui::Shape::Rect(r) if r.stroke.width == 2.0))
            .unwrap_or_else(|| panic!("{what}: no 2-point ring"));
        let egui::Shape::Rect(ring) = &shapes[at] else {
            unreachable!()
        };
        let ground = shapes[..at]
            .iter()
            .filter_map(|s| match s {
                egui::Shape::Rect(r)
                    if r.fill != Color32::TRANSPARENT && r.rect.contains(ring.rect.center()) =>
                {
                    Some(r.fill)
                }
                _ => None,
            })
            .fold(theme.bg, |under, fill| under.blend(fill));
        let ratio = crate::theme::contrast(ring.stroke.color, ground);
        assert!(
            ratio >= Theme::MARK_CONTRAST,
            "{what}: ring {:?} on {ground:?} is {ratio}",
            ring.stroke.color
        );
    }

    #[test]
    fn focus_differs_from_every_other_look() {
        use egui::Event;
        let key = |key| {
            vec![Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Default::default(),
            }]
        };
        let tab = key(egui::Key::Tab);
        let esc = key(egui::Key::Escape);
        let move_to = |p| vec![Event::PointerMoved(p)];
        let press = |p, pressed| {
            vec![Event::PointerButton {
                pos: p,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }]
        };
        for theme in Theme::test_palettes() {
            for kind in ["button", "toggle"] {
                let pointer = if kind == "button" {
                    pos2(17.0, 11.0)
                } else {
                    pos2(20.0, 9.0)
                };
                let look = |on: bool, frames: Vec<Vec<Event>>| {
                    painted_shapes(&theme, frames, |ui| {
                        if kind == "button" {
                            button(ui, vec2(34.0, 22.0), "▶", on, &theme);
                        } else {
                            led_toggle(ui, on, "SHUF", &theme);
                        }
                    })
                };
                let rest_off = look(false, vec![Vec::new()]);
                let rest_on = look(true, vec![Vec::new()]);
                let hover_off = look(false, vec![Vec::new(), move_to(pointer), Vec::new()]);
                let hover_on = look(true, vec![Vec::new(), move_to(pointer), Vec::new()]);
                let press_off = look(
                    false,
                    vec![
                        Vec::new(),
                        move_to(pointer),
                        press(pointer, true),
                        Vec::new(),
                    ],
                );
                let press_on = look(
                    true,
                    vec![
                        Vec::new(),
                        move_to(pointer),
                        press(pointer, true),
                        Vec::new(),
                    ],
                );
                let focus_off = look(false, vec![Vec::new(), tab.clone(), Vec::new()]);
                let focus_on = look(true, vec![Vec::new(), tab.clone(), Vec::new()]);
                let focus_hover_off = look(
                    false,
                    vec![Vec::new(), tab.clone(), move_to(pointer), Vec::new()],
                );
                let focus_hover_on = look(
                    true,
                    vec![Vec::new(), tab.clone(), move_to(pointer), Vec::new()],
                );
                let esc_off = look(
                    false,
                    vec![Vec::new(), tab.clone(), esc.clone(), Vec::new()],
                );
                let esc_on = look(true, vec![Vec::new(), tab.clone(), esc.clone(), Vec::new()]);
                let at = format!("{}, {kind}", theme.name);
                for (on, focus, rest, hover, pressed, focus_hover, escaped, other_on) in [
                    (
                        false,
                        &focus_off,
                        &rest_off,
                        &hover_off,
                        &press_off,
                        &focus_hover_off,
                        &esc_off,
                        &rest_on,
                    ),
                    (
                        true,
                        &focus_on,
                        &rest_on,
                        &hover_on,
                        &press_on,
                        &focus_hover_on,
                        &esc_on,
                        &rest_off,
                    ),
                ] {
                    assert_ne!(focus, rest, "{at}, on {on}: focused looks resting");
                    assert_ne!(focus, hover, "{at}, on {on}: focused looks hovered");
                    assert_ne!(focus, pressed, "{at}, on {on}: focused looks pressed");
                    assert_ne!(
                        focus, other_on,
                        "{at}, on {on}: focused looks like the other on/off look"
                    );
                    assert_ne!(
                        focus, focus_hover,
                        "{at}, on {on}: hovered and focused looks like focused"
                    );
                    assert_eq!(escaped, rest, "{at}, on {on}: Esc leaves the ring");
                    ring_contrast(&theme, focus, &format!("{at}, on {on}, at rest"));
                    ring_contrast(&theme, focus_hover, &format!("{at}, on {on}, hovered"));
                }
                assert_ne!(
                    focus_on, focus_off,
                    "{at}: on and off focused look the same"
                );
            }
        }
    }

    #[test]
    fn title_uses_the_bright_text_colour() {
        let theme = Theme::winamp();
        let ctx = egui::Context::default();
        theme.apply(&ctx);
        let out = ctx.run_ui(egui::RawInput::default(), |ui| {
            title(ui, "Settings");
        });
        let colour = out.shapes.iter().find_map(|c| match &c.shape {
            egui::Shape::Text(t) => Some(t.galley.job.sections[0].format.color),
            _ => None,
        });
        out.drop_without_applying_deltas();
        assert_eq!(colour, Some(theme.text_bright));
    }

    #[test]
    fn steady_selectable_keeps_its_size() {
        for tall in [false, true] {
            let ctx = egui::Context::default();
            Theme::winamp().apply(&ctx);
            if tall {
                ctx.all_styles_mut(|st| {
                    st.text_styles
                        .insert(egui::TextStyle::Button, FontId::proportional(18.0));
                    st.spacing.button_padding.y = 4.0;
                });
            }
            let settle = |events: Vec<egui::Event>| {
                selectable_row(&ctx, events);
                selectable_row(&ctx, vec![]);
                selectable_row(&ctx, vec![])
            };
            let (rest, _) = settle(vec![]);
            for i in 0..2 {
                let pos = rest[i].center();
                let (hover, r) = settle(vec![egui::Event::PointerMoved(pos)]);
                assert!(r[i].hovered(), "tall={tall} button {i}");
                assert_eq!(hover, rest, "tall={tall} button {i} hovered");
                let press = |pressed| egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                };
                let (down, r) = settle(vec![press(true)]);
                assert!(r[i].is_pointer_button_down_on(), "tall={tall} button {i}");
                assert_eq!(down, rest, "tall={tall} button {i} pressed");
                settle(vec![press(false), egui::Event::PointerGone]);
            }
        }
    }

    #[test]
    fn one_line_flattens_controls() {
        assert_eq!(one_line("a\nb\tc\r"), "a b c ");
        assert!(matches!(one_line("abc"), std::borrow::Cow::Borrowed("abc")));
    }

    #[test]
    fn scope_points_span_and_clamp() {
        let inner = Rect::from_min_size(pos2(10.0, 5.0), vec2(100.0, 40.0));
        let flat = scope_points(inner, &[]);
        assert_eq!(flat.len(), 2);
        assert!(flat.iter().all(|p| p.y == inner.center().y));
        let pts = scope_points(inner, &[2.0, -2.0]);
        assert_eq!(pts.first().unwrap().x, inner.left());
        assert_eq!(pts.last().unwrap().x, inner.right());
        assert!(
            pts.iter()
                .all(|p| (inner.top()..=inner.bottom()).contains(&p.y))
        );
    }

    #[test]
    fn segments_table() {
        assert_eq!(segments('8'), 0x7F);
        assert_eq!(segments('1'), 0x06);
        assert_eq!(segments('-'), 0x40);
        assert_eq!(segments(' '), 0);
        assert_eq!(segments('x'), 0);
    }

    #[test]
    fn lcd_cells_right_aligned_and_fit() {
        let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(180.0, 60.0));
        let cells = lcd_cells("12:34", rect);
        assert_eq!(cells.len(), 5);
        assert_eq!(cells[4].1.right(), rect.right() - 10.0);
        assert!(cells[2].1.width() < cells[0].1.width());
        let cells = lcd_cells("-1:23:45", rect);
        for (_, c) in &cells {
            assert!(rect.contains_rect(*c));
        }
        assert!(cells[0].1.left() >= rect.left() + 36.0 - 0.01);
    }

    #[test]
    fn spectrum_stripes_are_whole_pixels() {
        assert_eq!(stripes(1.0), (3.0, 1.0));
        assert_eq!(stripes(2.0), (3.0, 1.0));
        let (min, max, step) = (UI_SCALE_MIN, UI_SCALE_MAX, UI_SCALE_STEP);
        let values = ((max - min) / step).round() as u32;
        for i in 0..=values {
            for double in [1.0, 2.0] {
                let ppp = (min + i as f32 * step) * double;
                let (seg, gap) = stripes(ppp);
                for v in [seg * ppp, gap * ppp] {
                    assert!(
                        (v - v.round()).abs() < 1e-4 && v.round() >= 1.0,
                        "{ppp}: {v}"
                    );
                }
                assert!(gap < seg, "{ppp}: {seg} {gap}");
            }
        }
    }

    /// One frame painting `text` through `elided` from x = 100: what it returns and the painted
    /// shapes as `(job text, cut, visual rect)`.
    fn cut_text(
        ctx: &egui::Context,
        text: &str,
        width: f32,
        font: &FontId,
    ) -> (bool, Vec<(String, bool, Rect)>) {
        let mut cut = false;
        let out = ctx.run_ui(Default::default(), |ui| {
            let at = pos2(100.0, 50.0);
            cut = elided(ui.painter(), at, width, text, font.clone(), Color32::WHITE);
        });
        let shapes = out
            .shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::Shape::Text(t) => Some((
                    t.galley.text().to_owned(),
                    t.galley.elided,
                    t.visual_bounding_rect(),
                )),
                _ => None,
            })
            .collect();
        out.drop_without_applying_deltas();
        (cut, shapes)
    }

    #[test]
    fn elided_cuts_only_what_does_not_fit() {
        let ctx = egui::Context::default();
        cut_text(&ctx, "", 10.0, &FontId::monospace(12.0));
        // Narrow and wide letters: a count of characters would judge them wrong.
        for font in [FontId::monospace(12.0), FontId::proportional(12.0)] {
            for text in ["iiiiiiiiiiii", "WWWWWWWWWWWW"] {
                let width_of = |text: &str| {
                    let text = text.to_owned();
                    ctx.fonts_mut(|f| f.layout_no_wrap(text, font.clone(), Color32::WHITE))
                        .size()
                        .x
                };
                let fits = width_of(text);
                let (cut, shapes) = cut_text(&ctx, text, fits, &font);
                assert!(
                    !cut && !shapes[0].1,
                    "{text} {font:?} at {fits}: {shapes:?}"
                );
                let longer = format!("{text}{}", &text[..1]);
                let (cut, shapes) = cut_text(&ctx, &longer, fits, &font);
                assert!(
                    cut && shapes[0].1,
                    "{longer} {font:?} at {fits}: {shapes:?}"
                );
                assert!(shapes[0].2.right() <= 100.0 + fits + 0.5, "{shapes:?}");
                for width in [0.0, -20.0, 2.0] {
                    let (cut, shapes) = cut_text(&ctx, text, width, &font);
                    assert!(cut && shapes.is_empty(), "width {width}: {shapes:?}");
                    let (cut, shapes) = cut_text(&ctx, "", width, &font);
                    assert!(!cut && shapes.is_empty(), "width {width}: {shapes:?}");
                }
            }
        }
        let font = FontId::monospace(12.0);
        let (cut, shapes) = cut_text(&ctx, "a\nb\tc", 200.0, &font);
        assert!(!cut);
        assert_eq!(shapes[0].0, "a b c");
        assert!(shapes[0].2.height() < 20.0, "one line: {shapes:?}");
    }

    #[test]
    fn row_tip_only_for_a_row_the_pointer_reached() {
        let ctx = egui::Context::default();
        let mut time = 0.0;
        let mut frame = |key: &str, events: Vec<egui::Event>, wait: f64| {
            time += wait;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(200.0, 100.0))),
                time: Some(time),
                events,
                ..Default::default()
            };
            let mut tip = false;
            ctx.run_ui(input, |ui| {
                let rect = Rect::from_min_size(Pos2::ZERO, vec2(200.0, 20.0));
                let resp = ui.interact(rect, egui::Id::new("row"), Sense::click());
                tip = row_tip(&resp, key);
            })
            .drop_without_applying_deltas();
            tip
        };
        let to = |x: f32, y: f32| vec![egui::Event::PointerMoved(pos2(x, y))];
        let press = |pressed| {
            vec![egui::Event::PointerButton {
                pos: pos2(10.0, 10.0),
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }]
        };
        frame("a", Vec::new(), 0.1);
        assert!(!frame("a", Vec::new(), 1.0), "the pointer is nowhere");
        frame("a", to(10.0, 10.0), 0.02);
        assert!(frame("a", Vec::new(), 0.02));
        assert!(frame("a", Vec::new(), 5.0), "it rests on the row");
        assert!(!frame("b", Vec::new(), 1.0), "another row came under it");
        assert!(!frame("a", Vec::new(), 1.0), "the first one came back");
        frame("a", to(11.0, 10.0), 0.02);
        assert!(frame("a", Vec::new(), 1.0));
        assert!(!frame("a", press(true), 0.02));
        assert!(!frame("a", press(false), 1.0), "gone until it moves");
        frame("a", to(12.0, 10.0), 0.02);
        assert!(frame("a", Vec::new(), 1.0));
        assert!(!frame("a", to(10.0, 60.0), 0.02) && !frame("a", Vec::new(), 1.0));
    }
}
