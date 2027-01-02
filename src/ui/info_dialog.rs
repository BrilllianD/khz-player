//! "File info" (Alt+3): modal with the tags, format, ReplayGain and cover of one track; "Edit"
//! turns seven of the tags into fields.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;

use egui::{Button, Id, Key, RichText, TextEdit, TextStyle, TextWrapMode, WidgetText, vec2};

use crate::app::{App, PATH_NOT_TEXT, TagReport, TagRunId, path_text};
use crate::job::{self, Job, Poll, Terminal};
use crate::library::tag_write::{self, TagEdit, TagText};
use crate::library::{Meta, Track, format_duration, tags};
use crate::ui::{dialog_frame, widgets};

/// The labels of the rows that "Edit" turns into fields, in the order of `InfoEdit`.
const FIELDS: [&str; 7] = [
    "Title",
    "Artist",
    "Album",
    "Album artist",
    "Track",
    "Year",
    "Genre",
];

const CANNOT_FIND: &str = "The file cannot be found";
const READ_FAILED: &str = "The file could not be read";

/// What the file of the dialog tells. Belongs to one opening: dropped with it, its job too.
#[derive(Default)]
pub(crate) struct InfoFile {
    /// The question that is not answered yet, and whether "Edit" asked it.
    job: Option<(bool, Job<Answer>)>,
    source: Option<String>,
    /// Why "Edit" is off.
    refusal: Option<String>,
    /// Why the last "Edit" opened no fields.
    failed: Option<&'static str>,
}

/// One per job, so each is terminal.
enum Answer {
    Opened {
        source: Option<String>,
        refusal: Option<String>,
    },
    Fields(Box<Track>),
    /// The read panicked.
    Broken,
}

impl Terminal for Answer {
    fn is_terminal(&self) -> bool {
        true
    }
}

impl InfoFile {
    /// Takes the answer of the pending question, if it came. Returns the fields to open.
    fn poll(&mut self) -> Option<InfoEdit> {
        let (asked_edit, job) = self.job.as_mut()?;
        let asked_edit = *asked_edit;
        let mut fields = None;
        let mut ended = false;
        for item in job.poll() {
            match item {
                Poll::Event(Answer::Opened { source, refusal }) => {
                    self.source = source;
                    self.refusal = refusal;
                    ended = true;
                }
                Poll::Event(Answer::Fields(t)) => {
                    if t.meta == Meta::Missing {
                        self.failed = Some(CANNOT_FIND);
                    } else {
                        self.failed = None;
                        fields = Some(InfoEdit::new(&t));
                    }
                    ended = true;
                }
                Poll::Event(Answer::Broken) | Poll::Lost => {
                    if asked_edit {
                        self.failed = Some(READ_FAILED);
                    } else {
                        self.refusal = Some(READ_FAILED.to_string());
                    }
                    ended = true;
                }
            }
        }
        if ended {
            self.job = None;
        }
        fields
    }
}

/// The fields of the dialog, while they are open.
#[derive(Debug, Default)]
pub struct InfoEdit {
    /// What the file held when the fields were opened.
    start: [String; 7],
    text: [String; 7],
    /// Why the last save did not write.
    error: Option<String>,
    /// The run of the save that waits or runs.
    saving: Option<TagRunId>,
    /// The title field still has to take the focus.
    focus: bool,
}

impl InfoEdit {
    fn new(t: &Track) -> Self {
        let text = |s: &Option<String>| s.clone().unwrap_or_default();
        let num = |n: Option<u32>| n.map(|n| n.to_string()).unwrap_or_default();
        let start = [
            text(&t.title),
            text(&t.artist),
            text(&t.album),
            text(&t.album_artist),
            num(t.track_no),
            num(t.year),
            text(&t.genre),
        ];
        Self {
            text: start.clone(),
            start,
            focus: true,
            ..Default::default()
        }
    }

    pub(crate) fn saving(&self) -> Option<TagRunId> {
        self.saving
    }

    /// The line above the buttons, and whether it is a failure.
    fn message(&self) -> Option<(String, bool)> {
        if self.saving.is_some() {
            return Some(("Saving…".to_string(), false));
        }
        let invalid = edit_of(&self.start, &self.text).err().map(String::from);
        invalid.or_else(|| self.error.clone()).map(|m| (m, true))
    }
}

/// What the typed texts ask for: only a field whose text differs from the one at the start is
/// changed, spaces around it aside; an emptied one is cleared.
fn edit_of(start: &[String; 7], text: &[String; 7]) -> Result<TagEdit, &'static str> {
    // Only a changed field is sent: that rule belongs to File info.
    let changed = |i: usize| {
        let new = text[i].trim();
        (new != start[i].trim()).then_some(new)
    };
    TagText {
        title: changed(0),
        artist: changed(1),
        album: changed(2),
        album_artist: changed(3),
        track_no: changed(4),
        year: changed(5),
        genre: changed(6),
    }
    .edit()
}

/// Why a run of one file did not write it; `None` if it did.
fn not_saved(report: TagReport) -> Option<String> {
    let failed = report.failed.into_iter().next().map(|(_, why)| why);
    failed.or_else(|| (report.not_tried > 0).then(|| "Not saved".to_string()))
}

/// Ends a save that has its report: closes the fields, or gives them back with the reason.
fn finish_save(app: &mut App) {
    let edit = app.ui.modals.info_edit.as_ref();
    let Some(id) = edit.and_then(InfoEdit::saving) else {
        return;
    };
    let Some(report) = app.take_tag_report(id) else {
        return;
    };
    match (not_saved(report), &mut app.ui.modals.info_edit) {
        (Some(why), Some(edit)) => {
            edit.saving = None;
            edit.error = Some(why);
        }
        _ => app.ui.modals.info_edit = None,
    }
}

