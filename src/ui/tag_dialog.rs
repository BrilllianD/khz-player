//! "Edit tags…": one edit for several files. The window shows the fields, then what will be
//! written, then the progress of its run and the report. It holds the files by path, fixed when
//! it opens, and reads their present values on a job.

use std::fmt::Display;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

use egui::{
    Button, Id, Label, Modal, PointerButton, ProgressBar, Response, RichText, ScrollArea, TextEdit,
    TextStyle, Ui,
};

use crate::app::{App, TagReport, TagRunId};
use crate::job::{self, Job, Poll, Terminal};
use crate::library::tag_write::{self, Change, TagEdit};
use crate::library::{Meta, tags};
use crate::theme::Theme;
use crate::ui::{confirm_dialog, settings, widgets};

/// The fields, in the order of `TagDialog::fields`.
const NAMES: [&str; 5] = ["artist", "album", "album artist", "year", "genre"];
const YEAR: usize = 3;
/// How long after the confirmation opened a click on "Write tags" is ignored, in seconds.
const CLICK_GUARD: f64 = 0.6;

pub struct TagDialog {
    paths: Vec<PathBuf>,
    fields: [FieldEdit; 5],
    /// Reads the present values; `None` once it ended.
    read: Option<Job<ReadEvent>>,
    /// Files the job has told of.
    read_done: usize,
    /// Files among them that cannot be changed.
    refused: usize,
    stage: Stage,
}

#[derive(Default)]
struct FieldEdit {
    /// The tick: only a ticked field is written.
    change: bool,
    text: String,
    now: Now,
}

impl FieldEdit {
    /// Puts the value all files share into an empty field. Never into a ticked field or over
    /// typed text.
    fn show_common(&mut self) {
        if let Now::One(value) = &self.now
            && !self.change
            && self.text.is_empty()
        {
            self.text = value.clone();
        }
    }
}

/// What the files read so far hold in a field.
#[derive(Debug, Default, PartialEq)]
enum Now {
    #[default]
    Unread,
    /// All the same; a file without the tag holds "".
    One(String),
    Several,
}

enum Stage {
    Fields,
    /// What was shown for confirmation, and so what is written; and the input time at which
    /// the confirmation opened.
    Confirm(TagEdit, f64),
    Running {
        id: TagRunId,
        stopping: bool,
    },
    Report(TagReport),
}

enum ReadEvent {
    /// One per path: its values, or `None` if it cannot be changed.
    File(Option<[String; 5]>),
    Done,
}

impl Terminal for ReadEvent {
    fn is_terminal(&self) -> bool {
        matches!(self, Self::Done)
    }
}

/// What the user asked for in this frame.
enum Act {
    Stay,
    Close,
    Continue(TagEdit),
    Back,
    Write,
    Stop,
    Copy,
}

fn read_values(path: &Path) -> Option<[String; 5]> {
    tag_write::supported(path).ok()?;
    let t = tags::read(path);
    if t.meta == Meta::Missing {
        return None;
    }
    Some([
        t.artist.unwrap_or_default(),
        t.album.unwrap_or_default(),
        t.album_artist.unwrap_or_default(),
        t.year.map(|y| y.to_string()).unwrap_or_default(),
        t.genre.unwrap_or_default(),
    ])
}

/// The edit the ticked fields ask for: an emptied one is cleared.
fn edit_of(fields: &[FieldEdit; 5]) -> Result<TagEdit, &'static str> {
    let asked = |i: usize| fields[i].change.then(|| fields[i].text.trim());
    let string = |i| match asked(i) {
        None => Change::Keep,
        Some("") => Change::Clear,
        Some(new) => Change::Set(new.to_string()),
    };
    let year = match asked(YEAR) {
        None => Change::Keep,
        Some("") => Change::Clear,
        Some(new) => new
            .parse()
            .ok()
            .filter(|n| (1..=9999).contains(n))
            .map(Change::Set)
            .ok_or("Year must be a number from 1 to 9999")?,
    };
    Ok(TagEdit {
        artist: string(0),
        album: string(1),
        album_artist: string(2),
        year,
        genre: string(4),
        ..Default::default()
    })
}

