//! "File info" (Alt+3): read-only modal with the tags, format, ReplayGain and cover of one track.

use std::path::PathBuf;

use egui::{Button, Id, Modal, RichText, TextStyle, TextWrapMode, WidgetText, vec2};

use crate::app::{App, PATH_NOT_TEXT, path_text};
use crate::library::{Track, format_duration};
use crate::ui::{settings, widgets};

pub fn show(app: &mut App, ctx: &egui::Context) {
    let Some(t) = &app.ui.modals.info else {
        return;
    };
    let path = t.path.clone();
    let src_id = Id::new("info-source");
    let cached = ctx.data(|d| d.get_temp::<(PathBuf, Option<String>)>(src_id));
    let source = match cached {
        Some((p, s)) if p == path => s,
        _ => {
            let s = crate::library::tags::source_url(&path);
            ctx.data_mut(|d| d.insert_temp(src_id, (path.clone(), s.clone())));
            s
        }
    };
    let rows = rows(t, source.as_deref());
    app.ui.info_cover.sync(ctx, app.ui.info_art.as_deref());
    let theme = app.theme.clone();
    let tex = app.ui.info_cover.texture().map(|h| (h.id(), h.size_vec2()));

    // The path last copied, while the dialog is open: messages lie under it.
    let copied_id = Id::new("info-copied");
    let copied = ctx.data(|d| d.get_temp::<PathBuf>(copied_id)).as_ref() == Some(&path);

    let mut close = false;
    let mut copy = false;
    let mut open_folder = false;
    let resp = Modal::new(Id::new("info")).show(ctx, |ui| {
        let room = settings::room(ui.ctx());
        ui.set_width(460f32.min(room.x));
        widgets::title(ui, "File info");
        let area = egui::ScrollArea::vertical()
            .auto_shrink([false, true])
            .max_height(room.y)
            // Without it the body gets the height of the last frame and grows line by line.
            .min_scrolled_height(room.y);
        widgets::scroll_body(ui, &theme, area, |ui| {
            if let Some((id, s)) = tex {
                let k = (160.0 / s.x).min(160.0 / s.y);
                ui.image((id, s * k));
            }
            let grid = egui::Grid::new("info-grid")
                .num_columns(2)
                .spacing([8.0, 4.0]);
            grid.show(ui, |ui| {
                for (k, v) in &rows {
                    ui.label(RichText::new(*k).color(theme.text_dim));
                    ui.add(egui::Label::new(v.as_str()).wrap());
                    ui.end_row();
                }
            });
        });
        ui.horizontal(|ui| {
            // "Copied" is shorter; its button keeps the width, so the others do not move.
            let name = WidgetText::from("Copy path").into_galley(
                ui,
                Some(TextWrapMode::Extend),
                f32::INFINITY,
                TextStyle::Button,
            );
            let width = name.size().x + 2.0 * ui.spacing().button_padding.x;
            let text = if copied { "Copied" } else { "Copy path" };
            let button = Button::new(text).min_size(vec2(width, 0.0));
            copy = ui
                .add_enabled(path_text(&path).is_some(), button)
                .on_disabled_hover_text(PATH_NOT_TEXT)
                .clicked();
            if ui.button("Open folder").clicked() {
                open_folder = true;
                close = true;
            }
            if ui.button("Close").clicked() {
                close = true;
            }
        });
    });
    if copy && app.copy_path(ctx, &path) {
        ctx.data_mut(|d| d.insert_temp(copied_id, path.clone()));
        ctx.request_repaint();
    }
    if open_folder {
        app.open_folder(&path);
    }
    if close || resp.should_close() {
        app.close_info();
        ctx.data_mut(|d| {
            d.remove::<(PathBuf, Option<String>)>(src_id);
            d.remove::<PathBuf>(copied_id);
        });
        app.ui.info_cover.sync(ctx, None);
    }
}

fn db(v: Option<f32>) -> Option<String> {
    v.map(|v| format!("{v:+.2} dB"))
}

