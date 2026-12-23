## 2026-12-23T02:25:25Z — Bronnikov Aleksandr

phase: -
decision: One free fn crate::app::expand_roots(&[PathBuf]) -> Vec<PathBuf> next to expand_tilde; App::library_roots calls it, downloads::expanded_roots is deleted, library_panel::refresh calls it on Spec.roots; non-root expand_tilde callers stay
why: ui::library_panel::refresh has no App, only raw Spec.roots (kept raw in the cache key), so the shared helper must take a slice, not &self
evidence: measured: grep at HEAD 5a69131 shows 5 inline root expansions incl. src/ui/library_panel.rs:143-146 working on spec.roots
result: open

## 2026-12-23T02:43:28Z — Bronnikov Aleksandr

phase: -
decision: Added a second Album Artist track (different track artist) to album_artist_preferred_and_untagged_go_to_unknown
why: The planned planted defect (group_keys keyed on the track artist) left the existing fixture green, because every track artist and group artist there split the runs the same way
evidence: measured: cargo test views stayed 11/11 on the defect before the added track, 10/11 after
result: open

