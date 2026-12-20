## 2026-12-20T10:39:39Z — Bronnikov Aleksandr

phase: -
decision: 0.5.0: library views land before multi-select (177); view model is pure src/library/views.rs (Node tree + loose tracks), LibraryView/TrackSort enums in src/config.rs
why: selection is written once over the generic row list instead of being rewritten for four views; pure model is unit-testable without egui
evidence: inferred: src/ui/library_panel.rs Row/Cache are Artist>Album specific (lines 239-300)
result: open

## 2026-12-20T11:06:27Z — Bronnikov Aleksandr

phase: -
decision: Schema v7 tracks.added_at: first insert stores unixepoch() (SQL clock, not Track.added_at); ON CONFLICT keeps an existing value and only fills a NULL from excluded.mtime when >= 0
why: Date added means when the track entered the library, which cp -p or rsync -a mtimes do not show; filling NULLs from the file mtime on rescan completes the Q2 backfill for rows that were stale at migration time
evidence: inferred: upsert_track in src/library/db.rs is the only writer of track rows (scanner apply_read, downloads upsert_one)
result: open

