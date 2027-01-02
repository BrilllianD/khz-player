//! Main window: title strip, time, marquee, spectrum, sliders, transport.

use std::time::{Duration, Instant};

use egui::{Align2, Color32, FontId, Id, Pos2, Rect, Sense, Ui, Vec2, pos2, vec2};

use super::widgets;
use crate::app::{App, DownloadRow, DownloadState, NO_BAR_SEEK, Severity};
use crate::audio::PlayerState;
use crate::config::Visualization;
use crate::dialog::Purpose;
use crate::library::format_duration;
use crate::shortcuts::{Action, PAUSE_BUTTON, hint, key_of};

const PAD: f32 = 8.0;
pub(super) const TITLE_H: f32 = 20.0;
/// How long a value popup stays after a key or the wheel changed the value.
const VALUE_POPUP: Duration = Duration::from_secs(1);
/// The version as the title strip shows it.
pub(super) const VERSION: &str = concat!("v", env!("CARGO_PKG_VERSION"));
/// Between the labels of the title strip, and between them and the gear.
const TITLE_GAP: f32 = 8.0;
/// Previous to eject: five buttons of 34, four gaps of 2, then 2 + 6 and eject, 28.
const TRANSPORT_W: f32 = 214.0;
/// Least room between eject and the SHUF and REP toggles.
const TOGGLE_GAP: f32 = 5.0;
/// Between SHUF and REP.
const TOGGLE_SPACING: f32 = 3.0;
/// The strip the toggles take from the bottom of the spectrum, and the room above it.
const STRIP_H: f32 = 18.0;
const STRIP_GAP: f32 = 4.0;

