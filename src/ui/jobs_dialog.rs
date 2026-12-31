//! "Downloads" modal: this session's download rows with Cancel or Retry and
//! "Clear" for the ended ones, plus the yt-dlp/ffmpeg
//! probe.

use std::time::Duration;

use egui::{Id, Modal, RichText};

use crate::app::{App, DownloadRow, DownloadState};
use crate::download::ToolStatus;
use crate::library::format_duration;
use crate::ui::{settings, widgets};

const TITLE_W: f32 = 280.0;
const STATE_W: f32 = 130.0;
/// Greatest height of the body: the tool lines and the rows.
const BODY_H: f32 = 352.0;
/// Most lines of a failed row's reason.
const REASON_ROWS: usize = 10;

pub fn show(app: &mut App, ctx: &egui::Context) {
    if !app.ui.modals.jobs_open {
        return;
    }
    let theme = app.theme.clone();
    let tools = tool_lines(app.tool_status());
    let rows: Vec<DownloadRow> = app.downloads().to_vec();

    let jobs_row = app.ui.modals.jobs_row;
    let mut close = false;
    let mut clear = false;
    let ended = rows.len() > app.downloads_active();
    let mut scrolled = true;
    let mut action: Option<(u64, RowButton)> = None;
    let resp = Modal::new(Id::new("jobs")).show(ctx, |ui| {
        let room = settings::room(ui.ctx());
        ui.set_width(520f32.min(room.x));
        widgets::title(ui, "Downloads");
        let body_h = BODY_H.min(room.y);
        let area = egui::ScrollArea::vertical()
            // A new id after a new download, which is on top: the list starts there.
            .id_salt(app.ui.modals.jobs_newest)
            .auto_shrink([false, true])
            .max_height(body_h)
            // Without it the body gets the height of the last frame and grows line by line.
            .min_scrolled_height(body_h);
        let width = ui.available_width();
        let mut row_y = None;
        let out = widgets::scroll_body(ui, &theme, area, |ui| {
            let top = ui.cursor().top();
            tools_ui(ui, &tools[..2], &theme);
            ui.separator();
            if rows.is_empty() {
                ui.label(RichText::new("No downloads.").color(theme.text_dim));
            }
            for (i, r) in rows.iter().rev().enumerate() {
                if i > 0 {
                    ui.separator();
                }
                if jobs_row == Some(r.id) {
                    row_y = Some(ui.cursor().top() - top);
                }
                if let Some(button) = row_ui(ui, r, &theme) {
                    action = Some((r.id, button));
                }
            }
        });
        if let Some(y) = row_y {
            scrolled = widgets::scroll_to_line(ui, out, y, width);
        }
        ui.horizontal(|ui| {
            let button = egui::Button::new("Clear");
            if ui.add_enabled(ended, button).clicked() {
                clear = true;
            }
            if ui.button("Close").clicked() {
                close = true;
            }
        });
    });
    if let Some((id, button)) = action {
        match button {
            RowButton::Cancel => app.cancel_download(id),
            RowButton::Retry => app.retry_download(id),
        }
    }
    if clear {
        app.clear_downloads();
    }
    if scrolled {
        app.ui.modals.jobs_row = None;
    }
    if close || resp.should_close() {
        app.ui.modals.jobs_open = false;
    }
}

/// Adds `widget` in a child ui exactly `w` wide, so a truncating label elides there and the
/// cells of different rows line up without a Grid.
fn capped(ui: &mut egui::Ui, w: f32, widget: impl egui::Widget) -> egui::Response {
    ui.scope(|ui| {
        ui.set_min_width(w);
        ui.set_max_width(w);
        ui.add(widget)
    })
    .inner
}

/// Least width of the label column of the tool grid and of About's first grid.
pub(super) const NAME_W: f32 = 55.0;