/// Label and value of every known field of `t`, in display order.
pub(crate) fn rows(t: &Track, source: Option<&str>) -> Vec<(&'static str, String)> {
    let mut out: Vec<(&'static str, String)> = vec![("Path", t.path.display().to_string())];
    let mut push = |k: &'static str, v: Option<String>| {
        if let Some(v) = v.filter(|v| !v.trim().is_empty()) {
            out.push((k, v));
        }
    };
    let text = |s: &Option<String>| s.clone();
    let num = |n: Option<u32>| n.map(|n| n.to_string());
    push("Source", source.map(String::from));
    push("Title", text(&t.title));
    push("Artist", text(&t.artist));
    push("Album", text(&t.album));
    push("Album artist", text(&t.album_artist));
    push("Track", num(t.track_no));
    push("Disc", num(t.disc_no));
    push("Year", num(t.year));
    push("Genre", text(&t.genre));
    push("Duration", t.duration().map(format_duration));
    push(
        "Format",
        t.path
            .extension()
            .map(|e| e.to_string_lossy().to_uppercase()),
    );
    push("Bitrate", t.bitrate.map(|n| format!("{n} kbps")));
    push("Sample rate", t.sample_rate.map(|n| format!("{n} Hz")));
    push(
        "Channels",
        t.channels.map(|n| match n {
            1 => "mono".to_string(),
            2 => "stereo".to_string(),
            n => n.to_string(),
        }),
    );
    push(
        "Size",
        (t.size > 0).then(|| format!("{:.1} MiB", t.size as f64 / 1_048_576.0)),
    );
    let measured = !t.replay_gain.has_gain() && t.measured.has_gain();
    let g = if measured {
        &t.measured
    } else {
        &t.replay_gain
    };
    let mark = |v: Option<String>| v.map(|v| if measured { v + " (measured)" } else { v });
    if g.track_gain_db.is_none()
        && g.track_peak.is_none()
        && g.album_gain_db.is_none()
        && g.album_peak.is_none()
    {
        push("ReplayGain", Some("none".to_string()));
    } else {
        push("Track gain", mark(db(g.track_gain_db)));
        push("Track peak", mark(g.track_peak.map(|v| format!("{v:.6}"))));
        push("Album gain", mark(db(g.album_gain_db)));
        push("Album peak", mark(g.album_peak.map(|v| format!("{v:.6}"))));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::ReplayGain;

    fn get<'a>(r: &'a [(&'static str, String)], k: &str) -> Option<&'a str> {
        r.iter().find(|(n, _)| *n == k).map(|(_, v)| v.as_str())
    }

    #[test]
    fn bare_track() {
        let r = rows(&Track::from_path("/m/a.flac".into()), None);
        let want: Vec<(&str, String)> = vec![
            ("Path", "/m/a.flac".into()),
            ("Format", "FLAC".into()),
            ("ReplayGain", "none".into()),
        ];
        assert_eq!(r, want);
    }

    #[test]
    fn full_track() {
        let t = Track {
            path: "/m/a.flac".into(),
            size: 3 * 1_048_576,
            title: Some("T".into()),
            artist: Some("A".into()),
            duration_ms: Some(61_000),
            bitrate: Some(320),
            sample_rate: Some(44100),
            channels: Some(2),
            replay_gain: ReplayGain {
                track_gain_db: Some(-6.54),
                track_peak: Some(0.988),
                album_gain_db: None,
                album_peak: None,
            },
            ..Default::default()
        };
        let r = rows(&t, None);
        assert_eq!(get(&r, "Channels"), Some("stereo"));
        assert_eq!(get(&r, "Bitrate"), Some("320 kbps"));
        assert_eq!(get(&r, "Sample rate"), Some("44100 Hz"));
        assert_eq!(get(&r, "Size"), Some("3.0 MiB"));
        assert_eq!(get(&r, "Track gain"), Some("-6.54 dB"));
        assert_eq!(get(&r, "Track peak"), Some("0.988000"));
        assert_eq!(get(&r, "Duration"), Some("1:01"));
        assert_eq!(get(&r, "ReplayGain"), None);
        assert_eq!(get(&r, "Album gain"), None);
    }

    #[test]
    fn blank_title_omitted() {
        let t = Track {
            title: Some("  ".into()),
            ..Track::from_path("/m/a.mp3".into())
        };
        assert_eq!(get(&rows(&t, None), "Title"), None);
    }

    #[test]
    fn source_row_after_path() {
        let r = rows(&Track::from_path("/m/a.mp3".into()), Some("https://x/y"));
        assert_eq!(r[1], ("Source", "https://x/y".to_string()));
    }

    #[test]
    fn blank_source_omitted() {
        let r = rows(&Track::from_path("/m/a.mp3".into()), Some("  "));
        assert_eq!(get(&r, "Source"), None);
    }

    #[test]
    fn measured_gain_is_marked() {
        let rg = |track: Option<f32>, peak: Option<f32>| ReplayGain {
            track_gain_db: track,
            track_peak: peak,
            ..Default::default()
        };
        let gain_rows = |file: ReplayGain, measured: ReplayGain| -> Vec<(&'static str, String)> {
            let t = Track {
                replay_gain: file,
                measured,
                ..Track::from_path("/m/a.flac".into())
            };
            rows(&t, None).split_off(2)
        };
        let measured = ReplayGain {
            track_gain_db: Some(-6.54),
            track_peak: Some(0.988),
            album_gain_db: Some(-7.0),
            album_peak: Some(0.999),
        };
        let none = ReplayGain::default();
        let row = |k: &'static str, v: &str| (k, v.to_string());

        assert_eq!(
            gain_rows(none, measured),
            [
                row("Track gain", "-6.54 dB (measured)"),
                row("Track peak", "0.988000 (measured)"),
                row("Album gain", "-7.00 dB (measured)"),
                row("Album peak", "0.999000 (measured)"),
            ]
        );
        assert_eq!(
            gain_rows(rg(Some(-1.0), None), measured),
            [row("Track gain", "-1.00 dB")]
        );
        assert_eq!(
            gain_rows(rg(None, Some(0.5)), none),
            [row("Track peak", "0.500000")]
        );
        assert_eq!(gain_rows(rg(None, Some(0.5)), measured).len(), 4);
        assert_eq!(
            gain_rows(rg(None, Some(0.5)), measured)[1],
            row("Track peak", "0.988000 (measured)")
        );
        assert_eq!(
            gain_rows(none, rg(None, Some(0.5))),
            [row("ReplayGain", "none")]
        );
    }
}
