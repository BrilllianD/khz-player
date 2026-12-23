## 2026-12-23T01:12:17Z — Bronnikov Aleksandr

phase: -
decision: Key check counts after_playlist_edit calls via a cfg(test) counter App.playlist_edits incremented in after_playlist_edit
why: no existing observable counts calls: cfg_changed records only at least once, prefetch commands need a loaded track
evidence: inferred: src/app/mod.rs:543 mark_cfg, src/app/playback.rs:216 refresh_prefetch returns early with now None
result: open

