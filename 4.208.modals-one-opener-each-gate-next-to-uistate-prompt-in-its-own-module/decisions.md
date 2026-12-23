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

## 2026-12-23T01:17:09Z — Bronnikov Aleksandr

phase: -
decision: App::submit_prompt(kind, text, keep_video) -> bool returns false for blank text; the dialog restores the prompt with focus; all 7 kinds are tested through App::for_test
why: Keeps the blank-text rule out of the UI module and testable; cfg(test) project_dirs() is None, so preset and adder writes go to the temp fallback dir
evidence: measured: src/config.rs:287-290 cfg(test) project_dirs returns None; src/ui/mod.rs:233-238 blank check
result: open

## 2026-12-23T02:09:32Z — Bronnikov Aleksandr

phase: -
decision: Re-export Modals from app under #[allow(unused_imports)]
why: The slice 16a plan fixes the re-export next to UiState for later slices, but nothing names it through app yet and clippy runs with -D warnings; dropping the re-export was the rejected alternative
evidence: measured: cargo build warns unused import Modals at src/app/mod.rs without the allow
result: open