pub fn show(app: &mut App, ui: &mut Ui) {
    let r = ui.max_rect();
    let theme = app.theme.clone();
    let icons = super::icons(app.nerd_font);
    let ctx = ui.ctx().clone();
    let x0 = r.left() + PAD;
    let x1 = r.right() - PAD;

    // --- title strip -------------------------------------------------------
    let title = Rect::from_min_max(r.min, pos2(r.right(), r.top() + TITLE_H));
    let name = {
        let p = ui.painter();
        p.rect_filled(title, 0.0, theme.panel);
        p.hline(
            title.x_range(),
            title.bottom(),
            egui::Stroke::new(1.0, theme.frame),
        );
        p.text(
            pos2(x0, title.center().y),
            Align2::LEFT_CENTER,
            format!("{}  kHz", icons.music),
            FontId::monospace(12.0),
            theme.text_bright,
        )
    };
    let bsz = vec2(18.0, 14.0);
    let close_r = Rect::from_center_size(pos2(title.right() - 17.0, title.center().y), bsz);
    let min_r = Rect::from_center_size(pos2(title.right() - 39.0, title.center().y), bsz);
    let gear_r = Rect::from_center_size(pos2(title.right() - 61.0, title.center().y), bsz);
    let label = app.download_label();
    let color = if indicator_warn(app.downloads()) {
        theme.warn
    } else {
        theme.accent
    };
    let download_w = label.as_deref().map(|l| {
        ui.painter()
            .layout_no_wrap(l.to_owned(), FontId::monospace(11.0), color)
            .size()
            .x
    });
    let version_w = ui
        .painter()
        .layout_no_wrap(VERSION.to_owned(), FontId::monospace(11.0), theme.text_dim)
        .size()
        .x;
    let (version_x, download_x) = title_labels(
        name.right() + TITLE_GAP,
        gear_r.left() - TITLE_GAP,
        version_w,
        download_w,
    );
    let version_r = version_x.map(|x| {
        widgets::small_label(
            ui,
            pos2(x, title.center().y),
            Align2::RIGHT_CENTER,
            VERSION,
            theme.text_dim,
        )
    });
    let download = label
        .as_deref()
        .zip(download_x)
        .map(|(l, x)| (pos2(x, title.center().y), l, color, app.downloads_active()));
    // Registered after "title-drag" (inside the helper) so the indicator wins
    // the hit test; the window buttons below stay clickable the same way.
    let (drag, open_jobs) = title_interactions(ui, title, download, &theme);
    if drag.drag_started() {
        ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
    }
    if open_jobs {
        app.open_jobs();
    }
    // Also after "title-drag": a click opens About, a drag from here still moves the window.
    if let Some(rect) = version_r {
        let resp = ui
            .interact(rect.expand(2.0), Id::new("title-version"), Sense::click())
            .on_hover_text(hint("About", Action::About));
        if resp.has_focus() {
            widgets::focus_ring(ui.painter(), resp.rect, &[theme.bg, theme.panel], &theme);
        }
        if resp.clicked() {
            app.open_about();
        }
    }
    if widgets::button_at(
        ui,
        gear_r,
        Id::new(("title-btn", icons.settings)),
        icons.settings,
        FontId::monospace(10.0),
        &theme,
    )
    .on_hover_text(hint("Settings", Action::Settings))
    .clicked()
    {
        app.open_settings();
    }
    if widgets::button_at(
        ui,
        close_r,
        Id::new(("title-btn", "x")),
        "x",
        FontId::monospace(10.0),
        &theme,
    )
    .clicked()
    {
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
    if widgets::button_at(
        ui,
        min_r,
        Id::new(("title-btn", "_")),
        "_",
        FontId::monospace(10.0),
        &theme,
    )
    .clicked()
    {
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
    }

    // --- time / marquee / spectrum -----------------------------------------
    let top = title.bottom() + 6.0;
    let digits_r = Rect::from_min_size(pos2(x0, top), vec2(180.0, 60.0));
    let pos = app.position();
    // A file shown as opening reads like Stopped: the numbers are still the previous track's.
    let opening = app.opening_track().is_some();
    let dur = if opening { None } else { app.duration() };
    let time_text = time_text(
        opening || app.now.is_none() || app.state == PlayerState::Stopped,
        app.cfg.time_remaining,
        pos,
        dur,
        app.ui.seek_drag,
    );
    if widgets::digits(ui, digits_r, &time_text, &theme).clicked() {
        app.dispatch(&ctx, Action::ToggleTimeDisplay);
    }
    // Play state glyph in the LCD corner; blinks while paused like Winamp.
    let glyph = match app.state {
        PlayerState::Playing => icons.play,
        PlayerState::Paused => icons.pause,
        PlayerState::Stopped => icons.stop,
    };
    let blink_off =
        app.state == PlayerState::Paused && (ui.input(|i| i.time) * 2.0) as i64 % 2 == 1;
    if !blink_off {
        ui.painter().text(
            digits_r.left_top() + vec2(8.0, 6.0),
            Align2::LEFT_TOP,
            glyph,
            FontId::proportional(12.0),
            theme.accent,
        );
    }
    if let Some(t) = app.armed_label() {
        ui.painter().text(
            armed_pos(digits_r),
            Align2::RIGHT_CENTER,
            &t,
            FontId::monospace(ARMED_FONT),
            theme.text_dim,
        );
    }
    // The engine publishes after its clock rebase, so the frame may come first.
    // A dead engine never publishes: the repaint requests stop after the wait.
    let speed = app.speed();
    let cfg_speed = app.cfg.speed;
    if speed == cfg_speed {
        app.ui.speed_wait_since = None;
    } else {
        let since = *app.ui.speed_wait_since.get_or_insert_with(Instant::now);
        if let Some(d) = speed_repaint(speed, cfg_speed, since.elapsed()) {
            ctx.request_repaint_after(d);
        }
    }
    if let Some(t) = speed_mark(speed)
        && speed_mark_at(ui, speed_pos(digits_r), &t, theme.accent, &theme)
    {
        app.dispatch(&ctx, Action::SpeedReset);
    }
    if app.state == PlayerState::Paused {
        ctx.request_repaint_after(Duration::from_millis(500));
    }

    // Info line under the digits.
    let info_y = digits_r.bottom() + 12.0;
    let (kbps, khz, channels) = match (&app.now, &app.now_track) {
        (Some(n), t) if !opening => {
            let row = t.as_ref();
            (
                n.kbps.or(row.and_then(|t| t.bitrate)),
                n.sample_rate
                    .or(row.and_then(|t| t.sample_rate))
                    .filter(|r| *r > 0),
                n.channels
                    .or(row.and_then(|t| t.channels).map(usize::from))
                    .filter(|c| *c > 0),
            )
        }
        _ => (None, None, None),
    };
    let kb = kbps.map_or("---".into(), |k| k.to_string());
    let kh = khz.map_or("--".into(), |r| format!("{}", (r as f32 / 1000.0).round()));
    widgets::small_label(
        ui,
        pos2(x0, info_y),
        Align2::LEFT_CENTER,
        &format!("{kb:>4} kbps"),
        theme.text,
    );
    widgets::small_label(
        ui,
        pos2(x0 + 82.0, info_y),
        Align2::LEFT_CENTER,
        &format!("{kh} kHz"),
        theme.text,
    );
    let loaded = app.now.is_some() && !opening;
    widgets::small_label(
        ui,
        pos2(x0 + 138.0, info_y),
        Align2::LEFT_CENTER,
        match channels {
            Some(1) => "mono",
            None if loaded => "--",
            _ => "stereo",
        },
        if loaded { theme.accent } else { theme.muted },
    );

    let right_x = digits_r.right() + 8.0;
    let marquee_r = Rect::from_min_max(pos2(right_x, top), pos2(x1, top + 20.0));
    let title_text = marquee_text(app);
    // Scrolls only while playing (App::logic already repaints at animation_fps then);
    // paused/stopped it holds at the start.
    let playing = app.state == PlayerState::Playing;
    let marquee_t = if playing {
        app.ui.marquee_start.elapsed().as_secs_f32()
    } else {
        0.0
    };
    widgets::marquee(ui, marquee_r, &title_text, marquee_t, &theme);
    let spec_r = Rect::from_min_max(
        pos2(right_x, marquee_r.bottom() + 4.0),
        pos2(x1, top + 76.0),
    );
    // The cover box is cut from the full height: the strip takes from the spectrum only.
    let (mut spec_r, cover_r) = split_cover(spec_r, app.cfg.show_cover);
    // The widest labels, so that the repeat mode never changes the place.
    let widest_repeat = toggle_w(ui, &format!("{} REP ALL", icons.repeat));
    let words = toggle_w(ui, &format!("{} SHUF", icons.shuffle)) + TOGGLE_SPACING + widest_repeat;
    let repeat_one = format!("{} 1", icons.repeat);
    let symbols_repeat = toggle_w(ui, &repeat_one);
    let symbols = toggle_w(ui, icons.shuffle) + TOGGLE_SPACING + symbols_repeat;
    let place = toggle_place(x1 - x0, words, symbols);
    let strip = Rect::from_min_max(
        pos2(x1 - symbols, top + 76.0 - STRIP_H),
        pos2(x1, top + 76.0),
    );
    if place == TogglePlace::Strip {
        spec_r.max.y = strip.top() - STRIP_GAP;
    }
    let spec_resp = ui.allocate_rect(spec_r, Sense::click());
    if spec_resp.clicked() {
        app.cycle_visualization();
    }
    match app.cfg.visualization {
        Visualization::Bars => {
            widgets::spectrum(ui, spec_r, &app.spectrum.bars, &app.spectrum.peaks, &theme);
        }
        Visualization::Scope => {
            let s: Vec<f32> = if playing {
                app.spectrum.recent(SCOPE_SAMPLES).collect()
            } else {
                Vec::new()
            };
            widgets::scope(ui, spec_r, &s, &theme);
        }
        Visualization::Off => widgets::lcd(ui, spec_r, &theme),
    }
    if spec_resp.has_focus() {
        widgets::focus_ring(ui.painter(), spec_r, &[theme.bg_darker], &theme);
    }
    if let Some(r) = cover_r {
        // Only a lookup that answered "no cover": never before one that is still coming.
        let missing = app.cover.is_none() && !app.cover_pending() && app.opening_track().is_none();
        draw_cover(
            ui,
            r,
            app.ui.cover_tex.texture(),
            missing.then_some(icons.music),
            &theme,
        );
    }

    // --- volume / balance / panel toggles ----------------------------------
    let row_y = top + 88.0;
    // Bars shrink when the window is narrower than MAIN_W (tiled), so BAL
    // never runs under the panel toggles on the right.
    let toggles_x = x1 - 140.0;
    let s = ((toggles_x - 8.0 - x0 - 66.0) / 260.0).clamp(0.3, 1.0);
    let (vol_w, bal_w) = (170.0 * s, 90.0 * s);
    let bal_x = x0 + 28.0 + vol_w + 10.0;
    widgets::small_label(
        ui,
        pos2(x0, row_y + 8.0),
        Align2::LEFT_CENTER,
        "VOL",
        theme.text_dim,
    );
    let vol_r = Rect::from_min_size(pos2(x0 + 28.0, row_y), vec2(vol_w, 16.0));
    let (vresp, v) = widgets::bar(ui, vol_r, app.cfg.volume, false, &theme);
    if let Some(v) = v {
        // The hand on the bar has the tooltip, not the popup.
        app.ui.volume_key_at = None;
        app.set_volume(v);
    }
    // 2 % per wheel notch. Read the raw events: the smoothed scroll delta
    // spreads one notch over several frames.
    let notches = if vresp.hovered() && !vresp.dragged() {
        ui.input(wheel_notches)
    } else {
        0.0
    };
    if notches != 0.0 {
        app.nudge_volume(notches * 0.02);
    }
    let volume_left = popup_left(app.ui.volume_key_at);
    let volume_text = format!("Volume {:.0}%", app.cfg.volume * 100.0);
    match volume_left {
        // Nothing else asks for the frame that removes the popup of a stopped player.
        Some(left) => ctx.request_repaint_after(left),
        None => {
            app.ui.volume_key_at = None;
            vresp.on_hover_text(&volume_text);
        }
    }

    widgets::small_label(
        ui,
        pos2(bal_x, row_y + 8.0),
        Align2::LEFT_CENTER,
        "BAL",
        theme.text_dim,
    );
    let bal_r = Rect::from_min_size(pos2(bal_x + 28.0, row_y), vec2(bal_w, 16.0));
    let (bresp, b) = widgets::bar(ui, bal_r, (app.cfg.balance + 1.0) / 2.0, true, &theme);
    if let Some(b) = b {
        app.set_balance(b * 2.0 - 1.0);
    }
    if bresp.double_clicked() {
        app.set_balance(0.0);
    }
    let bal_text = match app.cfg.balance {
        b if b < 0.0 => format!("Balance {:.0}% left", -b * 100.0),
        b if b > 0.0 => format!("Balance {:.0}% right", b * 100.0),
        _ => "Balance center".into(),
    };
    bresp.on_hover_text(bal_text);

    let toggles = Rect::from_min_max(pos2(toggles_x, row_y - 1.0), pos2(x1, row_y + 17.0));
    let mut toggle_actions = Vec::new();
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(toggles)
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
        |ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            if widgets::led_toggle(ui, app.cfg.show_library, "LIB", &theme)
                .on_hover_text(hint("Library", Action::ToggleLibrary))
                .clicked()
            {
                toggle_actions.push(Action::ToggleLibrary);
            }
            // Off while the library stands where the playlist would show.
            let playlist = app.cfg.show_playlist && !app.library_in_place(ui.ctx());
            if widgets::led_toggle(ui, playlist, "PL", &theme)
                .on_hover_text(hint("Playlist", Action::TogglePlaylist))
                .clicked()
            {
                toggle_actions.push(Action::TogglePlaylist);
            }
            // Off while the library has the equalizer's place.
            let equalizer = app.cfg.show_eq && !app.library_in_eq_place(ui.ctx());
            if widgets::led_toggle(ui, equalizer, "EQ", &theme)
                .on_hover_text(hint("Equalizer", Action::ToggleEq))
                .clicked()
            {
                toggle_actions.push(Action::ToggleEq);
            }
        },
    );

    // --- seek bar ----------------------------------------------------------
    let seek_y = row_y + 31.0;
    let seek_r = Rect::from_min_max(pos2(x0, seek_y), pos2(x1, seek_y + 14.0));
    let frac = match (app.ui.seek_drag, dur) {
        (Some(f), _) => f,
        (None, Some(d)) if !d.is_zero() && app.state != PlayerState::Stopped => {
            (pos.as_secs_f32() / d.as_secs_f32()).clamp(0.0, 1.0)
        }
        _ => 0.0,
    };
    let (sresp, s) = widgets::bar(ui, seek_r, frac, false, &theme);
    let mut popup = None;
    // A press belongs to the track it began on.
    let held = sresp.is_pointer_button_down_on();
    if held {
        app.ui.seek_press.get_or_insert(true);
    }
    let ours = app.ui.seek_press.unwrap_or(true);
    let released = ours && (sresp.drag_stopped() || (sresp.clicked() && !sresp.dragged()));
    if !held {
        app.ui.seek_press = None;
    }
    let loaded = app.now.is_some() && app.state != PlayerState::Stopped;
    if let Some(d) = dur
        && loaded
    {
        if let Some(f) = s
            && ours
        {
            app.ui.seek_drag = Some(f);
        }
        // A length that arrived with the release left no place from the held frames.
        if released
            && let Some(f) = app.ui.seek_drag.take().or_else(|| {
                sresp
                    .interact_pointer_pos()
                    .map(|p| widgets::bar_frac(seek_r, p.x))
            })
        {
            app.t_seek(d.mul_f32(f));
            // `pos` is from before this seek: a key's popup would show the old place.
            app.ui.seek_key_at = None;
        }
        if app.ui.seek_drag.is_none()
            && let Some(p) = sresp.hover_pos()
        {
            sresp.on_hover_text_at_pointer(format_duration(seek_time_at(p.x, seek_r, d)));
        }
        let rest = popup_left(app.ui.seek_key_at).filter(|_| !d.is_zero());
        match rest {
            // A paused player asks for no frame, and mpv's position arrives without one.
            Some(rest) => ctx.request_repaint_after(rest.min(Duration::from_millis(100))),
            None => app.ui.seek_key_at = None,
        }
        popup = seek_popup(app.ui.seek_drag, rest.is_some(), pos, d);
    } else {
        app.ui.seek_drag = None;
        app.ui.seek_key_at = None;
        if released && loaded && !opening {
            app.say_once(NO_BAR_SEEK, Severity::Notice);
        }
    }

    // --- transport ---------------------------------------------------------
    let tr_y = seek_y + 29.0;
    let tr = Rect::from_min_max(pos2(x0, tr_y), pos2(x1, tr_y + 24.0));
    let mut actions = Vec::new();
    let mut open_files = false;
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(tr)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
        |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let sz = vec2(34.0, 22.0);
            if widgets::button(ui, sz, icons.prev, false, &theme)
                .on_hover_text(hint("Previous", Action::Prev))
                .clicked()
            {
                actions.push(Action::Prev);
            }
            if widgets::button(
                ui,
                sz,
                icons.play,
                app.state == PlayerState::Playing,
                &theme,
            )
            .on_hover_text(hint("Play", Action::Play))
            .clicked()
            {
                actions.push(Action::Play);
            }
            if widgets::button(
                ui,
                sz,
                icons.pause,
                app.state == PlayerState::Paused,
                &theme,
            )
            .on_hover_text(hint("Pause", PAUSE_BUTTON))
            .clicked()
            {
                actions.push(PAUSE_BUTTON);
            }
            let stop = widgets::button(ui, sz, icons.stop, false, &theme).on_hover_text(format!(
                "{}. Right-click: {}",
                hint("Stop", Action::Stop),
                hint("stop after current", Action::StopAfterCurrent)
            ));
            if stop.clicked() {
                actions.push(Action::Stop);
            } else if stop.secondary_clicked() {
                actions.push(Action::StopAfterCurrent);
            }
            if widgets::button(ui, sz, icons.next, false, &theme)
                .on_hover_text(hint("Next", Action::Next))
                .clicked()
            {
                actions.push(Action::Next);
            }
            ui.add_space(6.0);
            if widgets::button(ui, vec2(28.0, 22.0), icons.eject, false, &theme)
                .on_hover_text(hint("Add files…", Action::AddFiles))
                .clicked()
            {
                open_files = true;
            }
        },
    );

    // One place in the code wherever they go, after the transport: the Tab order stays.
    let toggle_area = match place {
        TogglePlace::Strip => strip,
        TogglePlace::Words | TogglePlace::Symbols => {
            Rect::from_min_max(pos2(x0 + TRANSPORT_W + TOGGLE_GAP, tr.top()), tr.max)
        }
    };
    ui.scope_builder(
        egui::UiBuilder::new()
            .max_rect(toggle_area)
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
        |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let spelled = place == TogglePlace::Words;
            let rep = app.cfg.repeat;
            let repeat_label = if spelled {
                format!("{} {}", icons.repeat, rep.label())
            } else if rep == crate::playlist::Repeat::One {
                repeat_one.clone()
            } else {
                icons.repeat.to_owned()
            };
            let repeat = widgets::led_toggle(
                ui,
                rep != crate::playlist::Repeat::Off,
                &repeat_label,
                &theme,
            );
            // A symbol SHUF stands left of the widest REP, so it stays put as the mode changes;
            // with words it stays beside REP.
            let reserved = if spelled {
                0.0
            } else {
                symbols_repeat - repeat.rect.width()
            };
            ui.add_space(reserved + TOGGLE_SPACING);
            if repeat
                .on_hover_text(hint("Repeat: off / all / one", Action::CycleRepeat))
                .clicked()
            {
                actions.push(Action::CycleRepeat);
            }
            let shuffle_label = if spelled {
                format!("{} SHUF", icons.shuffle)
            } else {
                icons.shuffle.to_owned()
            };
            if widgets::led_toggle(ui, app.cfg.shuffle, &shuffle_label, &theme)
                .on_hover_text(hint("Shuffle", Action::ToggleShuffle))
                .clicked()
            {
                actions.push(Action::ToggleShuffle);
            }
        },
    );

    for a in toggle_actions.into_iter().chain(actions) {
        app.dispatch(&ctx, a);
    }
    if open_files {
        app.open_dialog(Purpose::AddFiles);
    }

    // Painted last, over the row above their bar. No widget, so they take no clicks.
    if let Some((frac, text)) = popup {
        paint_popup(ui, seek_r, frac, &text, &theme);
    }
    if volume_left.is_some() {
        paint_popup(ui, vol_r, app.cfg.volume, &volume_text, &theme);
    }
}