/// A line for each field the edit changes, with its new value or its removal.
fn lines(edit: &TagEdit) -> Vec<String> {
    fn line<T: Display>(name: &str, change: &Change<T>) -> Option<String> {
        match change {
            Change::Keep => None,
            Change::Clear => Some(format!("{name}: removed from the files")),
            Change::Set(value) => Some(format!("{name}: {value}")),
        }
    }
    // Exhaustive, so that a new field of an edit cannot be written without being named.
    let TagEdit {
        title,
        artist,
        album,
        album_artist,
        genre,
        year,
        track_no,
    } = edit;
    [
        line("Title", title),
        line("Artist", artist),
        line("Album", album),
        line("Album artist", album_artist),
        line("Year", year),
        line("Genre", genre),
        line("Track", track_no),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// Whether the click may have been meant for the button that was at this place before: in a
/// small window "Write tags" lies where "Continue" was. A click from the keyboard is not one.
fn stray_click(ui: &Ui, button: &Response, opened: f64) -> bool {
    button.clicked_by(PointerButton::Primary)
        && (button.double_clicked()
            || button.triple_clicked()
            || ui.input(|i| i.time) - opened < CLICK_GUARD)
}

fn files(n: usize) -> String {
    if n == 1 {
        "1 file".to_string()
    } else {
        format!("{n} files")
    }
}

fn counts(r: &TagReport) -> String {
    format!(
        "Written: {}. Failed: {}. Not tried: {}.",
        r.written,
        r.failed.len(),
        r.not_tried
    )
}

/// The report as "Copy report" puts it on the clipboard.
fn report_text(r: &TagReport) -> String {
    let mut text = counts(r);
    for (path, why) in &r.failed {
        text.push('\n');
        text.push_str(&widgets::one_line(&format!("{}: {why}", path.display())));
    }
    text
}

/// A new stage has new buttons, which can have the id of the one that was just pressed.
fn drop_focus(ctx: &egui::Context) {
    ctx.memory_mut(|m| {
        if let Some(id) = m.focused() {
            m.surrender_focus(id);
        }
    });
    ctx.request_repaint();
}

impl TagDialog {
    pub fn new(paths: Vec<PathBuf>, ctx: &egui::Context) -> Self {
        let all = paths.clone();
        let read = job::spawn("tag-read", ctx.clone(), move |sink, cancel| {
            for path in &all {
                if cancel.is_set() {
                    break;
                }
                let values = catch_unwind(AssertUnwindSafe(|| read_values(path)));
                sink.send(ReadEvent::File(values.ok().flatten()));
            }
            sink.send(ReadEvent::Done);
        });
        Self {
            paths,
            fields: Default::default(),
            read: Some(read),
            read_done: 0,
            refused: 0,
            stage: Stage::Fields,
        }
    }

    #[cfg(test)]
    pub(crate) fn paths(&self) -> &[PathBuf] {
        &self.paths
    }

    /// Waits until the read job has ended.
    #[cfg(test)]
    pub(crate) fn finish_reading(&mut self) {
        let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while self.read.is_some() {
            assert!(std::time::Instant::now() < end, "the read job goes on");
            std::thread::sleep(std::time::Duration::from_millis(1));
            self.poll();
        }
    }

    /// Takes what the read job has found.
    fn poll(&mut self) {
        let Some(job) = &mut self.read else {
            return;
        };
        let mut ended = false;
        for item in job.poll() {
            match item {
                Poll::Event(ReadEvent::File(values)) => {
                    self.read_done += 1;
                    let Some(values) = values else {
                        self.refused += 1;
                        continue;
                    };
                    for (field, value) in self.fields.iter_mut().zip(values) {
                        match &field.now {
                            Now::Unread => field.now = Now::One(value),
                            Now::One(other) if *other != value => field.now = Now::Several,
                            _ => {}
                        }
                    }
                }
                Poll::Event(ReadEvent::Done) => {
                    // Never into a ticked field or over typed text.
                    for field in &mut self.fields {
                        field.show_common();
                    }
                    ended = true;
                }
                Poll::Lost => ended = true,
            }
        }
        if ended {
            self.read = None;
        }
    }

    /// What an empty field shows.
    fn hint(&self, field: &FieldEdit) -> &'static str {
        if field.change && field.text.trim().is_empty() {
            "(will be removed)"
        } else if self.read.is_some() {
            "(reading…)"
        } else if self.read_done < self.paths.len() {
            "(not read)"
        } else if field.now == Now::Several {
            "(several values)"
        } else {
            ""
        }
    }

    /// How far the read is, and how many files are known that cannot be changed.
    fn read_notes(&self, ui: &mut Ui, theme: &Theme) {
        if self.read.is_some() {
            let all = self.paths.len();
            let text = format!("Reading: {} of {}", self.read_done, files(all));
            ui.add(ProgressBar::new(self.read_done as f32 / all.max(1) as f32).text(text));
        }
        if self.refused > 0 {
            let them = if self.refused == 1 { "it" } else { "them" };
            let text = format!(
                "{} cannot be changed; the report will name {them}",
                files(self.refused)
            );
            ui.add(Label::new(RichText::new(text).color(theme.warn)).wrap());
        }
    }

    fn fields_ui(&mut self, ui: &mut Ui, theme: &Theme) {
        ui.label(RichText::new(files(self.paths.len())).color(theme.text_dim));
        for (i, name) in NAMES.iter().enumerate() {
            let label = format!("Change {name}");
            let tick = ui.checkbox(&mut self.fields[i].change, label);
            // Unticked after the read: nothing else fills the field then.
            if tick.changed() && self.read.is_none() && self.read_done == self.paths.len() {
                self.fields[i].show_common();
            }
            let hint = self.hint(&self.fields[i]);
            let field = &mut self.fields[i];
            let mut input = TextEdit::singleline(&mut field.text)
                .desired_width(f32::INFINITY)
                .id(Id::new(("tag-field", i)));
            // An empty hint would still be painted, as a text without a size.
            if !hint.is_empty() {
                input = input.hint_text(hint);
            }
            ui.add_enabled(field.change, input);
            if i == YEAR
                && let Err(why) = edit_of(&self.fields)
            {
                ui.label(RichText::new(why).color(theme.warn));
            }
        }
        self.read_notes(ui, theme);
    }

    /// Paints the window; what was asked for.
    fn window(
        &mut self,
        ctx: &egui::Context,
        theme: &Theme,
        run: (Option<(usize, usize)>, bool),
    ) -> Act {
        let mut act = Act::Stay;
        let resp = Modal::new(Id::new("tags")).show(ctx, |ui| {
            let room = settings::room(ui.ctx());
            ui.set_width(420f32.min(room.x));
            let title = match &self.stage {
                Stage::Fields => "Edit tags".to_string(),
                Stage::Confirm(edit, _) => {
                    let n = lines(edit).len();
                    let fields = if n == 1 { "field" } else { "fields" };
                    format!("Change {n} {fields} in {}?", files(self.paths.len()))
                }
                Stage::Running { .. } => "Writing tags".to_string(),
                Stage::Report(_) => "Tag report".to_string(),
            };
            widgets::title(ui, title);
            let area = |salt: &str, height: f32| {
                ScrollArea::vertical()
                    .id_salt(salt)
                    .auto_shrink([false, true])
                    .max_height(height)
                    // Without it the body gets the height of the last frame and grows line by line.
                    .min_scrolled_height(height)
            };
            match &self.stage {
                Stage::Fields => {
                    widgets::scroll_body(ui, theme, area("tag-fields", room.y), |ui| {
                        self.fields_ui(ui, theme);
                    });
                    let ticked = self.fields.iter().any(|f| f.change);
                    let edit = edit_of(&self.fields).ok().filter(|_| ticked);
                    ui.horizontal(|ui| {
                        let next = Button::new("Continue");
                        if ui.add_enabled(edit.is_some(), next).clicked()
                            && let Some(edit) = edit
                        {
                            act = Act::Continue(edit);
                        }
                        if ui.button("Close").clicked() {
                            act = Act::Close;
                        }
                    });
                }
                Stage::Confirm(edit, opened) => {
                    widgets::scroll_body(ui, theme, area("tag-confirm", room.y), |ui| {
                        for line in lines(edit) {
                            ui.add(Label::new(line).wrap());
                        }
                        self.read_notes(ui, theme);
                    });
                    ui.horizontal(|ui| {
                        if ui.button("Back").clicked() {
                            act = Act::Back;
                        }
                        let write = confirm_dialog::warn_button(ui, theme, "Write tags");
                        if write.clicked() && !stray_click(ui, &write, *opened) {
                            act = Act::Write;
                        }
                    });
                }
                Stage::Running { stopping, .. } => {
                    let (progress, waits) = run;
                    if let Some((done, all)) = progress {
                        let text = format!("{done} of {}", files(all));
                        ui.add(ProgressBar::new(done as f32 / all.max(1) as f32).text(text));
                    }
                    if waits {
                        ui.label(RichText::new("Waiting for the library…").color(theme.text_dim));
                    }
                    if ui.add_enabled(!stopping, Button::new("Stop")).clicked() {
                        act = Act::Stop;
                    }
                }
                Stage::Report(report) => {
                    ui.add(Label::new(counts(report)).wrap());
                    let row = ui.text_style_height(&TextStyle::Body);
                    // The counts take a line of the body.
                    let height = (room.y - row - ui.spacing().item_spacing.y).max(row);
                    let rows = report.failed.len();
                    if rows > 0 {
                        let area = area("tag-failed", height);
                        widgets::scroll_rows(ui, theme, area, row, rows, |ui, range| {
                            for (path, why) in &report.failed[range] {
                                let name = path.file_name().unwrap_or(path.as_os_str());
                                let line = format!("{}: {why}", name.to_string_lossy());
                                let line = widgets::one_line(&line).into_owned();
                                ui.add(Label::new(line).truncate().show_tooltip_when_elided(false))
                                    .on_hover_text(format!("{}\n{why}", path.display()));
                            }
                        });
                    }
                    ui.horizontal(|ui| {
                        if ui.button("Copy report").clicked() {
                            act = Act::Copy;
                        }
                        if ui.button("Close").clicked() {
                            act = Act::Close;
                        }
                    });
                }
            }
        });
        // Escape closes or goes back. A click beside the window does nothing.
        let escape = resp.should_close() && !resp.backdrop_response.clicked();
        if escape && matches!(act, Act::Stay) {
            act = match self.stage {
                Stage::Fields | Stage::Report(_) => Act::Close,
                Stage::Confirm(..) => Act::Back,
                Stage::Running { .. } => Act::Stay,
            };
        }
        act
    }
}

impl Drop for TagDialog {
    fn drop(&mut self) {
        if let Some(read) = &self.read {
            read.cancel();
        }
    }
}

pub fn show(app: &mut App, ctx: &egui::Context) {
    let Some(mut dialog) = app.ui.modals.tags.take() else {
        return;
    };
    dialog.poll();
    let mut run = (None, false);
    if let Stage::Running { id, .. } = dialog.stage {
        match app.take_tag_report(id) {
            Some(report) => {
                dialog.stage = Stage::Report(report);
                drop_focus(ctx);
            }
            None => run = (app.tag_run(id), app.tag_run_waits(id)),
        }
    }
    // A press that begins within the guard time is ignored whenever it ends.
    if let Stage::Confirm(_, opened) = &mut dialog.stage {
        let (held, now) = ctx.input(|i| (i.pointer.primary_down(), i.time));
        if held && now - *opened < CLICK_GUARD {
            *opened = now;
        }
    }
    let theme = app.theme.clone();
    match dialog.window(ctx, &theme, run) {
        Act::Stay => {}
        Act::Close => {
            ctx.request_repaint();
            return;
        }
        Act::Continue(edit) => {
            dialog.stage = Stage::Confirm(edit, ctx.input(|i| i.time));
            drop_focus(ctx);
        }
        Act::Back => {
            dialog.stage = Stage::Fields;
            drop_focus(ctx);
        }
        Act::Write => {
            if let Stage::Confirm(edit, _) = &dialog.stage
                && let Some(id) = app.write_tags(dialog.paths.clone(), edit.clone())
            {
                if let Some(read) = dialog.read.take() {
                    read.cancel();
                }
                dialog.stage = Stage::Running {
                    id,
                    stopping: false,
                };
                drop_focus(ctx);
            }
        }
        Act::Stop => {
            if let Stage::Running { id, stopping } = &mut dialog.stage {
                *stopping = true;
                app.cancel_tag_run(*id);
                ctx.request_repaint();
            }
        }
        Act::Copy => {
            if let Stage::Report(report) = &dialog.stage {
                ctx.copy_text(report_text(report));
                app.notice("Report copied");
            }
        }
    }
    app.ui.modals.tags = Some(dialog);
}

#[cfg(test)]
mod tests;
