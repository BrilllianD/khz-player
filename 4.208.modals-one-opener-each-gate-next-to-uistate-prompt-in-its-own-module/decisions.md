## 2026-12-23T01:17:09Z — Bronnikov Aleksandr

phase: -
decision: Modals keeps the field names settings_open and jobs_open (ui.modals.settings_open); confirm request and run move to App::request_confirm and App::run_confirm in src/app/playlists.rs
why: The Done-when grep 'settings_open = true|jobs_open = true' stays meaningful; the confirm action is playlist logic and 15a already gives App::clear_playlist
evidence: inferred: rg at 0c28516 shows 13 files read the six fields; confirm_dialog::run only calls delete_playlist and clear
result: open

## 2026-12-23T01:17:09Z — Bronnikov Aleksandr

phase: -
decision: Global shortcut gate becomes App::frame_keys(ctx) -> Vec<Action> so the key check drives the production gate without eframe::Frame
why: App::logic needs eframe::Frame and cannot run in a unit test
evidence: measured: src/app/mod.rs:753 fn logic(&mut self, ctx, _frame: &mut eframe::Frame)
result: open