/// How much is left of the popup of a change made at `at`; `None` once it is over.
fn popup_left(at: Option<Instant>) -> Option<Duration> {
    at.and_then(|at| VALUE_POPUP.checked_sub(at.elapsed()))
        .filter(|left| !left.is_zero())
}

/// A box with `text` above `bar`, at `frac` (0..1) of its width.
fn paint_popup(ui: &Ui, bar: Rect, frac: f32, text: &str, theme: &crate::theme::Theme) {
    let p = ui.painter();
    let galley = p.layout_no_wrap(text.to_owned(), FontId::monospace(11.0), theme.text_bright);
    let x = bar.left() + frac * bar.width();
    let boxed = popup_rect(x, bar, galley.size() + vec2(12.0, 6.0));
    p.rect_filled(boxed, 0.0, theme.bg_darker);
    p.rect_stroke(
        boxed,
        0.0,
        egui::Stroke::new(1.0, theme.frame),
        egui::StrokeKind::Inside,
    );
    p.galley(boxed.min + vec2(6.0, 3.0), galley, theme.text_bright);
}

/// Where the popup stands on the bar (0..1) and its text; `None` hides it.
fn seek_popup(drag: Option<f32>, key: bool, pos: Duration, dur: Duration) -> Option<(f32, String)> {
    if dur.is_zero() {
        return None;
    }
    let (frac, at) = match drag {
        Some(f) => (f, dur.mul_f32(f)),
        None if key => {
            let at = pos.min(dur);
            (at.as_secs_f32() / dur.as_secs_f32(), at)
        }
        None => return None,
    };
    let text = format!("{} / {}", format_duration(at), format_duration(dur));
    Some((frac, text))
}

