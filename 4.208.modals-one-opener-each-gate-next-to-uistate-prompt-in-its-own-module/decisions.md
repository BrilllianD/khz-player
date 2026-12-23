## 2026-12-23T01:17:09Z — Bronnikov Aleksandr

phase: -
decision: Modals keeps the field names settings_open and jobs_open (ui.modals.settings_open); confirm request and run move to App::request_confirm and App::run_confirm in src/app/playlists.rs
why: The Done-when grep 'settings_open = true|jobs_open = true' stays meaningful; the confirm action is playlist logic and 15a already gives App::clear_playlist
evidence: inferred: rg at 0c28516 shows 13 files read the six fields; confirm_dialog::run only calls delete_playlist and clear
result: open