/// Tool lines as a grid: name and version, or why there is none.
pub(crate) fn tools_ui(
    ui: &mut egui::Ui,
    lines: &[(&'static str, String, bool)],
    theme: &crate::theme::Theme,
) {
    let grid = egui::Grid::new("tool-grid")
        .num_columns(2)
        .spacing([8.0, 4.0])
        .min_col_width(NAME_W);
    grid.show(ui, |ui| {
        for (name, text, ok) in lines {
            ui.label(*name);
            let color = if *ok { theme.text_dim } else { theme.warn };
            ui.add(egui::Label::new(RichText::new(text).color(color)).wrap());
            ui.end_row();
        }
    });
}

pub(crate) fn state_text(s: &DownloadState) -> String {
    match s {
        DownloadState::Queued => "queued".to_string(),
        DownloadState::Running { stage, retry, .. } => match (retry, stage) {
            (Some(t), _) => format!("retrying: {t}"),
            (None, Some(st)) => st.clone(),
            (None, None) => "downloading".to_string(),
        },
        DownloadState::Done => "done".to_string(),
        DownloadState::Failed(_) => "failed".to_string(),
        DownloadState::Cancelled => "cancelled".to_string(),
    }
}

/// The button a row offers, if any.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RowButton {
    Cancel,
    Retry,
}

pub(crate) fn row_button(s: &DownloadState) -> Option<RowButton> {
    match s {
        DownloadState::Queued | DownloadState::Running { .. } => Some(RowButton::Cancel),
        DownloadState::Failed(_) | DownloadState::Cancelled => Some(RowButton::Retry),
        DownloadState::Done => None,
    }
}

pub(crate) fn fmt_bytes(b: u64) -> String {
    if b < 1024 {
        format!("{b} B")
    } else if b < 1_048_576 {
        format!("{:.0} KiB", b as f64 / 1024.0)
    } else if b < 1_073_741_824 {
        format!("{:.1} MiB", b as f64 / 1_048_576.0)
    } else {
        format!("{:.2} GiB", b as f64 / 1_073_741_824.0)
    }
}

/// `downloaded / total`, or just the downloaded size, or nothing before any progress.
pub(crate) fn size_text(downloaded: Option<u64>, total: Option<u64>) -> String {
    match (downloaded, total) {
        (Some(d), Some(t)) => format!("{} / {}", fmt_bytes(d), fmt_bytes(t)),
        (Some(d), None) => fmt_bytes(d),
        _ => String::new(),
    }
}

/// Speed and ETA joined by `" · "`; missing parts are omitted.
pub(crate) fn rate_text(speed: Option<f64>, eta: Option<u64>) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(s) = speed {
        parts.push(format!("{}/s", fmt_bytes(s.round() as u64)));
    }
    if let Some(e) = eta {
        parts.push(format!("ETA {}", format_duration(Duration::from_secs(e))));
    }
    parts.join(" · ")
}

pub(crate) fn bar_fraction(percent: Option<f32>) -> f32 {
    percent.map_or(0.0, |p| (p / 100.0).clamp(0.0, 1.0))
}