/// The popup's box: centred on `x`, above the bar, moved inside the bar's ends.
fn popup_rect(x: f32, bar: Rect, size: Vec2) -> Rect {
    // Not `clamp`: it panics when the bar is narrower than the box.
    let left = (x - size.x / 2.0).min(bar.right() - size.x).max(bar.left());
    Rect::from_min_size(pos2(left, bar.top() - 2.0 - size.y), size)
}

/// Registers the window drag area and, while downloads are active, the
/// download indicator. The indicator is registered after the drag area so a
/// click on it opens Downloads instead of starting a window drag.
fn title_interactions(
    ui: &mut Ui,
    title: Rect,
    download: Option<(Pos2, &str, Color32, usize)>,
    theme: &crate::theme::Theme,
) -> (egui::Response, bool) {
    let drag = ui.interact(title, Id::new("title-drag"), Sense::CLICK | Sense::DRAG);
    let mut open_jobs = false;
    if let Some((pos, label, color, active)) = download {
        let rect = widgets::small_label(ui, pos, Align2::RIGHT_CENTER, label, color);
        let resp = ui
            .interact(rect.expand(2.0), Id::new("dl-indicator"), Sense::click())
            .on_hover_text(format!("Downloads: {active} active"));
        if resp.has_focus() {
            widgets::focus_ring(ui.painter(), resp.rect, &[theme.bg, theme.panel], theme);
        }
        open_jobs = resp.clicked();
    }
    (drag, open_jobs)
}

/// Right ends of the version and of the download label between `left` and `right`; `None` hides one.
/// The version gives way first.
fn title_labels(
    left: f32,
    right: f32,
    version_w: f32,
    download_w: Option<f32>,
) -> (Option<f32>, Option<f32>) {
    let room = right - left;
    let beside = download_w.map_or(0.0, |w| w + TITLE_GAP);
    let version = (version_w + beside <= room).then_some(right);
    let download = download_w.filter(|&w| w <= room).map(|_| match version {
        Some(_) => right - version_w - TITLE_GAP,
        None => right,
    });
    (version, download)
}

/// True while a running download is retrying, which turns the indicator red.
fn indicator_warn(rows: &[DownloadRow]) -> bool {
    rows.iter()
        .any(|r| matches!(&r.state, DownloadState::Running { retry: Some(_), .. }))
}

/// Where SHUF and REP go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TogglePlace {
    /// Symbols and words, right of eject.
    Words,
    /// Symbols only, right of eject.
    Symbols,
    /// Symbols only, in a strip cut from the bottom of the spectrum.
    Strip,
}

/// `room` is x1 - x0; `words` and `symbols` are the widths of both toggles with their gap.
fn toggle_place(room: f32, words: f32, symbols: f32) -> TogglePlace {
    let fits = |w: f32| TRANSPORT_W + TOGGLE_GAP + w <= room;
    if fits(words) {
        TogglePlace::Words
    } else if fits(symbols) {
        TogglePlace::Symbols
    } else {
        TogglePlace::Strip
    }
}

/// The width `widgets::led_toggle` gives a button with `label`.
fn toggle_w(ui: &Ui, label: &str) -> f32 {
    let font = FontId::monospace(11.0);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, Color32::WHITE);
    galley.size().x + 20.0
}

const COVER_GAP: f32 = 4.0;
const SCOPE_SAMPLES: usize = 1024;

/// Cuts a square of the row height off the right end of `spec_r`.
/// Returns the remaining spectrum rect and the cover rect.
fn split_cover(spec_r: Rect, show: bool) -> (Rect, Option<Rect>) {
    let h = spec_r.height();
    if !show || spec_r.width() < 3.0 * h {
        return (spec_r, None);
    }
    let cover = Rect::from_min_max(
        pos2(spec_r.right() - h, spec_r.top()),
        spec_r.right_bottom(),
    );
    let spec = Rect::from_min_max(spec_r.min, pos2(cover.left() - COVER_GAP, spec_r.bottom()));
    (spec, Some(cover))
}

