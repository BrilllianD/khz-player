## 2026-12-23T01:12:17Z — Bronnikov Aleksandr

phase: -
decision: Key check counts after_playlist_edit calls via a cfg(test) counter App.playlist_edits incremented in after_playlist_edit
why: no existing observable counts calls: cfg_changed records only at least once, prefetch commands need a loaded track
evidence: inferred: src/app/mod.rs:543 mark_cfg, src/app/playback.rs:216 refresh_prefetch returns early with now None
result: open

## 2026-12-23T01:12:17Z — Bronnikov Aleksandr

phase: -
decision: Move::target clamps from to n-1 before stepping; jump_dialog::step_cursor becomes an adapter target(Some(cursor),len,page).unwrap_or(0)
why: playlist and library already clamp first; one rule for all three; jump differs only for a stale cursor in the same frame as a query change
evidence: measured: src/playlist.rs:357-360, src/ui/library_panel.rs:618, src/ui/jump_dialog.rs:48-62
result: open