/// A row for each field, also for an empty one, at its place among the other rows.
fn add_fields(rows: &mut Vec<(&'static str, String)>) {
    const ORDER: [&str; 10] = [
        "Path",
        "Source",
        "Title",
        "Artist",
        "Album",
        "Album artist",
        "Track",
        "Disc",
        "Year",
        "Genre",
    ];
    for field in FIELDS {
        if !rows.iter().any(|(k, _)| *k == field) {
            rows.push((field, String::new()));
        }
    }
    rows.sort_by_key(|(k, _)| ORDER.iter().position(|o| o == k).unwrap_or(ORDER.len()));
}

pub fn show(app: &mut App, ctx: &egui::Context) {
    if app.ui.modals.info.is_none() {
        return;
    }
    finish_save(app);
    let Some(t) = &app.ui.modals.info else {
        return;
    };
    let path = t.path.clone();
    if app.ui.modals.info_file.is_none() {
        let p = path.clone();
        let job = job::spawn("info-read", ctx.clone(), move |sink, _| {
            let answer = catch_unwind(AssertUnwindSafe(|| {
                let refusal = tag_write::supported(&p).err().map(|e| e.to_string());
                Answer::Opened {
                    source: tags::source_url(&p),
                    refusal,
                }
            }))
            .unwrap_or(Answer::Broken);
            sink.send(answer);
        });
        // A thread that did not start sends no repaint of its own.
        ctx.request_repaint();
        app.ui.modals.info_file = Some(InfoFile {
            job: Some((false, job)),
            ..Default::default()
        });
    }
    if let Some(edit) = app.ui.modals.info_file.as_mut().and_then(InfoFile::poll) {
        app.ui.modals.info_edit = Some(edit);
    }
    let (source, refusal, failed, pending) = match &app.ui.modals.info_file {
        Some(f) => (
            f.source.clone(),
            f.refusal.clone(),
            f.failed,
            f.job.is_some(),
        ),
        None => (None, None, None, false),
    };
    let ready = refusal.is_none() && !pending;
    let mut rows = rows(t, source.as_deref());
    app.ui.info_cover.sync(ctx, app.ui.info_art.as_deref());
    let theme = app.theme.clone();
    let tex = app.ui.info_cover.texture().map(|h| (h.id(), h.size_vec2()));

    // The path last copied, while the dialog is open.
    let copied_id = Id::new("info-copied");
    let copied = ctx.data(|d| d.get_temp::<PathBuf>(copied_id)).as_ref() == Some(&path);

    let mut edit = app.ui.modals.info_edit.take();
    if edit.is_some() {
        add_fields(&mut rows);
    }

    let mut close = false;
    let mut copy = false;
    let mut open_folder = false;
    let mut start_edit = false;
    let mut save = false;
    let mut cancel = false;
    let resp = dialog_frame::modal(ctx, "info", 460.0, "File info", |ui| {
        let room = dialog_frame::room(ui.ctx());
        let message = |edit: &Option<InfoEdit>| match edit {
            Some(edit) => edit.message(),
            None => failed.map(|why| (why.to_string(), true)),
        };
        // The message takes its lines from the body, so that the buttons stay in the window.
        // A long one scrolls in a part of the room.
        let limit = room.y / 2.0;
        let taken = message(&edit).map_or(0.0, |(text, _)| {
            let galley = WidgetText::from(text).into_galley(
                ui,
                Some(TextWrapMode::Wrap),
                ui.available_width(),
                TextStyle::Body,
            );
            galley.size().y.min(limit) + ui.spacing().item_spacing.y
        });
        let height = room.y - taken;
        let area = dialog_frame::body(height);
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
                    let field = FIELDS.iter().position(|f| f == k);
                    match (&mut edit, field) {
                        (Some(e), Some(i)) => {
                            let input = TextEdit::singleline(&mut e.text[i])
                                .desired_width(f32::INFINITY)
                                .id(Id::new(("info-edit", i)));
                            let resp = ui.add_enabled(e.saving.is_none(), input);
                            if i == 0 && e.focus {
                                resp.request_focus();
                                e.focus = false;
                            }
                            save |= resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                        }
                        _ => {
                            ui.add(egui::Label::new(v.as_str()).wrap());
                        }
                    }
                    ui.end_row();
                }
            });
        });
        if let Some((text, failure)) = message(&edit) {
            let color = if failure { theme.warn } else { theme.text_dim };
            dialog_frame::body(limit)
                .id_salt("info-message")
                .show(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(text).color(color)).wrap());
                });
        }
        ui.horizontal(|ui| {
            if let Some(e) = &edit {
                let can = e.saving.is_none() && edit_of(&e.start, &e.text).is_ok();
                save |= ui.add_enabled(can, Button::new("Save")).clicked();
                cancel |= ui.button("Cancel").clicked();
                return;
            }
            let button = ui.add_enabled(ready, Button::new("Edit"));
            start_edit = if ready {
                button.clicked()
            } else {
                button
                    .on_disabled_hover_text(refusal.as_deref().unwrap_or("Reading the file…"))
                    .clicked()
            };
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
    // Escape, or a click beside the window. Fields are left by Escape only, and a click beside
    // them does nothing.
    let dismissed = resp.should_close();
    if edit.is_none() {
        close |= dismissed;
    } else {
        cancel |= dismissed && !resp.backdrop_response.clicked();
    }
    if let Some(e) = &mut edit {
        if cancel {
            if let Some(id) = e.saving {
                app.cancel_tag_run(id);
                ctx.request_repaint();
            } else {
                edit = None;
            }
        } else if save && e.saving.is_none() {
            match edit_of(&e.start, &e.text) {
                Ok(changes) if changes.is_empty() => edit = None,
                Ok(changes) => {
                    e.saving = app.write_tags(vec![path.clone()], changes);
                    e.error = None;
                    ctx.request_repaint();
                }
                Err(_) => {}
            }
        }
    }
    if start_edit {
        let p = path.clone();
        let job = job::spawn("info-read", ctx.clone(), move |sink, _| {
            let answer = catch_unwind(AssertUnwindSafe(|| {
                Answer::Fields(Box::new(tags::read(&p)))
            }))
            .unwrap_or(Answer::Broken);
            sink.send(answer);
        });
        // A thread that did not start sends no repaint of its own.
        ctx.request_repaint();
        if let Some(file) = app.ui.modals.info_file.as_mut() {
            file.job = Some((true, job));
        }
    }
    app.ui.modals.info_edit = edit;
    if copy && app.copy_path(ctx, &path) {
        ctx.data_mut(|d| d.insert_temp(copied_id, path.clone()));
        ctx.request_repaint();
    }
    if open_folder {
        app.open_folder(&path);
    }
    if close {
        app.close_info();
        ctx.data_mut(|d| d.remove::<PathBuf>(copied_id));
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
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use egui::{Event, Modifiers, PointerButton, Pos2, Rect, pos2};

    use super::*;
    use crate::config::{Config, test_dir};
    use crate::library::ReplayGain;
    use crate::library::scanner::{ScanRequest, tests::write_wav};
    use crate::library::tag_write::Change;
    use crate::shortcuts::Action;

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

    fn texts_of(values: [&str; 7]) -> [String; 7] {
        values.map(String::from)
    }

    #[test]
    fn only_changed_fields_are_sent() {
        let start = texts_of(["Песня", "A", "B", "C", "3", "2001", ""]);
        let with = |i: usize, value: &str| {
            let mut text = start.clone();
            text[i] = value.to_string();
            edit_of(&start, &text)
        };
        let keep = TagEdit::default;
        let set = |v: &str| Change::Set(v.to_string());

        assert_eq!(edit_of(&start, &start), Ok(keep()));
        // Spaces around are no change, and an empty field left empty is not sent.
        for (i, value) in [(0, "  Песня "), (4, " 3 "), (6, ""), (6, "   ")] {
            assert_eq!(with(i, value), Ok(keep()), "{i} {value:?}");
        }
        let one = [
            (
                0,
                " Новая ",
                TagEdit {
                    title: set("Новая"),
                    ..keep()
                },
            ),
            (
                1,
                "X",
                TagEdit {
                    artist: set("X"),
                    ..keep()
                },
            ),
            (
                2,
                "X",
                TagEdit {
                    album: set("X"),
                    ..keep()
                },
            ),
            (
                3,
                "X",
                TagEdit {
                    album_artist: set("X"),
                    ..keep()
                },
            ),
            (
                4,
                "65535",
                TagEdit {
                    track_no: Change::Set(65535),
                    ..keep()
                },
            ),
            (
                4,
                "1",
                TagEdit {
                    track_no: Change::Set(1),
                    ..keep()
                },
            ),
            (
                5,
                "9999",
                TagEdit {
                    year: Change::Set(9999),
                    ..keep()
                },
            ),
            (
                5,
                "1",
                TagEdit {
                    year: Change::Set(1),
                    ..keep()
                },
            ),
            (
                6,
                "Jazz",
                TagEdit {
                    genre: set("Jazz"),
                    ..keep()
                },
            ),
            (
                0,
                "",
                TagEdit {
                    title: Change::Clear,
                    ..keep()
                },
            ),
            (
                2,
                "  ",
                TagEdit {
                    album: Change::Clear,
                    ..keep()
                },
            ),
            (
                4,
                "",
                TagEdit {
                    track_no: Change::Clear,
                    ..keep()
                },
            ),
            (
                5,
                " ",
                TagEdit {
                    year: Change::Clear,
                    ..keep()
                },
            ),
        ];
        for (i, value, want) in one {
            assert_eq!(with(i, value), Ok(want), "{i} {value:?}");
        }
        for value in ["0", "10000", "20x3", "-1"] {
            let why = Err("Year must be a number from 1 to 9999");
            assert_eq!(with(5, value), why, "{value}");
        }
        for value in ["0", "65536"] {
            let why = Err("Track must be a number from 1 to 65535");
            assert_eq!(with(4, value), why, "{value}");
        }
        // An odd value that was there and is left alone does not stop the others.
        let odd = texts_of(["T", "", "", "", "0", "0", ""]);
        let mut text = odd.clone();
        text[0] = "U".to_string();
        let want = TagEdit {
            title: set("U"),
            ..keep()
        };
        assert_eq!(edit_of(&odd, &text), Ok(want));
    }

    const SIZE: egui::Vec2 = vec2(900.0, 800.0);

    /// The dialog over one WAV of its own, driven as `App` drives it: the job, the keys, the UI.
    struct Rig {
        /// The window.
        size: egui::Vec2,
        app: App,
        ctx: egui::Context,
        root: PathBuf,
        file: PathBuf,
        /// What the player's keys did.
        actions: Vec<Action>,
        /// True while a read of the file is held on a pipe: `settle` does not wait for it.
        held: bool,
    }

    impl Rig {
        fn new(test: &str) -> Self {
            let root = test_dir(&format!("info-edit-{test}"));
            let folder = root.join("music");
            std::fs::create_dir(&folder).unwrap();
            let file = folder.join("a.wav");
            write_wav(&file, 4410);
            let written = tag_write::write(
                &file,
                &TagEdit {
                    title: Change::Set("Title one".into()),
                    artist: Change::Set("Artist one".into()),
                    ..Default::default()
                },
            )
            .unwrap();
            Self::over(root, written.track)
        }

        /// The dialog over `track`, whose folder is in `root` or is `root`.
        fn over(root: PathBuf, track: Track) -> Self {
            let file = track.path.clone();
            let cfg = Config {
                library_roots: vec![file.parent().unwrap().to_path_buf()],
                ..Config::default()
            };
            let (mut app, _ports) = App::for_test(cfg, None);
            app.db_path = root.join("library.db");
            let ctx = egui::Context::default();
            app.theme.apply(&ctx);
            app.open_info(track);
            let mut rig = Self {
                size: SIZE,
                app,
                ctx,
                root,
                file,
                actions: Vec::new(),
                held: false,
            };
            rig.settle();
            rig
        }

        /// One frame; the texts it painted.
        fn frame(&mut self, events: Vec<Event>) -> Vec<(String, Rect)> {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
                events,
                ..Default::default()
            };
            let (app, actions) = (&mut self.app, &mut self.actions);
            let out = self.ctx.run_ui(input, |ui| {
                app.handle_tag_events();
                actions.extend(app.frame_keys(ui.ctx()));
                show(app, ui.ctx());
            });
            let texts = out
                .shapes
                .iter()
                .filter_map(|c| match &c.shape {
                    egui::Shape::Text(t) => Some((
                        t.galley.text().to_owned(),
                        t.galley.rect.translate(t.pos.to_vec2()),
                    )),
                    _ => None,
                })
                .collect();
            out.drop_without_applying_deltas();
            texts
        }

        fn settle(&mut self) -> Vec<(String, Rect)> {
            // One frame first: a new opening sets its job in `show`, and the loop must see it.
            self.frame(Vec::new());
            let start = Instant::now();
            while !self.held
                && self
                    .app
                    .ui
                    .modals
                    .info_file
                    .as_ref()
                    .is_some_and(|f| f.job.is_some())
            {
                assert!(
                    start.elapsed() < Duration::from_secs(10),
                    "the read job goes on"
                );
                self.frame(Vec::new());
                std::thread::sleep(Duration::from_millis(1));
            }
            for _ in 0..3 {
                self.frame(Vec::new());
            }
            self.frame(Vec::new())
        }

        fn shows(&mut self, text: &str) -> bool {
            self.settle().iter().any(|(t, _)| t == text)
        }

        fn click_at(&mut self, pos: Pos2) {
            let button = |pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            self.frame(vec![Event::PointerMoved(pos)]);
            self.frame(vec![button(true)]);
            self.frame(vec![button(false)]);
            self.settle();
        }

        #[track_caller]
        fn click(&mut self, name: &str) {
            let found = self.settle();
            let rect = found.iter().find(|(t, _)| t == name);
            let pos = rect.unwrap_or_else(|| panic!("no {name:?}: {found:?}")).1;
            self.click_at(pos.center());
        }

        fn key(&mut self, key: Key, modifiers: Modifiers) {
            let event = |pressed| Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers,
            };
            self.frame(vec![event(true)]);
            self.frame(vec![event(false)]);
        }

        #[track_caller]
        fn field(&self, i: usize) -> egui::Response {
            let id = Id::new(("info-edit", i));
            self.ctx.read_response(id).expect("the field")
        }

        /// Replaces the text of field `i` by typing.
        #[track_caller]
        fn type_into(&mut self, i: usize, text: &str) {
            let at = self.field(i).rect.center();
            self.click_at(at);
            self.key(Key::A, Modifiers::COMMAND);
            if text.is_empty() {
                self.key(Key::Delete, Modifiers::NONE);
            } else {
                self.frame(vec![Event::Text(text.into())]);
            }
            self.settle();
        }

        #[track_caller]
        fn edit(&self) -> &InfoEdit {
            let edit = self.app.ui.modals.info_edit.as_ref();
            edit.expect("the fields are open")
        }

        /// Frames until no save is pending.
        #[track_caller]
        fn wait(&mut self) {
            let start = Instant::now();
            while self
                .app
                .ui
                .modals
                .info_edit
                .as_ref()
                .is_some_and(|e| e.saving.is_some())
            {
                assert!(start.elapsed() < Duration::from_secs(10), "the save hangs");
                self.frame(Vec::new());
                std::thread::sleep(Duration::from_millis(1));
            }
            self.settle();
        }

        /// The bytes, the time of the last change and the inode.
        fn state(&self) -> (Vec<u8>, i64, i64, u64) {
            state(&self.file)
        }

        fn open(&self) -> bool {
            self.app.ui.modals.info.is_some()
        }
    }

    fn state(path: &Path) -> (Vec<u8>, i64, i64, u64) {
        let m = std::fs::metadata(path).unwrap();
        let bytes = std::fs::read(path).unwrap();
        (bytes, m.mtime(), m.mtime_nsec(), m.ino())
    }

    /// A pipe held blocked: a helper thread waits for the go, then opens the pipe for reading
    /// and writing every 10 ms until the test is done. Dropping it always joins the helper.
    struct PipeHold {
        start: Option<mpsc::Sender<()>>,
        stop: Arc<AtomicBool>,
        released: Arc<AtomicBool>,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    impl PipeHold {
        fn new(pipe: &Path) -> Self {
            let (tx, rx) = mpsc::channel::<()>();
            let stop = Arc::new(AtomicBool::new(false));
            let released = Arc::new(AtomicBool::new(false));
            let path = pipe.to_path_buf();
            let stop_thread = Arc::clone(&stop);
            let released_thread = Arc::clone(&released);
            let thread = std::thread::spawn(move || {
                let _ = rx.recv_timeout(Duration::from_secs(10));
                released_thread.store(true, Ordering::SeqCst);
                loop {
                    drop(
                        std::fs::OpenOptions::new()
                            .read(true)
                            .write(true)
                            .open(&path),
                    );
                    if stop_thread.load(Ordering::SeqCst) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            });
            Self {
                start: Some(tx),
                stop,
                released,
                thread: Some(thread),
            }
        }

        fn release(&mut self) {
            if let Some(tx) = self.start.take() {
                let _ = tx.send(());
            }
        }

        fn released(&self) -> bool {
            self.released.load(Ordering::SeqCst)
        }
    }

    impl Drop for PipeHold {
        fn drop(&mut self) {
            self.release();
            self.stop.store(true, Ordering::SeqCst);
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    /// Makes a pipe at `path`; false when `mkfifo` is not there.
    fn mkfifo(path: &Path) -> bool {
        std::process::Command::new("mkfifo")
            .arg(path)
            .status()
            .is_ok_and(|s| s.success())
    }

    #[test]
    fn a_saved_field_is_written_and_the_next_edit_starts_from_it() {
        let mut rig = Rig::new("save");
        rig.click("Edit");
        assert_eq!(rig.edit().text[0], "Title one");
        assert!(rig.field(0).has_focus(), "the title has the focus");
        for button in ["Edit", "Copy path", "Open folder", "Close"] {
            assert!(!rig.shows(button), "{button}");
        }
        for i in 0..7 {
            let rect = rig.field(i).rect;
            assert!(
                rect.width() > 100.0 && rect.width() < 460.0,
                "{i}: {rect:?}"
            );
        }

        rig.type_into(1, "Исполнитель");
        rig.click("Save");
        rig.wait();
        assert!(rig.app.ui.modals.info_edit.is_none() && rig.open());
        let file = tags::read(&rig.file);
        assert_eq!(file.artist.as_deref(), Some("Исполнитель"));
        assert_eq!(file.title.as_deref(), Some("Title one"));
        assert!(rig.shows("Исполнитель"));

        // Enter in a field saves too.
        rig.click("Edit");
        assert_eq!(rig.edit().text[1], "Исполнитель");
        rig.type_into(5, "1999");
        rig.key(Key::Enter, Modifiers::NONE);
        rig.wait();
        assert!(rig.app.ui.modals.info_edit.is_none());
        let file = tags::read(&rig.file);
        assert_eq!(file.year, Some(1999));
        assert_eq!(file.artist.as_deref(), Some("Исполнитель"));
    }

    #[test]
    fn a_save_without_a_change_writes_nothing() {
        let mut rig = Rig::new("unchanged");
        let before = rig.state();
        rig.click("Edit");
        rig.click("Save");
        assert!(rig.app.ui.modals.info_edit.is_none() && rig.open());
        assert_eq!(rig.app.tag_runs_asked(), 0);
        assert!(rig.state() == before);
    }

    #[test]
    fn the_fields_show_the_file_and_not_the_row() {
        let mut rig = Rig::new("stale");
        let row = Track {
            title: Some("An old title".into()),
            ..Track::from_path(rig.file.clone())
        };
        rig.app.open_info(row);
        let before = rig.state();
        rig.click("Edit");
        assert_eq!(rig.edit().text[0], "Title one");
        assert_eq!(rig.edit().text[1], "Artist one");
        rig.click("Save");
        rig.wait();
        assert!(rig.state() == before, "an unchanged field was written");
    }

    #[test]
    fn escape_and_cancel_leave_the_fields_without_writing() {
        let mut rig = Rig::new("escape");
        let before = rig.state();
        rig.click("Edit");
        rig.type_into(0, "Typed");
        // A click beside the window does nothing.
        rig.click_at(pos2(5.0, 5.0));
        assert!(rig.open());
        assert_eq!(rig.edit().text[0], "Typed");

        let at = rig.field(0).rect.center();
        rig.click_at(at);
        rig.key(Key::Escape, Modifiers::NONE);
        rig.settle();
        assert!(rig.open(), "one Esc closed the dialog");
        assert!(rig.app.ui.modals.info_edit.is_none());
        assert_eq!(rig.actions, []);
        assert!(rig.shows("Title one") && !rig.shows("Typed"));

        rig.click("Edit");
        assert_eq!(rig.edit().text[0], "Title one");
        rig.type_into(0, "Typed again");
        rig.click("Cancel");
        assert!(rig.open() && rig.app.ui.modals.info_edit.is_none());
        assert!(rig.state() == before);

        rig.key(Key::Escape, Modifiers::NONE);
        assert!(!rig.open(), "Esc closes the read-only view");
    }

    #[test]
    fn a_failed_save_shows_why_and_keeps_the_text() {
        let mut rig = Rig::new("read-only");
        let before = rig.state();
        let folder = rig.file.parent().unwrap().to_path_buf();
        rig.click("Edit");
        rig.type_into(0, "Typed");
        let mode = |m| std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(m));
        mode(0o555).unwrap();
        rig.click("Save");
        rig.wait();
        mode(0o755).unwrap();
        assert!(rig.shows("the folder of the file is not writable"));
        assert_eq!(rig.edit().text[0], "Typed");
        assert!(rig.field(0).enabled());
        assert!(rig.state() == before);

        rig.click("Save");
        rig.wait();
        assert_eq!(tags::read(&rig.file).title.as_deref(), Some("Typed"));
    }

    #[test]
    fn a_save_takes_no_report_but_its_own() {
        let mut rig = Rig::new("own-report");
        rig.click("Edit");
        rig.type_into(0, "Typed");
        let gone = rig.root.join("gone.wav");
        let title = TagEdit {
            title: Change::Set("Other".into()),
            ..Default::default()
        };
        let other = rig.app.write_tags(vec![gone], title).unwrap();
        rig.click("Save");
        rig.wait();
        assert!(rig.app.ui.modals.info_edit.is_none(), "an error is shown");
        assert_eq!(tags::read(&rig.file).title.as_deref(), Some("Typed"));
        let report = rig.app.take_tag_report(other).expect("left alone");
        assert_eq!((report.written, report.failed.len()), (0, 1));
    }

    #[test]
    fn a_save_whose_dialog_opens_anew_leaves_no_report() {
        let mut rig = Rig::new("reopened");
        rig.click("Edit");
        rig.type_into(0, "Typed");
        // Its events are never taken, so the write waits for it.
        rig.app
            .request_scan(ScanRequest::Full { force: false }, true);
        rig.click("Save");
        let id = rig.edit().saving.expect("a run");
        let track = rig.app.ui.modals.info.clone().unwrap();
        rig.app.open_info(track);
        rig.app.cancel_tag_run(id);
        assert_eq!(rig.app.take_tag_report(id), None);
    }

    #[test]
    fn a_save_that_waits_can_be_cancelled() {
        for by_key in [true, false] {
            let mut rig = Rig::new(&format!("waits-{by_key}"));
            let before = rig.state();
            rig.click("Edit");
            rig.type_into(0, "Typed");
            // Its events are never taken, so the write waits for it.
            rig.app
                .request_scan(ScanRequest::Full { force: false }, true);
            rig.click("Save");
            let id = rig.edit().saving.expect("a run");
            assert_eq!(rig.app.tag_run(id), Some((0, 1)));
            assert!(rig.shows("Saving…"));
            assert!(!rig.field(0).enabled());
            rig.click("Save");
            assert_eq!(rig.edit().saving, Some(id));
            assert_eq!(rig.app.tag_run(id), Some((0, 1)));

            if by_key {
                rig.key(Key::Escape, Modifiers::NONE);
            } else {
                rig.click("Cancel");
            }
            rig.wait();
            assert_eq!(rig.app.tag_run(id), None);
            assert!(rig.shows("Not saved") && rig.open());
            assert_eq!(rig.edit().text[0], "Typed");
            assert!(rig.field(0).enabled());
            assert!(rig.state() == before);
        }
    }

    #[test]
    fn a_number_out_of_range_cannot_be_saved() {
        let mut rig = Rig::new("number");
        let before = rig.state();
        rig.click("Edit");
        rig.type_into(5, "20x3");
        assert!(rig.shows("Year must be a number from 1 to 9999"));
        rig.click("Save");
        rig.key(Key::Enter, Modifiers::NONE);
        let at = rig.field(5).rect.center();
        rig.click_at(at);
        rig.key(Key::Enter, Modifiers::NONE);
        assert_eq!(rig.app.tag_runs_asked(), 0);
        assert_eq!(rig.edit().text[5], "20x3");
        rig.type_into(5, "");
        rig.type_into(4, "65536");
        assert!(rig.shows("Track must be a number from 1 to 65535"));
        assert!(rig.state() == before);
    }

    #[test]
    fn a_file_that_is_gone_at_edit_opens_no_fields() {
        let mut rig = Rig::new("gone");
        std::fs::remove_file(&rig.file).unwrap();
        rig.click("Edit");
        assert!(rig.app.ui.modals.info_edit.is_none() && rig.open());
        assert!(rig.shows(CANNOT_FIND));
    }

    #[test]
    fn the_dialog_opens_while_its_file_is_blocked() {
        let mut rig = Rig::new("blocked-open");
        let pipe = rig.root.join("pipe.wav");
        if !mkfifo(&pipe) {
            return;
        }
        let mut hold = PipeHold::new(&pipe);
        rig.held = true;
        rig.app.open_info(Track::from_path(pipe.clone()));
        for _ in 0..4 {
            rig.frame(Vec::new());
        }
        assert!(!hold.released(), "a frame waited for the file");
        let found = rig.settle();
        for text in ["File info", "Edit", "Copy path", "Close"] {
            assert!(found.iter().any(|(t, _)| t == text), "{text}");
        }
        rig.click("Edit");
        assert!(rig.app.ui.modals.info_edit.is_none(), "fields opened");
        assert!(rig.open());
        // "Edit" is off while the read is pending; "Copy path" acts without it.
        let at = rig
            .settle()
            .into_iter()
            .find(|(t, _)| t == "Edit")
            .expect("Edit")
            .1
            .center();
        rig.frame(vec![Event::PointerMoved(at + vec2(1.0, 0.0))]);
        let start = Instant::now();
        while !rig.shows("Reading the file…") {
            assert!(start.elapsed() < Duration::from_secs(5), "no hover text");
        }
        rig.click("Copy path");
        assert!(rig.shows("Copied"), "Copied");
        assert!(rig.open(), "the dialog closed");
        assert!(!rig.shows("Source"), "Source shown before the read ended");

        rig.click("Close");
        assert!(!rig.open());
        rig.app.open_info(Track::from_path(pipe.clone()));
        rig.settle();
        rig.click_at(pos2(5.0, 5.0));
        assert!(!rig.open());
        rig.app.open_info(Track::from_path(pipe.clone()));
        rig.settle();
        rig.key(Key::Escape, Modifiers::NONE);
        assert!(!rig.open());

        rig.app.open_info(Track::from_path(pipe.clone()));
        rig.settle();
        hold.release();
        rig.held = false;
        rig.settle();
        let info = rig.app.ui.modals.info_file.as_ref().expect("the file");
        let refusal = info.refusal.clone().expect("a refusal");
        assert!(rig.app.ui.modals.info_edit.is_none());
        let at = rig
            .settle()
            .into_iter()
            .find(|(t, _)| t == "Edit")
            .expect("Edit")
            .1
            .center();
        rig.frame(vec![Event::PointerMoved(at + vec2(1.0, 0.0))]);
        let start = Instant::now();
        while !rig.shows(&refusal) {
            assert!(start.elapsed() < Duration::from_secs(5), "no hover text");
        }
        drop(hold);
    }

    #[test]
    fn edit_does_not_wait_for_a_blocked_file() {
        let mut rig = Rig::new("blocked-edit");
        assert!(rig.shows("Edit"), "Edit is on once the file is read");
        std::fs::remove_file(&rig.file).unwrap();
        if !mkfifo(&rig.file) {
            return;
        }
        let hold = PipeHold::new(&rig.file);
        rig.held = true;
        rig.click("Edit");
        assert!(!hold.released(), "a frame waited for the file");
        assert!(rig.app.ui.modals.info_edit.is_none(), "fields opened");
        assert!(rig.open());
        // "Edit" is off while the read is pending.
        let at = rig
            .settle()
            .into_iter()
            .find(|(t, _)| t == "Edit")
            .expect("Edit")
            .1
            .center();
        rig.frame(vec![Event::PointerMoved(at + vec2(1.0, 0.0))]);
        let start = Instant::now();
        while !rig.shows("Reading the file…") {
            assert!(start.elapsed() < Duration::from_secs(5), "no hover text");
        }
        // A second click on the off button asks nothing.
        rig.click("Edit");
        assert!(rig.app.ui.modals.info_edit.is_none() && rig.open());
        rig.key(Key::Escape, Modifiers::NONE);
        assert!(!rig.open(), "Escape closes the dialog");
        drop(hold);
    }

    /// A fake job pending as the given question: false for the first, true for "Edit".
    fn fake_question(rig: &mut Rig, asked_edit: bool) -> crossbeam_channel::Sender<Answer> {
        let (tx, job) = job::fake::<Answer>();
        rig.app.ui.modals.info_file = Some(InfoFile {
            job: Some((asked_edit, job)),
            ..Default::default()
        });
        tx
    }

    #[test]
    fn a_read_that_breaks_off_says_so() {
        for asked_edit in [false, true] {
            for lost in [false, true] {
                let mut rig = Rig::new("breaks-off");
                let tx = fake_question(&mut rig, asked_edit);
                if lost {
                    drop(tx);
                } else {
                    tx.send(Answer::Broken).unwrap();
                }
                rig.settle();
                if !asked_edit {
                    let info = rig.app.ui.modals.info_file.as_ref().expect("the file");
                    assert_eq!(info.refusal.as_deref(), Some(READ_FAILED));
                    assert!(rig.app.ui.modals.info_edit.is_none());
                    // "Edit" is off, with the reason on hover.
                    let at = rig
                        .settle()
                        .into_iter()
                        .find(|(t, _)| t == "Edit")
                        .expect("Edit")
                        .1
                        .center();
                    rig.frame(vec![Event::PointerMoved(at + vec2(1.0, 0.0))]);
                    let start = Instant::now();
                    while !rig.shows(READ_FAILED) {
                        assert!(start.elapsed() < Duration::from_secs(5), "no hover text");
                    }
                } else {
                    assert!(rig.shows(READ_FAILED), "the reason above the buttons");
                    assert!(rig.app.ui.modals.info_edit.is_none());
                    // "Edit" is on again.
                    rig.click("Edit");
                    assert_eq!(rig.edit().text[0], "Title one");
                    rig.click("Cancel");
                    assert!(rig.app.ui.modals.info_edit.is_none() && rig.open());
                }
                rig.click("Close");
                assert!(!rig.open(), "Close works");
            }
        }
    }

    #[test]
    fn a_click_on_the_switched_off_edit_asks_nothing() {
        for asked_edit in [false, true] {
            let mut rig = Rig::new(&format!("off-edit-{asked_edit}"));
            let tx = fake_question(&mut rig, asked_edit);
            // A pending fake job never ends by itself.
            rig.held = true;
            rig.click("Edit");
            rig.click("Edit");
            assert!(
                rig.app.ui.modals.info_edit.is_none(),
                "asked_edit {asked_edit}: fields opened"
            );
            let answer = if asked_edit {
                Answer::Fields(Box::new(Track {
                    title: Some("From the job".into()),
                    ..Track::from_path(rig.file.clone())
                }))
            } else {
                Answer::Opened {
                    source: Some("https://job/".into()),
                    refusal: None,
                }
            };
            tx.send(answer)
                .expect("a click on the off Edit replaced the pending job");
            rig.held = false;
            rig.settle();
            if asked_edit {
                assert_eq!(rig.edit().text[0], "From the job");
            } else {
                assert!(rig.shows("https://job/"), "the source is painted");
                assert!(rig.app.ui.modals.info_edit.is_none());
            }
            assert!(rig.open(), "asked_edit {asked_edit}");
        }
    }

    #[test]
    fn the_fields_hold_the_file_as_it_is_at_edit() {
        let mut rig = Rig::new("fields-at-edit");
        rig.settle();
        tag_write::write(
            &rig.file,
            &TagEdit {
                title: Change::Set("New title".into()),
                ..Default::default()
            },
        )
        .unwrap();
        rig.click("Edit");
        assert_eq!(rig.edit().text[0], "New title");
    }

    #[test]
    fn edit_is_off_for_a_format_that_cannot_be_written() {
        let mut rig = Rig::new("unsupported");
        let webm = rig.root.join("a.webm");
        std::fs::write(&webm, b"not audio").unwrap();
        rig.app.open_info(Track::from_path(webm));
        rig.click("Edit");
        assert!(rig.app.ui.modals.info_edit.is_none() && rig.open());
        let found = rig.settle();
        let at = found.iter().find(|(t, _)| t == "Edit").unwrap().1.center();
        // A click hides tooltips until the pointer moves.
        rig.frame(vec![Event::PointerMoved(at + vec2(1.0, 0.0))]);
        let why = "tags of this format cannot be changed";
        let start = Instant::now();
        while !rig.shows(why) {
            assert!(start.elapsed() < Duration::from_secs(5), "no hover text");
        }
    }

    #[test]
    fn a_long_error_keeps_the_buttons_in_the_smallest_window() {
        for zoom in [0.75, 1.0, 2.0] {
            let mut rig = Rig::new("long-error");
            rig.ctx.set_zoom_factor(zoom);
            rig.click("Edit");
            rig.size = vec2(crate::ui::MAIN_W, crate::ui::MAIN_H);
            let edit = rig.app.ui.modals.info_edit.as_mut().unwrap();
            edit.error = Some("the check of the copy failed: ".repeat(40));
            rig.settle();
            let found = rig.settle();
            let window = Rect::from_min_size(Pos2::ZERO, rig.size);
            for button in ["File info", "Save", "Cancel"] {
                let rect = found.iter().find(|(t, _)| t == button);
                let rect = rect.unwrap_or_else(|| panic!("no {button}: {found:?}")).1;
                assert!(
                    window.contains_rect(rect),
                    "zoom {zoom}: {button}: {rect:?}"
                );
            }
            rig.click("Cancel");
            assert!(rig.app.ui.modals.info_edit.is_none() && rig.open());
        }
    }

    #[test]
    fn what_the_file_tells_is_asked_at_each_opening() {
        let mut rig = Rig::new("asked-anew");
        let path = rig.root.join("b.wav");
        std::fs::write(&path, b"not audio").unwrap();
        rig.app.open_info(Track::from_path(path.clone()));
        rig.click("Edit");
        assert!(rig.app.ui.modals.info_edit.is_none(), "not a sound file");
        std::fs::copy(&rig.file, &path).unwrap();
        rig.app.open_info(Track::from_path(path));
        rig.click("Edit");
        assert_eq!(rig.edit().text[0], "Title one");
    }

    #[test]
    fn opening_the_dialog_again_drops_the_fields() {
        let mut rig = Rig::new("reopen");
        rig.click("Edit");
        rig.type_into(0, "Typed");
        let track = rig.app.ui.modals.info.clone().unwrap();
        rig.app.open_info(track.clone());
        assert!(rig.app.ui.modals.info_edit.is_none());
        assert!(rig.shows("Edit"));
        rig.click("Edit");
        assert_eq!(rig.edit().text[0], "Title one");
        rig.app.close_info();
        assert!(rig.app.ui.modals.info_edit.is_none());
    }

    #[test]
    fn no_player_key_acts_while_the_fields_are_open() {
        let mut rig = Rig::new("keys");
        rig.click("Edit");
        let none = Modifiers::NONE;
        for (key, text) in [
            (Key::Space, " "),
            (Key::V, "v"),
            (Key::B, "b"),
            (Key::L, "l"),
        ] {
            rig.key(key, none);
            rig.frame(vec![Event::Text(text.into())]);
        }
        rig.key(Key::Delete, none);
        rig.key(Key::ArrowLeft, none);
        rig.key(Key::Num3, Modifiers::ALT);
        rig.key(Key::P, Modifiers::COMMAND);
        rig.settle();
        assert_eq!(rig.actions, []);
        assert_eq!(rig.edit().text[0], "Title one vbl");
        assert!(rig.field(0).has_focus() && rig.open());
    }

    /// Each field alone, set or cleared, changes its own item of the raw tag and nothing else;
    /// saving without a change leaves the file byte for byte.
    #[test]
    fn a_saved_field_changes_nothing_else() {
        use crate::library::tag_write::tests::{Now, alone, assert_whole, raw_items, rich_full};

        let keep = TagEdit::default;
        let set = |v: &str| Change::Set(v.to_string());
        // The name of the case, the field typed into with its text, and what is to be written.
        type Case = (&'static str, Option<(usize, &'static str)>, TagEdit);
        #[rustfmt::skip]
        let cases: [Case; 10] = [
            ("none", None, keep()),
            ("title", Some((0, "New")), TagEdit { title: set("New"), ..keep() }),
            ("artist", Some((1, "Solo")), TagEdit { artist: set("Solo"), ..keep() }),
            ("album", Some((2, "Other")), TagEdit { album: set("Other"), ..keep() }),
            ("album-artist", Some((3, "Group")), TagEdit { album_artist: set("Group"), ..keep() }),
            ("track", Some((4, "7")), TagEdit { track_no: Change::Set(7), ..keep() }),
            ("year", Some((5, "1999")), TagEdit { year: Change::Set(1999), ..keep() }),
            ("genre", Some((6, "Jazz")), TagEdit { genre: set("Jazz"), ..keep() }),
            ("no-album", Some((2, "")), TagEdit { album: Change::Clear, ..keep() }),
            ("no-year", Some((5, "")), TagEdit { year: Change::Clear, ..keep() }),
        ];
        let dir = test_dir("info-edit-alone");
        for ext in ["mp3", "flac", "opus", "m4a"] {
            // The raw keys of the seven fields, in the order of the fields.
            let keys = match ext {
                "mp3" => ["TIT2", "TPE1", "TALB", "TPE2", "TRCK", "date", "TCON"],
                "m4a" => [
                    "\u{a9}nam",
                    "\u{a9}ART",
                    "\u{a9}alb",
                    "aART",
                    "trkn",
                    "\u{a9}day",
                    "\u{a9}gen",
                ],
                _ => [
                    "TITLE",
                    "ARTIST",
                    "ALBUM",
                    "ALBUMARTIST",
                    "TRACKNUMBER",
                    "DATE",
                    "GENRE",
                ],
            };
            // `None` only without ffmpeg.
            let Some(before) = rich_full("info-alone", ext) else {
                eprintln!("skip: no {ext} fixture");
                continue;
            };
            for (name, typed, edit) in &cases {
                let what = format!("{ext} {name}");
                let path = alone(&dir, &format!("{ext}-{name}"), ext, &before);
                let was = raw_items(&path);
                let untouched = state(&path);
                let root = path.parent().unwrap().to_path_buf();
                let mut rig = Rig::over(root, tags::read(&path));
                rig.click("Edit");
                if let Some((field, text)) = typed {
                    rig.type_into(*field, text);
                }
                rig.click("Save");
                rig.wait();
                let error = rig.app.ui.modals.info_edit.as_ref().map(|e| &e.error);
                assert_eq!(error, None, "{what}");
                let now = assert_whole(&before, &path, edit);
                let Some((field, _)) = typed else {
                    assert!(state(&path) == untouched, "{what}: the file was written");
                    continue;
                };
                assert_eq!(now, Now::Edited, "{what}");
                let own = format!("{} ", keys[*field]);
                let is = raw_items(&path);
                let others = |items: &[String]| {
                    let mut others: Vec<String> = items.to_vec();
                    others.retain(|i| !i.starts_with(&own));
                    others
                };
                assert!(was.iter().any(|i| i.starts_with(&own)), "{what}: {was:?}");
                assert_eq!(others(&is), others(&was), "{what}");
                // The total of "3/12" stays, in the number's item or in the one of its own.
                if *name == "track" {
                    let (key, total) = match ext {
                        "m4a" => (own.as_str(), "\\x0c"),
                        "opus" => ("TRACKTOTAL ", "12"),
                        _ => (own.as_str(), "7/12"),
                    };
                    let kept = is.iter().find(|i| i.starts_with(key));
                    assert!(kept.is_some_and(|t| t.contains(total)), "{what}: {is:?}");
                }
            }
        }
    }

    /// A second file beside the rig's, with a title and an artist of its own.
    fn second_file(rig: &Rig) -> PathBuf {
        let path = rig.file.with_file_name("b.wav");
        write_wav(&path, 4410);
        let edit = TagEdit {
            title: Change::Set("Title B".into()),
            artist: Change::Set("Artist B".into()),
            ..Default::default()
        };
        tag_write::write(&path, &edit).unwrap();
        path
    }

    #[derive(Debug, Clone, Copy)]
    enum Move {
        OpenOther,
        OpenSame,
        CloseThenOpenOther,
    }

    #[test]
    fn key_check_a_late_answer_reaches_no_other_file() {
        for asked_edit in [false, true] {
            for how in [Move::OpenOther, Move::OpenSame, Move::CloseThenOpenOther] {
                for late_first in [true, false] {
                    let case = format!("edit {asked_edit} {how:?} late first {late_first}");
                    let name = format!("late-{asked_edit}-{how:?}-{late_first}");
                    let mut rig = Rig::new(&name.to_lowercase());
                    let a = rig.file.clone();
                    let b = second_file(&rig);
                    let (a_before, b_before) = (state(&a), state(&b));
                    let tx = fake_question(&mut rig, asked_edit);
                    let next = match how {
                        Move::OpenSame => a.clone(),
                        _ => b.clone(),
                    };
                    if let Move::CloseThenOpenOther = how {
                        rig.app.close_info();
                    }
                    rig.app.open_info(Track::from_path(next.clone()));
                    let send = |tx: &crossbeam_channel::Sender<Answer>| {
                        // The job of the old opening is gone: a dropped receiver is the expected case.
                        let _ = if asked_edit {
                            tx.send(Answer::Fields(Box::new(Track {
                                title: Some("Late".into()),
                                ..Track::from_path(a.clone())
                            })))
                        } else {
                            tx.send(Answer::Opened {
                                source: Some("https://late/".into()),
                                refusal: None,
                            })
                        };
                    };
                    if late_first {
                        send(&tx);
                        rig.settle();
                    } else {
                        rig.settle();
                        send(&tx);
                        rig.settle();
                    }

                    assert!(
                        rig.app.ui.modals.info_edit.is_none(),
                        "{case}: fields opened"
                    );
                    let found = rig.settle();
                    assert!(
                        !found
                            .iter()
                            .any(|(t, _)| t == "Late" || t == "https://late/"),
                        "{case}: {found:?}"
                    );
                    assert!(rig.open(), "{case}");
                    let open = rig.app.ui.modals.info.as_ref().unwrap().path.clone();
                    assert_eq!(open, next, "{case}: the dialog shows another file");
                    let (title, artist, other, other_before) = if open == b {
                        ("Title B", "Artist B", &a, &a_before)
                    } else {
                        ("Title one", "Artist one", &b, &b_before)
                    };
                    rig.click("Edit");
                    assert!(rig.app.ui.modals.info_edit.is_some(), "{case}: Edit is off");
                    assert_eq!(rig.edit().text[0], title, "{case}");
                    assert_eq!(rig.edit().text[1], artist, "{case}");
                    rig.type_into(1, "New artist");
                    rig.click("Save");
                    rig.wait();

                    let read = tags::read(&open);
                    assert_eq!(read.artist.as_deref(), Some("New artist"), "{case}");
                    assert_eq!(read.title.as_deref(), Some(title), "{case}");
                    assert!(
                        state(other) == *other_before,
                        "{case}: the other file changed"
                    );
                }
            }
        }
    }

    #[test]
    fn key_check_a_save_writes_its_own_file() {
        let mut rig = Rig::new("key-check-own-file");
        let a = rig.file.clone();
        let b = second_file(&rig);
        let b_before = state(&b);
        rig.click("Edit");
        rig.type_into(0, "Typed A");
        // Its events are never taken, so the write of A waits for the scan.
        rig.app
            .request_scan(ScanRequest::Full { force: false }, true);
        rig.click("Save");
        let id = rig.edit().saving().expect("a run");

        rig.app.open_info(Track::from_path(b.clone()));
        rig.click("Edit");
        rig.type_into(0, "Typed B");
        assert!(rig.edit().saving.is_none());

        // Wait until the run of A has ended and its report has been handled.
        let start = Instant::now();
        while rig.app.tag_run(id).is_some() {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "A is not written"
            );
            rig.frame(Vec::new());
            rig.app.handle_scan_events();
            std::thread::sleep(Duration::from_millis(1));
        }
        rig.settle();
        let edit = rig.edit();
        assert_eq!(edit.text[0], "Typed B");
        assert!(edit.saving.is_none() && edit.error.is_none());
        assert!(!rig.shows("Saving…"));
        assert!(state(&b) == b_before, "B changed before its save");

        rig.click("Save");
        rig.wait();
        assert_eq!(tags::read(&b).title.as_deref(), Some("Typed B"));
        assert_eq!(tags::read(&a).title.as_deref(), Some("Typed A"));
        assert_eq!(tags::read(&a).artist.as_deref(), Some("Artist one"));
    }

    #[test]
    fn key_check_a_file_that_left_gets_no_text() {
        for renamed in [true, false] {
            let mut rig = Rig::new(&format!("key-check-left-{renamed}"));
            let before = state(&rig.file);
            let moved = rig.root.join("moved.wav");
            rig.click("Edit");
            rig.type_into(0, "Typed");
            if renamed {
                std::fs::rename(&rig.file, &moved).unwrap();
            } else {
                std::fs::remove_file(&rig.file).unwrap();
            }
            rig.click("Save");
            rig.wait();

            assert_eq!(rig.edit().text[0], "Typed", "renamed {renamed}");
            let found = rig.settle();
            assert!(
                found
                    .iter()
                    .any(|(t, _)| t.starts_with("opening the file failed")),
                "renamed {renamed}: {found:?}"
            );
            assert!(!rig.file.exists(), "renamed {renamed}: the old name exists");
            if renamed {
                assert!(state(&moved) == before, "the renamed file changed");
            }
        }
    }
}