/// The cover, or `note` when there is no picture and one is given.
fn draw_cover(
    ui: &Ui,
    r: Rect,
    tex: Option<&egui::TextureHandle>,
    note: Option<&str>,
    theme: &crate::theme::Theme,
) {
    ui.painter().rect_filled(r, 0.0, theme.bg_darker);
    if let Some(tex) = tex {
        let s = tex.size_vec2();
        let k = (r.width() / s.x).min(r.height() / s.y);
        ui.painter().image(
            tex.id(),
            Rect::from_center_size(r.center(), s * k),
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            egui::Color32::WHITE,
        );
    } else if let Some(note) = note {
        ui.painter().text(
            r.center(),
            Align2::CENTER_CENTER,
            note,
            FontId::proportional(r.height() / 2.0),
            theme.text_dim,
        );
    }
}

pub(crate) fn marquee_text(app: &App) -> String {
    let list = app.playlists.get(app.playing_list);
    let number = |i: usize| format!("{}. ", i + 1);
    if let Some(t) = app.opening_track() {
        // The row number only while the current row is the file being opened.
        let idx = list
            .filter(|p| p.current_track().is_some_and(|c| c.path == t.path))
            .and_then(|p| p.current)
            .map(number)
            .unwrap_or_default();
        return format!("Opening: {idx}{}", t.display_name());
    }
    let Some(t) = &app.now_track else {
        return format!(
            "khz-player — drop files here or press {} to open",
            key_of(Action::AddFiles)
        );
    };
    let idx = list.and_then(|p| p.current).map(number).unwrap_or_default();
    let dur = app
        .duration()
        .map(|d| format!(" ({})", format_duration(d)))
        .unwrap_or_default();
    format!("{idx}{}{dur}", t.display_name())
}

/// Track time under pointer `x` on a seek bar spanning `bar`.
fn seek_time_at(x: f32, bar: Rect, dur: Duration) -> Duration {
    if bar.width() <= 0.0 {
        return Duration::ZERO;
    }
    dur.mul_f32(((x - bar.left()) / bar.width()).clamp(0.0, 1.0))
}

/// Time readout: blank when stopped, else elapsed or (with `remaining` and a
/// known duration) `-remaining`. A seek drag shows its target time instead of
/// `pos`.
pub(crate) fn time_text(
    stopped: bool,
    remaining: bool,
    pos: Duration,
    dur: Option<Duration>,
    drag: Option<f32>,
) -> String {
    let shown = match drag {
        Some(f) => dur.map(|d| d.mul_f32(f)).unwrap_or(pos),
        None => pos,
    };
    if stopped {
        "  :  ".to_string()
    } else if remaining && let Some(d) = dur {
        format!("-{}", format_duration(d.saturating_sub(shown)))
    } else {
        format_duration(shown)
    }
}

/// Vertical wheel movement this frame in notches; touchpad pixels count
/// 50 to a notch.
fn wheel_notches(i: &egui::InputState) -> f32 {
    i.events
        .iter()
        .map(|e| match e {
            egui::Event::MouseWheel { unit, delta, .. } => match unit {
                egui::MouseWheelUnit::Line => delta.y,
                egui::MouseWheelUnit::Point => delta.y / 50.0,
                egui::MouseWheelUnit::Page => delta.y * 10.0,
            },
            _ => 0.0,
        })
        .sum()
}

const ARMED_FONT: f32 = 9.0;

/// How long the UI waits for the engine to publish a speed change. A dead
/// engine thread never publishes, so the 50 ms repaint requests stop here.
const SPEED_PUBLISH_WAIT: Duration = Duration::from_millis(500);

/// Repaint delay while the engine has not published `cfg` yet; `None` once the
/// speeds agree or the wait has run out.
fn speed_repaint(engine: f32, cfg: f32, waited: Duration) -> Option<Duration> {
    (engine != cfg && waited < SPEED_PUBLISH_WAIT).then(|| Duration::from_millis(50))
}

/// Right end of the sleep / stop-after indicator: in the strip below the digit cells.
fn armed_pos(digits_r: Rect) -> Pos2 {
    digits_r.right_bottom() + vec2(-8.0, -6.0)
}

/// Text of the speed mark: none at exactly normal speed.
fn speed_mark(speed: f32) -> Option<String> {
    (speed != 1.0).then(|| format!("{speed:.2}x"))
}

/// Left end of the playback-speed mark: the other side of the strip from `armed_pos`.
fn speed_pos(digits_r: Rect) -> Pos2 {
    digits_r.left_bottom() + vec2(8.0, -6.0)
}

