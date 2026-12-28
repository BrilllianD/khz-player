//! "About" modal (F1, or a click on the version in the title strip): version, licence, project
//! link, tool versions and the main keys.

use egui::{Id, Modal, RichText};

use super::{jobs_dialog, settings, widgets};
use crate::app::App;
use crate::shortcuts::{self, Action};

pub fn show(app: &mut App, ctx: &egui::Context) {
    if !app.ui.modals.about_open {
        return;
    }
    let theme = app.theme.clone();
    let tools = jobs_dialog::tool_lines(app.tool_status());
    let url = env!("CARGO_PKG_REPOSITORY");
    let name = |text: &str| RichText::new(text).color(theme.text_dim);

    let mut close = false;
    let mut link = false;
    let resp = Modal::new(Id::new("about")).show(ctx, |ui| {
        ui.set_width(460f32.min(ui.ctx().content_rect().width() - 32.0));
        widgets::title(ui, "About kHz player");
        ui.separator();
        let room = settings::body_room(ui);
        egui::ScrollArea::vertical()
            .auto_shrink([false, true])
            .max_height(room)
            // Without it the body gets the height of the last frame and grows line by line.
            .min_scrolled_height(room)
            .show(ui, |ui| {
                let grid = egui::Grid::new("about-grid")
                    .num_columns(2)
                    .spacing([8.0, 4.0])
                    // The least width of the tool grid below, so the values share one column.
                    .min_col_width(jobs_dialog::NAME_W);
                grid.show(ui, |ui| {
                    ui.label(name("Version"));
                    ui.label(env!("CARGO_PKG_VERSION"));
                    ui.end_row();
                    ui.label(name("License"));
                    ui.add(egui::Label::new(env!("CARGO_PKG_LICENSE")).wrap());
                    ui.end_row();
                    ui.label(name("Project"));
                    // `Link` has no wrap of its own, and a grid cell does not wrap by default.
                    // Set on the grid's `ui`: a scope in a cell takes all the free height.
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
                    link = ui.link(url).clicked();
                    ui.end_row();
                });
                widgets::title(ui, "Tools");
                jobs_dialog::tools_ui(ui, &tools, &theme);
                widgets::title(ui, "Keys");
                let keys = egui::Grid::new("about-keys")
                    .num_columns(2)
                    .spacing([8.0, 4.0]);
                keys.show(ui, |ui| {
                    for (keys, text) in shortcuts::main_keys() {
                        ui.label(name(&keys));
                        ui.add(egui::Label::new(text).wrap());
                        ui.end_row();
                    }
                });
            });
        ui.separator();
        if ui.button("Close").clicked() {
            close = true;
        }
    });
    // eframe is built without link support, so `ui.hyperlink` opens nothing.
    if link {
        app.open_link(url);
    }
    if close || resp.should_close() || shortcuts::pressed(ctx, Action::About) {
        app.ui.modals.about_open = false;
    }
}