/// One `(label, value)` pair per detail line, in display order.
pub(crate) fn details(r: &DownloadRow) -> Vec<(&'static str, String)> {
    let mut out: Vec<(&'static str, String)> = vec![("URL", r.url.clone())];
    if let DownloadState::Running { stage, retry, .. } = &r.state {
        if let Some(s) = stage {
            out.push(("Stage", s.clone()));
        }
        if let Some(t) = retry {
            out.push(("Retry", t.clone()));
        }
    }
    for f in &r.files {
        out.push(("File", f.display().to_string()));
    }
    out.push((
        "Keep video",
        if r.keep_video { "yes" } else { "no" }.to_string(),
    ));
    if let DownloadState::Failed(m) = &r.state {
        out.push(("Error", m.clone()));
    }
    out
}

/// The cause of a failed row, after the number of files that were saved all the same: one dead
/// link of a page or a list fails the whole download.
fn reason_text(cause: &str, saved: usize) -> String {
    let saved = match saved {
        0 => return if cause.trim().is_empty() { "" } else { cause }.to_string(),
        1 => "1 file was saved.".to_string(),
        n => format!("{n} files were saved."),
    };
    format!("{saved} {}", cause.trim()).trim_end().to_string()
}

/// Why a row failed, wrapped over the full width; past `REASON_ROWS` it ends in "…" and the
/// `Label` shows the whole text on hover.
fn reason_ui(ui: &mut egui::Ui, reason: &str, theme: &crate::theme::Theme) {
    let format = egui::TextFormat {
        font_id: egui::TextStyle::Body.resolve(ui.style()),
        color: theme.warn,
        ..Default::default()
    };
    let mut job = egui::text::LayoutJob::single_section(reason.to_string(), format);
    job.wrap.max_width = ui.available_width();
    job.wrap.max_rows = REASON_ROWS;
    // A galley, because a `Label` given the text would replace the wrap settings.
    let galley = ui.painter().layout_job(job);
    ui.add(egui::Label::new(galley));
}

/// One row: title, state and button; the address; why it failed; a progress line while running;
/// a collapsible Details block.
fn row_ui(ui: &mut egui::Ui, r: &DownloadRow, theme: &crate::theme::Theme) -> Option<RowButton> {
    let mut action = None;
    // Narrower cells in a narrow dialog; 68 points are left for the button and the gaps.
    let k = ((ui.available_width() - 68.0) / (TITLE_W + STATE_W)).clamp(0.2, 1.0);
    let (title_w, state_w) = (TITLE_W * k, STATE_W * k);
    ui.horizontal(|ui| {
        let title = capped(ui, title_w, egui::Label::new(row_label(r)).truncate());
        title.on_hover_text(&r.url);

        let state = state_text(&r.state);
        let warn = matches!(r.state, DownloadState::Failed(_))
            || matches!(r.state, DownloadState::Running { retry: Some(_), .. });
        let mut text = RichText::new(&state);
        if warn {
            text = text.color(theme.warn);
        }
        capped(ui, state_w, egui::Label::new(text).truncate()).on_hover_text(&state);

        if let Some(button) = row_button(&r.state) {
            let label = match button {
                RowButton::Cancel => "Cancel",
                RowButton::Retry => "Retry",
            };
            if ui.small_button(label).clicked() {
                action = Some(button);
            }
        }
    });

    // A row without a title has the address above; the blank line keeps the height.
    let address = if row_label(r) == r.url { " " } else { &r.url };
    ui.add(egui::Label::new(RichText::new(address).color(theme.text_dim)).truncate());
    if let DownloadState::Failed(m) = &r.state
        && let reason = reason_text(m, r.files.len())
        && !reason.is_empty()
    {
        reason_ui(ui, &reason, theme);
    }

    if let DownloadState::Running {
        percent,
        downloaded,
        total,
        speed,
        eta_secs,
        ..
    } = &r.state
    {
        ui.horizontal(|ui| {
            capped(
                ui,
                title_w,
                egui::ProgressBar::new(bar_fraction(*percent))
                    .desired_width(title_w)
                    .desired_height(14.0)
                    .text(size_text(*downloaded, *total))
                    .animate(percent.is_none()),
            );
            capped(
                ui,
                state_w,
                egui::Label::new(rate_text(*speed, *eta_secs)).truncate(),
            );
        });
    }

    // Its own colour: nothing is filled under a header, whatever its state.
    egui::CollapsingHeader::new(RichText::new("Details").color(theme.text))
        .id_salt(("dl-details", r.id))
        .show(ui, |ui| details_ui(ui, r, theme));
    action
}

/// One Details line: the key in `dim`, the value in the theme's normal text colour.
/// `PLACEHOLDER` makes the `Label` paint the value with `visuals.text_color()`
/// (`theme.text`), so the value never falls back to epaint's fixed `GRAY`.
fn detail_line(k: &str, v: &str, font: &egui::FontId, dim: egui::Color32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.append(
        &format!("{k}: "),
        0.0,
        egui::TextFormat {
            font_id: font.clone(),
            color: dim,
            ..Default::default()
        },
    );
    job.append(
        v,
        0.0,
        egui::TextFormat {
            font_id: font.clone(),
            color: egui::Color32::PLACEHOLDER,
            ..Default::default()
        },
    );
    job
}

/// The Details block: one wrapping line per pair, the label dimmed.
fn details_ui(ui: &mut egui::Ui, r: &DownloadRow, theme: &crate::theme::Theme) {
    let font = ui
        .style()
        .text_styles
        .get(&egui::TextStyle::Body)
        .cloned()
        .unwrap_or_default();
    for (k, v) in details(r) {
        ui.label(detail_line(k, &v, &font, theme.text_dim));
    }
}

pub(crate) fn row_label(r: &DownloadRow) -> &str {
    match &r.title {
        Some(t) if !t.trim().is_empty() => t,
        _ => &r.url,
    }
}

/// Name, text and false for a failure: yt-dlp, ffmpeg, mpv.
pub(crate) fn tool_lines(t: &ToolStatus) -> [(&'static str, String, bool); 3] {
    let line = |name: &'static str, r: &Option<Result<String, String>>| match r {
        Some(Ok(v)) => (name, v.clone(), true),
        Some(Err(e)) => (name, format!("unavailable: {e}"), false),
        None => (name, "checking…".to_string(), true),
    };
    [
        line("yt-dlp", &t.ytdlp),
        line("ffmpeg", &t.ffmpeg),
        line("mpv", &t.mpv),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(title: Option<&str>) -> DownloadRow {
        DownloadRow {
            id: 1,
            url: "https://x/y".into(),
            title: title.map(String::from),
            state: DownloadState::Queued,
            keep_video: false,
            files: vec![],
        }
    }

    fn running(stage: Option<&str>, retry: Option<&str>) -> DownloadState {
        DownloadState::Running {
            percent: Some(41.6),
            stage: stage.map(String::from),
            downloaded: None,
            total: None,
            speed: None,
            eta_secs: None,
            retry: retry.map(String::from),
        }
    }

    #[test]
    fn state_text_cases() {
        assert_eq!(state_text(&DownloadState::Queued), "queued");
        assert_eq!(state_text(&running(None, None)), "downloading");
        assert_eq!(state_text(&running(Some("Merger"), None)), "Merger");
        assert_eq!(
            state_text(&running(Some("Merger"), Some("Retrying (1/3)"))),
            "retrying: Retrying (1/3)"
        );
        assert_eq!(state_text(&DownloadState::Done), "done");
        assert_eq!(state_text(&DownloadState::Failed("boom".into())), "failed");
        assert_eq!(state_text(&DownloadState::Cancelled), "cancelled");
    }

    #[test]
    fn row_button_by_state() {
        assert_eq!(row_button(&DownloadState::Queued), Some(RowButton::Cancel));
        assert_eq!(
            row_button(&running(None, None)),
            Some(RowButton::Cancel),
            "running"
        );
        assert_eq!(row_button(&DownloadState::Done), None);
        assert_eq!(
            row_button(&DownloadState::Failed("x".into())),
            Some(RowButton::Retry)
        );
        assert_eq!(
            row_button(&DownloadState::Cancelled),
            Some(RowButton::Retry)
        );
    }

    #[test]
    fn formats_bytes_sizes_rate() {
        assert_eq!(fmt_bytes(0), "0 B");
        assert_eq!(fmt_bytes(1023), "1023 B");
        assert_eq!(fmt_bytes(1024), "1 KiB");
        assert_eq!(fmt_bytes(1_048_576), "1.0 MiB");
        assert_eq!(fmt_bytes(1_610_612_736), "1.50 GiB");

        assert_eq!(size_text(Some(1024), Some(1_048_576)), "1 KiB / 1.0 MiB");
        assert_eq!(size_text(Some(1024), None), "1 KiB");
        assert_eq!(size_text(None, Some(1024)), "");
        assert_eq!(size_text(None, None), "");

        assert_eq!(rate_text(Some(51234.5), Some(65)), "50 KiB/s · ETA 1:05");
        assert_eq!(rate_text(Some(1024.0), None), "1 KiB/s");
        assert_eq!(rate_text(None, Some(65)), "ETA 1:05");
        assert_eq!(rate_text(None, None), "");

        assert_eq!(bar_fraction(None), 0.0);
        assert_eq!(bar_fraction(Some(150.0)), 1.0);
        assert_eq!(bar_fraction(Some(-5.0)), 0.0);
        assert!((bar_fraction(Some(42.0)) - 0.42).abs() < 1e-6);
    }

    #[test]
    fn details_rows() {
        let mut run = row(Some("Song"));
        run.state = running(Some("Merger"), Some("Retrying (1/3)"));
        run.keep_video = true;
        run.files = vec!["/m/a.opus".into(), "/m/b.opus".into()];
        assert_eq!(
            details(&run),
            vec![
                ("URL", "https://x/y".to_string()),
                ("Stage", "Merger".to_string()),
                ("Retry", "Retrying (1/3)".to_string()),
                ("File", "/m/a.opus".to_string()),
                ("File", "/m/b.opus".to_string()),
                ("Keep video", "yes".to_string()),
            ]
        );

        let mut failed = row(None);
        failed.state = DownloadState::Failed("boom".into());
        failed.files = vec!["/m/a.opus".into(), "/m/b.opus".into()];
        assert_eq!(
            details(&failed),
            vec![
                ("URL", "https://x/y".to_string()),
                ("File", "/m/a.opus".to_string()),
                ("File", "/m/b.opus".to_string()),
                ("Keep video", "no".to_string()),
                ("Error", "boom".to_string()),
            ]
        );
    }

    #[test]
    fn details_value_uses_theme_text_not_gray() {
        let font = egui::FontId::proportional(12.0);
        let dim = egui::Color32::from_rgb(1, 2, 3);
        let job = detail_line("URL", "https://x/y", &font, dim);
        assert_eq!(job.sections.len(), 2);
        assert_eq!(job.sections[0].format.color, dim, "key is dimmed");
        let value = job.sections[1].format.color;
        assert_eq!(
            value,
            egui::Color32::PLACEHOLDER,
            "value lets the Label use the theme text colour"
        );
        assert_ne!(
            value,
            egui::Color32::GRAY,
            "value must not use the GRAY default"
        );
    }

    #[test]
    fn row_label_prefers_title() {
        assert_eq!(row_label(&row(Some("Song"))), "Song");
        assert_eq!(row_label(&row(Some("  "))), "https://x/y");
        assert_eq!(row_label(&row(None)), "https://x/y");
    }

    #[test]
    fn tool_lines_ok_and_err() {
        let t = ToolStatus {
            ytdlp: Some(Ok("2025.10.22".into())),
            ffmpeg: Some(Err("not found".into())),
            mpv: None,
        };
        let l = tool_lines(&t);
        assert_eq!(l[0], ("yt-dlp", "2025.10.22".to_string(), true));
        assert_eq!(
            l[1],
            ("ffmpeg", "unavailable: not found".to_string(), false)
        );
        assert_eq!(l[2], ("mpv", "checking…".to_string(), true));
    }

    /// The texts that `row_ui` paints for `r` in a dialog `width` wide, and the height it takes.
    fn paint_row(r: &DownloadRow, width: f32) -> (Vec<egui::epaint::TextShape>, f32) {
        fn texts(s: &egui::Shape, out: &mut Vec<egui::epaint::TextShape>) {
            match s {
                egui::Shape::Vec(v) => v.iter().for_each(|s| texts(s, out)),
                egui::Shape::Text(t) => out.push(t.clone()),
                _ => {}
            }
        }
        let ctx = egui::Context::default();
        let theme = crate::theme::Theme::winamp();
        let (mut found, mut height) = (Vec::new(), 0.0);
        // Three frames settle sizes.
        for _ in 0..3 {
            let out = ctx.run_ui(screen(), |ui| {
                ui.set_width(width);
                height = ui.scope(|ui| row_ui(ui, r, &theme)).response.rect.height();
            });
            found.clear();
            out.shapes.iter().for_each(|c| texts(&c.shape, &mut found));
            out.drop_without_applying_deltas();
        }
        (found, height)
    }

    fn screen() -> egui::RawInput {
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            )),
            ..Default::default()
        }
    }

    #[track_caller]
    fn text<'a>(found: &'a [egui::epaint::TextShape], t: &str) -> &'a egui::epaint::TextShape {
        let mut it = found.iter().filter(|s| s.galley.text() == t);
        let first = it.next().unwrap_or_else(|| panic!("no text {t:?}"));
        assert!(it.next().is_none(), "{t:?} painted twice");
        first
    }

    #[test]
    fn a_row_shows_title_then_address() {
        let dim = crate::theme::Theme::winamp().text_dim;
        let (found, _) = paint_row(&row(Some("Song")), 520.0);
        let (title, url) = (text(&found, "Song"), text(&found, "https://x/y"));
        assert!(title.pos.y < url.pos.y, "{} and {}", title.pos, url.pos);
        assert_eq!(url.galley.job.sections[0].format.color, dim);

        for title in [None, Some("  ")] {
            let (found, _) = paint_row(&row(title), 520.0);
            text(&found, "https://x/y");
        }
    }

    #[test]
    fn a_failed_row_shows_its_reason() {
        let warn = crate::theme::Theme::winamp().warn;
        // The warn texts of a row, without its state.
        let reasons = |state: DownloadState| {
            let mut r = row(Some("Song"));
            r.state = state;
            let (found, height) = paint_row(&r, 520.0);
            let reasons: Vec<egui::epaint::TextShape> = found
                .into_iter()
                .filter(|s| s.galley.job.sections[0].format.color == warn)
                .filter(|s| s.galley.text() != "failed")
                .collect();
            (reasons, height)
        };

        let long = "no such video ".repeat(15);
        let (found, _) = reasons(DownloadState::Failed(long.clone()));
        assert_eq!(found.len(), 1);
        let galley = &found[0].galley;
        assert_eq!(galley.text(), long);
        assert!(galley.rows.len() > 1, "{} rows", galley.rows.len());
        assert!(!galley.elided);
        assert!(galley.size().x > STATE_W && galley.size().x <= 520.0);

        assert_eq!(reason_text("dead", 0), "dead");
        assert_eq!(reason_text("dead", 1), "1 file was saved. dead");
        assert_eq!(reason_text(" ", 5), "5 files were saved.");

        let (found, _) = reasons(DownloadState::Failed("e".repeat(5000)));
        assert_eq!(found[0].galley.rows.len(), 10);
        assert!(found[0].galley.elided);

        let (found, blank) = reasons(DownloadState::Failed("  ".into()));
        assert!(found.is_empty());
        let (found, cancelled) = reasons(DownloadState::Cancelled);
        assert!(found.is_empty());
        assert!((blank - cancelled).abs() < 0.01, "{blank} and {cancelled}");
        for state in [DownloadState::Queued, DownloadState::Done] {
            assert!(reasons(state).0.is_empty());
        }
    }

    #[test]
    fn a_cut_reason_is_whole_in_one_tooltip() {
        let reason = format!("{}the end", "e".repeat(5000));
        let mut r = row(Some("Song"));
        r.state = DownloadState::Failed(reason.clone());
        let ctx = egui::Context::default();
        let theme = crate::theme::Theme::winamp();
        let at = egui::pos2(40.0, 60.0);
        let mut whole = 0;
        for i in 0..20 {
            let mut input = screen();
            input.time = Some(f64::from(i) * 0.2);
            if i == 2 {
                input.events = vec![egui::Event::PointerMoved(at)];
            }
            let out = ctx.run_ui(input, |ui| {
                ui.set_width(520.0);
                row_ui(ui, &r, &theme);
            });
            whole = out
                .shapes
                .iter()
                .filter(|c| {
                    matches!(&c.shape, egui::Shape::Text(t)
                        if t.galley.text() == reason && !t.galley.elided)
                })
                .count();
            out.drop_without_applying_deltas();
        }
        assert_eq!(whole, 1, "tooltips with the whole reason");
    }

    #[test]
    fn a_running_row_keeps_its_height() {
        let bare = DownloadState::Running {
            percent: None,
            stage: None,
            downloaded: None,
            total: None,
            speed: None,
            eta_secs: None,
            retry: None,
        };
        let full = DownloadState::Running {
            percent: Some(42.0),
            stage: Some("Merger".into()),
            downloaded: Some(1_610_612_736),
            total: Some(2_147_483_648),
            speed: Some(51234.5),
            eta_secs: Some(65),
            retry: None,
        };
        for width in [520.0, 308.0] {
            let height = |title: Option<&str>, state: &DownloadState| {
                let mut r = row(title);
                r.state = state.clone();
                paint_row(&r, width).1
            };
            let first = height(None, &bare);
            for (what, h) in [
                ("title", height(Some("Song"), &bare)),
                ("blank title", height(Some("  "), &bare)),
                (
                    "stage",
                    height(Some("Song"), &running(Some("Merger"), None)),
                ),
                (
                    "retry",
                    height(Some("Song"), &running(None, Some(&"r".repeat(300)))),
                ),
                ("progress", height(Some("Song"), &full)),
            ] {
                assert!((h - first).abs() < 0.01, "{what} at {width}: {h}, {first}");
            }
        }
    }

    #[test]
    fn rows_fit_modal_width() {
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 800.0),
            )),
            ..Default::default()
        };
        let theme = crate::theme::Theme::winamp();
        // The dialog at its full width, and in a 340-point window.
        for width in [520.0, 308.0] {
            rows_fit(&ctx, &input, &theme, width);
        }
    }

    fn rows_fit(
        ctx: &egui::Context,
        input: &egui::RawInput,
        theme: &crate::theme::Theme,
        width: f32,
    ) {
        // Every frame paints in the same ctx; three frames settle sizes.
        let frame = |draw: &mut dyn FnMut(&mut egui::Ui) -> f32| {
            let (mut right, mut container_right) = (0.0, 0.0);
            for _ in 0..3 {
                ctx.run_ui(input.clone(), |ui| {
                    ui.set_width(width);
                    container_right = ui.max_rect().right();
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        right = draw(ui);
                    });
                })
                .drop_without_applying_deltas();
            }
            (right, container_right)
        };

        // (a) a failed row: a 500-char title, a 300-char address and a 300-char cause.
        let mut failed = row(Some(&"t".repeat(500)));
        failed.url = "u".repeat(300);
        failed.state = DownloadState::Failed("e".repeat(300));
        let mut title_w = 0.0;
        let mut draw = |ui: &mut egui::Ui| {
            // Measure the title cell exactly as `row_ui` draws it in the full-width dialog.
            if width == 520.0 {
                title_w = capped(ui, TITLE_W, egui::Label::new("t".repeat(500)).truncate())
                    .rect
                    .width();
            }
            row_ui(ui, &failed, theme);
            ui.min_rect().right()
        };
        let (right, container_right) = frame(&mut draw);
        assert!(
            right <= container_right + 0.5,
            "failed row at {width}: {right} > {container_right}"
        );
        assert!(width < 520.0 || title_w > TITLE_W - 10.0, "{title_w}");

        // (b) a running row with every field set, a 300-char address and retry text.
        let mut running_row = row(Some(&"t".repeat(500)));
        running_row.url = "u".repeat(300);
        running_row.state = DownloadState::Running {
            percent: Some(42.0),
            stage: Some("Merger".into()),
            downloaded: Some(1_610_612_736),
            total: Some(2_147_483_648),
            speed: Some(51234.5),
            eta_secs: Some(65),
            retry: Some("r".repeat(300)),
        };
        let mut draw = |ui: &mut egui::Ui| {
            row_ui(ui, &running_row, theme);
            ui.min_rect().right()
        };
        let (right, container_right) = frame(&mut draw);
        assert!(
            right <= container_right + 0.5,
            "running row at {width}: {right} > {container_right}"
        );

        // (c) details with a 300-char URL without spaces and two long file paths.
        let mut detailed = row(None);
        detailed.url = "u".repeat(300);
        detailed.files = vec![
            format!("/m/{}", "a".repeat(300)).into(),
            format!("/m/{}", "b".repeat(300)).into(),
        ];
        let mut draw = |ui: &mut egui::Ui| {
            details_ui(ui, &detailed, theme);
            ui.min_rect().right()
        };
        let (right, container_right) = frame(&mut draw);
        assert!(
            right <= container_right + 0.5,
            "details at {width}: {right} > {container_right}"
        );
    }
}