/// Paints the speed mark in the LCD strip; true when it was clicked.
fn speed_mark_at(
    ui: &mut Ui,
    pos: Pos2,
    text: &str,
    color: Color32,
    theme: &crate::theme::Theme,
) -> bool {
    let rect = ui.painter().text(
        pos,
        Align2::LEFT_CENTER,
        text,
        FontId::monospace(ARMED_FONT),
        color,
    );
    let resp = ui
        .interact(rect.expand(2.0), Id::new("speed-mark"), Sense::click())
        .on_hover_text(format!(
            "Playback speed: click or {} resets to 1.00x",
            key_of(Action::SpeedReset)
        ));
    if resp.has_focus() {
        widgets::focus_ring(ui.painter(), resp.rect, &[theme.bg_darker], theme);
    }
    resp.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::decoder::fixtures::ffmpeg_fixture;

    #[test]
    fn the_title_names_the_opening_file() {
        let mut cfg = crate::config::Config::default();
        cfg.video.enabled = false;
        let (mut app, _ports) = App::for_test(cfg, None);
        let tracks = ["/nonexistent/khz/a.flac", "/nonexistent/khz/b.flac"]
            .map(|p| crate::library::Track::from_path(p.into()));
        let mut list = crate::playlist::Playlist::new("A");
        list.add(tracks.clone());
        app.playlists = vec![list];
        app.active = 0;
        app.playing_list = 0;
        app.playlists[0].current = Some(0);
        app.now_track = Some(tracks[0].clone());
        assert_eq!(marquee_text(&app), "1. a");

        app.play_index(0, 1);
        // Not shown yet: the panel is as before, the previous name with the new row number.
        assert_eq!(marquee_text(&app), "2. a");
        app.tick_opening(Instant::now() + Duration::from_secs(1));
        assert_eq!(marquee_text(&app), "Opening: 2. b");

        app.playlists[0].current = Some(0);
        assert_eq!(marquee_text(&app), "Opening: b");
        app.playlists.clear();
        assert_eq!(marquee_text(&app), "Opening: b");
    }

    #[test]
    fn title_labels_drop_the_version_first() {
        // A strip from 100 to 200: 100 points of room, a version 40 wide.
        let at = |right: f32, download| title_labels(100.0, right, 40.0, download);
        // No download: the version alone.
        assert_eq!(at(200.0, None), (Some(200.0), None));
        assert_eq!(at(140.0, None), (Some(140.0), None));
        assert_eq!(at(139.5, None), (None, None));
        // Both fit, the label left of the version; 40 + 8 + 52 is exactly the room.
        assert_eq!(at(200.0, Some(30.0)), (Some(200.0), Some(152.0)));
        assert_eq!(at(200.0, Some(52.0)), (Some(200.0), Some(152.0)));
        assert_eq!(at(199.5, Some(52.0)), (None, Some(199.5)));
        // A longer label keeps its right end until the version has to go.
        assert_eq!(at(200.0, Some(52.5)), (None, Some(200.0)));
        // The label alone: exactly enough, then too little, which shows neither.
        assert_eq!(at(200.0, Some(100.0)), (None, Some(200.0)));
        assert_eq!(at(199.5, Some(100.0)), (None, None));
    }

    #[test]
    fn the_strip_shows_the_version() {
        let mut cfg = crate::config::Config::default();
        cfg.video.enabled = false;
        let (mut app, _ports) = App::for_test(cfg, None);
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(560.0, 206.0))),
            ..Default::default()
        };
        let ctx = egui::Context::default();
        let out = ctx.run_ui(input, |ui| show(&mut app, ui));
        let texts = super::super::painted_texts(&out);
        out.drop_without_applying_deltas();
        let found: Vec<_> = texts.iter().filter(|(t, _)| t == VERSION).collect();
        assert_eq!(found.len(), 1, "{texts:?}");
        let y = found[0].1.center().y;
        assert!((y - TITLE_H / 2.0).abs() < 3.0, "{y}");
    }

    /// The texts of a frame of a `width` wide panel, and the cover box: the one square of
    /// the spectrum's height.
    fn cover_frame(app: &mut App, width: f32) -> (Vec<(String, Rect)>, Option<Rect>) {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 206.0))),
            ..Default::default()
        };
        let ctx = egui::Context::default();
        let out = ctx.run_ui(input, |ui| show(app, ui));
        let texts = super::super::painted_texts(&out);
        let cover = out.shapes.iter().find_map(|c| match &c.shape {
            egui::Shape::Rect(r) if r.rect.size() == vec2(52.0, 52.0) => Some(r.rect),
            _ => None,
        });
        out.drop_without_applying_deltas();
        (texts, cover)
    }

    #[test]
    fn the_cover_box_shows_a_note_for_a_missing_cover() {
        for nerd in [false, true] {
            let mut cfg = crate::config::Config::default();
            cfg.video.enabled = false;
            cfg.show_cover = true;
            let (mut app, _ports) = App::for_test(cfg, None);
            app.nerd_font = nerd;
            let note = super::super::icons(nerd).music;
            let noted = |app: &mut App| {
                let (texts, cover) = cover_frame(app, 560.0);
                let cover = cover.expect("the cover box");
                let notes: Vec<_> = texts.iter().filter(|(t, _)| t == note).collect();
                assert!(notes.len() <= 1, "{notes:?}");
                if let Some((_, r)) = notes.first() {
                    assert!(cover.contains_rect(*r), "{r:?} is outside {cover:?}");
                }
                !notes.is_empty()
            };

            assert!(noted(&mut app), "nothing loaded");

            // The restored track of a launch, and a first pick: named, no lookup made yet.
            let [a, b] = ["a", "b"].map(|n| {
                crate::library::Track::from_path(format!("/nonexistent/khz/{n}.flac").into())
            });
            app.t_load(a.path.clone(), false, Default::default());
            assert!(app.opening_track().is_none());
            assert!(!noted(&mut app), "first frames of an open");

            app.now = Some(crate::audio::TrackInfo {
                path: a.path.clone(),
                sample_rate: Some(48_000),
                channels: Some(2),
                duration: None,
                kbps: None,
                codec: String::new(),
            });
            app.now_track = Some(a.clone());
            app.request_now_cover(a.path);
            assert!(!noted(&mut app), "lookup running");
            app.answer_covers();
            assert!(noted(&mut app), "answered: no cover");
            app.cover = Some("/nonexistent/khz/a.jpg".into());
            assert!(!noted(&mut app), "cover known, texture not ready");
            app.cover = None;

            // Nothing named, as after a failed load.
            app.t_stop();
            app.now = None;
            app.now_track = None;
            assert!(noted(&mut app), "no track named");

            app.playlists[0].add([b]);
            app.play_index(0, 0);
            assert!(!noted(&mut app), "first pick");
            app.t_stop();
            assert!(app.now.is_none() && app.now_track.is_some());
            assert!(app.opening_track().is_none());
            assert!(!noted(&mut app), "stopped during a pick: never looked up");

            app.play_index(0, 0);
            app.tick_opening(Instant::now() + Duration::from_secs(1));
            assert!(app.opening_track().is_some());
            assert!(!noted(&mut app), "opening shown");
        }
    }

    #[test]
    fn the_cover_note_leaves_the_title_in_place() {
        let mut cfg = crate::config::Config::default();
        cfg.video.enabled = false;
        cfg.show_cover = true;
        let (mut app, _ports) = App::for_test(cfg, None);
        let note = super::super::icons(false).music;
        // Short: a title that scrolls is painted as another text.
        app.now_track = Some(crate::library::Track::from_path(
            "/nonexistent/khz/a.flac".into(),
        ));
        app.now = Some(crate::audio::TrackInfo {
            path: "/nonexistent/khz/a.flac".into(),
            sample_rate: Some(48_000),
            channels: Some(2),
            duration: None,
            kbps: None,
            codec: String::new(),
        });
        let title = marquee_text(&app);
        let title_rect = |texts: &[(String, Rect)]| {
            let found = texts.iter().find(|(t, _)| *t == title);
            found.expect("the title").1
        };

        let (texts, _) = cover_frame(&mut app, 560.0);
        assert!(texts.iter().any(|(t, _)| t == note));
        let before = title_rect(&texts);

        let dir = crate::config::test_dir("cover-note");
        let png = dir.join("c.png");
        image::RgbaImage::new(4, 4).save(&png).unwrap();
        app.cover = Some(png.clone());
        let ctx = egui::Context::default();
        let start = Instant::now();
        while app.ui.cover_tex.texture().is_none() {
            assert!(start.elapsed() < Duration::from_secs(10), "no texture");
            app.ui.cover_tex.sync(&ctx, Some(&png));
            std::thread::sleep(Duration::from_millis(5));
        }
        let (texts, _) = cover_frame(&mut app, 560.0);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(!texts.iter().any(|(t, _)| t == note));
        assert_eq!(title_rect(&texts), before);

        // No box, no note: the setting off, and a panel too narrow for the box.
        app.cover = None;
        app.ui.cover_tex.sync(&ctx, None);
        for (show, width) in [(false, 560.0), (true, 280.0)] {
            app.update_cfg(|c| c.show_cover = show);
            let (texts, cover) = cover_frame(&mut app, width);
            assert_eq!(cover, None, "{show} {width}");
            assert!(!texts.iter().any(|(t, _)| t == note), "{show} {width}");
        }
    }

    /// The rate and the channels as painted: the "kHz" text and the next one on its row.
    fn info_line(app: &mut App) -> (String, String) {
        let (texts, _) = cover_frame(app, 560.0);
        let khz = texts.iter().find(|(t, _)| {
            let value = t.strip_suffix(" kHz");
            value.is_some_and(|v| v == "--" || v.parse::<u32>().is_ok())
        });
        let (khz, at) = khz.expect("the rate").clone();
        let next = texts
            .iter()
            .filter(|(_, r)| (r.center().y - at.center().y).abs() < 4.0 && r.left() > at.right())
            .min_by(|a, b| a.1.left().total_cmp(&b.1.left()));
        (khz, next.expect("the channels").0.clone())
    }

    #[test]
    fn a_mono_mp4_that_names_no_channel_count_reads_mono() {
        let sine = "sine=frequency=440:sample_rate=44100:duration=1";
        let args = ["-f", "lavfi", "-i", sine, "-ac", "1", "-c:a", "libmp3lame"];
        let Some(path) = ffmpeg_fixture(&args, "info-mono-mp3.mp4") else {
            return;
        };
        let mut d = crate::audio::decoder::Decoder::open(&path).unwrap();
        assert_eq!(d.info.channels, None);

        let mut cfg = crate::config::Config::default();
        cfg.video.enabled = false;
        let (mut app, _ports) = App::for_test(cfg, None);
        app.now = Some(d.info.clone());
        app.now_track = Some(crate::library::tags::read(&path));
        assert_eq!(info_line(&mut app), ("44 kHz".into(), "mono".into()));

        assert!(d.next_frames(&mut Vec::new()).unwrap());
        assert_eq!(d.info.channels, Some(1));
    }

    #[test]
    fn the_info_line_says_what_is_unknown() {
        let mut cfg = crate::config::Config::default();
        cfg.video.enabled = false;
        let (mut app, _ports) = App::for_test(cfg, None);
        let read = |khz: &str, ch: &str| (khz.to_owned(), ch.to_owned());
        assert_eq!(
            info_line(&mut app),
            read("-- kHz", "stereo"),
            "nothing loaded"
        );

        let path = std::path::PathBuf::from("/nonexistent/khz/a.flac");
        let mut loaded = |rate, channels, row: (Option<u32>, Option<u8>)| {
            app.now = Some(crate::audio::TrackInfo {
                path: path.clone(),
                sample_rate: rate,
                channels,
                duration: None,
                kbps: None,
                codec: String::new(),
            });
            let mut track = crate::library::Track::from_path(path.clone());
            (track.sample_rate, track.channels) = row;
            app.now_track = Some(track);
            info_line(&mut app)
        };
        let unknown = read("-- kHz", "--");
        assert_eq!(loaded(None, None, (None, None)), unknown, "no values");
        assert_eq!(
            loaded(None, None, (Some(0), Some(0))),
            unknown,
            "a row of 0"
        );
        let row = (Some(48_000), Some(1));
        assert_eq!(loaded(None, None, row), read("48 kHz", "mono"), "row fills");
        assert_eq!(
            loaded(Some(44_100), Some(2), row),
            read("44 kHz", "stereo"),
            "decoder wins"
        );
    }

    #[test]
    fn armed_label_clears_the_digits() {
        let digits_r = Rect::from_min_size(pos2(10.0, 30.0), vec2(180.0, 60.0));
        let p = armed_pos(digits_r);
        // Painted height: the laid-out label, not the font size.
        let ctx = egui::Context::default();
        ctx.run_ui(Default::default(), |_| {})
            .drop_without_applying_deltas();
        let half =
            ctx.fonts_mut(|f| {
                f.layout_no_wrap(
                    "Sleep 59:59".to_owned(),
                    FontId::monospace(ARMED_FONT),
                    egui::Color32::WHITE,
                )
            })
            .size()
            .y / 2.0;
        for text in ["  :  ", "0:07", "12:34", "-3:21", "1:02:03", "-1:02:03"] {
            let cells = widgets::lcd_digits_rect(text, digits_r);
            assert!(cells.bottom() + 1.0 <= p.y - half, "{text}");
            assert!(p.y + half <= digits_r.bottom() - 1.0, "{text}");
        }
    }

    #[test]
    fn armed_colour_differs_from_digits() {
        let t = crate::theme::Theme::winamp();
        assert_ne!(t.text_dim, t.digits);
        assert_ne!(t.text_dim, t.accent);
    }

    #[test]
    fn toggle_place_borders() {
        let at = |room| toggle_place(room, 150.0, 77.0);
        // 214 + 5 + 150 and 214 + 5 + 77.
        assert_eq!(at(369.0), TogglePlace::Words);
        assert_eq!(at(368.5), TogglePlace::Symbols);
        assert_eq!(at(296.0), TogglePlace::Symbols);
        assert_eq!(at(295.5), TogglePlace::Strip);
    }

    #[test]
    fn split_cover_takes_square_at_right() {
        let r = Rect::from_min_max(pos2(10.0, 20.0), pos2(310.0, 72.0));
        let (spec, cover) = split_cover(r, true);
        let cover = cover.unwrap();
        assert_eq!(cover.size(), vec2(52.0, 52.0));
        assert_eq!(cover.right(), r.right());
        assert_eq!(spec.right(), cover.left() - COVER_GAP);
        assert_eq!(spec.left(), r.left());
        assert_eq!(split_cover(r, false), (r, None));
        let narrow = Rect::from_min_max(pos2(10.0, 20.0), pos2(110.0, 72.0));
        assert_eq!(split_cover(narrow, true), (narrow, None));
    }

    #[test]
    fn seek_time_at_maps_fraction() {
        let bar = Rect::from_min_max(pos2(10.0, 0.0), pos2(110.0, 14.0));
        let dur = Duration::from_secs(200);
        let at = |x, bar| seek_time_at(x, bar, dur).as_secs_f32();
        assert!((at(60.0, bar) - 100.0).abs() < 1e-3);
        assert!(at(0.0, bar).abs() < 1e-3);
        assert!((at(500.0, bar) - 200.0).abs() < 1e-3);
        let flat = Rect::from_min_max(pos2(10.0, 0.0), pos2(10.0, 14.0));
        assert!(at(50.0, flat).abs() < 1e-3);
    }

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[test]
    fn time_text_stopped_is_blank() {
        for remaining in [true, false] {
            assert_eq!(
                time_text(true, remaining, secs(30), Some(secs(100)), None),
                "  :  "
            );
        }
    }

    #[test]
    fn time_text_remaining_past_one_hour() {
        let two_h = Some(secs(7200));
        assert_eq!(time_text(false, true, secs(600), two_h, None), "-1:50:00");
        assert_eq!(time_text(false, true, secs(7300), two_h, None), "-0:00");
        assert_eq!(time_text(false, false, secs(3665), two_h, None), "1:01:05");
    }

    #[test]
    fn time_text_unknown_duration() {
        assert_eq!(time_text(false, true, secs(75), None, None), "1:15");
        assert_eq!(time_text(false, true, secs(75), None, Some(0.5)), "1:15");
    }

    #[test]
    fn time_text_follows_seek_drag() {
        let d = Some(secs(200));
        assert_eq!(time_text(false, false, secs(10), d, Some(0.25)), "0:50");
        assert_eq!(time_text(false, true, secs(10), d, Some(0.25)), "-2:30");
    }

    #[test]
    fn seek_popup_rules() {
        let text = |drag, key, pos, dur| seek_popup(drag, key, secs(pos), secs(dur));
        let at = |frac, t: &str| Some((frac, t.to_string()));
        // A drag shows its target, also while the key's second runs.
        assert_eq!(text(Some(0.5), false, 10, 200), at(0.5, "1:40 / 3:20"));
        assert_eq!(text(Some(0.5), true, 10, 200), at(0.5, "1:40 / 3:20"));
        // A key shows the player's position.
        assert_eq!(text(None, true, 50, 200), at(0.25, "0:50 / 3:20"));
        // A position past the total is shown as the total.
        assert_eq!(text(None, true, 250, 200), at(1.0, "3:20 / 3:20"));
        // Neither, or no length.
        assert_eq!(text(None, false, 50, 200), None);
        assert_eq!(text(Some(0.5), false, 0, 0), None);
        assert_eq!(text(None, true, 0, 0), None);
    }

    #[test]
    fn popup_stays_inside_the_bar() {
        let bar = Rect::from_min_max(pos2(8.0, 100.0), pos2(208.0, 114.0));
        let size = vec2(80.0, 20.0);
        let left = |x| popup_rect(x, bar, size).left();
        assert_eq!(left(108.0), 68.0);
        assert_eq!(left(8.0), 8.0);
        assert_eq!(left(208.0), 128.0);
        assert_eq!(popup_rect(108.0, bar, size).bottom(), 98.0);
        assert_eq!(popup_rect(108.0, bar, size).size(), size);
        // Narrower than the box: the left edge stays at the padding.
        let narrow = Rect::from_min_max(pos2(8.0, 100.0), pos2(48.0, 114.0));
        for x in [8.0, 28.0, 48.0] {
            assert_eq!(popup_rect(x, narrow, size).left(), 8.0, "{x}");
        }
    }

    fn row(state: DownloadState) -> DownloadRow {
        DownloadRow {
            id: 1,
            url: "https://x/y".into(),
            title: None,
            state,
            keep_video: false,
            files: Vec::new(),
        }
    }

    fn running(retry: Option<&str>) -> DownloadState {
        DownloadState::Running {
            percent: None,
            stage: None,
            downloaded: None,
            total: None,
            speed: None,
            eta_secs: None,
            retry: retry.map(str::to_string),
        }
    }

    #[test]
    fn indicator_warn_only_while_retrying() {
        assert!(!indicator_warn(&[]));
        assert!(!indicator_warn(&[row(running(None))]));
        assert!(!indicator_warn(&[row(DownloadState::Failed(
            "boom".into()
        ))]));
        assert!(indicator_warn(&[row(running(Some("Retrying (1/3)")))]));
        assert!(indicator_warn(&[
            row(running(None)),
            row(running(Some("Retrying (1/3)")))
        ]));
    }

    #[test]
    fn speed_mark_text() {
        assert_eq!(speed_mark(1.0), None);
        assert_eq!(speed_mark(1.25).as_deref(), Some("1.25x"));
        assert_eq!(speed_mark(0.5).as_deref(), Some("0.50x"));
        assert_eq!(speed_mark(2.0).as_deref(), Some("2.00x"));
    }

    #[test]
    fn speed_repaint_stops_when_engine_never_publishes() {
        let wait = Duration::from_millis(50);
        assert_eq!(speed_repaint(1.0, 1.0, Duration::ZERO), None);
        assert_eq!(speed_repaint(1.0, 1.25, Duration::ZERO), Some(wait));
        assert_eq!(
            speed_repaint(1.0, 1.25, SPEED_PUBLISH_WAIT - Duration::from_millis(1)),
            Some(wait)
        );
        assert_eq!(
            speed_repaint(1.0, 1.25, SPEED_PUBLISH_WAIT),
            None,
            "a dead engine must not keep the UI repainting at 20 Hz"
        );
    }

    #[test]
    fn speed_mark_click_wins_over_digits() {
        let ctx = egui::Context::default();
        let digits_r = Rect::from_min_size(pos2(10.0, 30.0), vec2(180.0, 60.0));
        let theme = crate::theme::Theme::winamp();
        let mark = speed_pos(digits_r) + vec2(6.0, 0.0);
        let cells = widgets::lcd_digits_rect("0:07", digits_r).center();
        let frame = |events: Vec<egui::Event>| {
            let mut out = (false, false);
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(digits_r.expand(100.0)),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let digits = widgets::digits(ui, digits_r, "0:07", &theme);
                    let mark_clicked =
                        speed_mark_at(ui, speed_pos(digits_r), "1.25x", theme.accent, &theme);
                    out = (mark_clicked, digits.clicked());
                },
            )
            .drop_without_applying_deltas();
            out
        };
        let button = |pos: Pos2, pressed: bool| {
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        // Let the widget rects settle so hit testing sees them.
        for _ in 0..3 {
            frame(Vec::new());
        }
        assert!(!frame(button(mark, true)).0);
        let (mark_clicked, digits_clicked) = frame(button(mark, false));
        assert!(mark_clicked, "the speed mark takes the click");
        assert!(!digits_clicked, "the digits do not");
        assert!(!frame(button(cells, true)).0);
        let (mark_clicked, digits_clicked) = frame(button(cells, false));
        assert!(!mark_clicked, "the speed mark ignores the digit cells");
        assert!(digits_clicked, "the digits take that click");

        // The widest armed label stays clear of the speed mark in the same strip.
        let size = |text: &str| {
            ctx.fonts_mut(|f| {
                f.layout_no_wrap(
                    text.to_owned(),
                    FontId::monospace(ARMED_FONT),
                    Color32::WHITE,
                )
            })
            .size()
            .x
        };
        let mark_right = speed_pos(digits_r).x + size("0.50x");
        let armed_left = armed_pos(digits_r).x - size("STOP AFTER SLEEP 480m");
        assert!(
            mark_right < armed_left,
            "mark {mark_right} armed {armed_left}"
        );
    }

    #[test]
    fn indicator_click_wins_over_title_drag() {
        let ctx = egui::Context::default();
        let title = Rect::from_min_max(pos2(0.0, 0.0), pos2(300.0, 20.0));
        let target = pos2(140.0, 10.0);
        let run = |events: Vec<egui::Event>| {
            let mut open = false;
            ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(title.expand(100.0)),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let (_, clicked) = title_interactions(
                        ui,
                        title,
                        Some((target, "DL 42%", egui::Color32::GREEN, 1)),
                        &crate::theme::Theme::winamp(),
                    );
                    open = clicked;
                },
            )
            .drop_without_applying_deltas();
            open
        };
        let button = |pressed| {
            vec![
                egui::Event::PointerMoved(target),
                egui::Event::PointerButton {
                    pos: target,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ]
        };
        // Let the widget rects settle so hit testing sees them.
        for _ in 0..3 {
            run(Vec::new());
        }
        assert!(!run(button(true)));
        assert!(run(button(false)), "a click opens Downloads");
    }
}
