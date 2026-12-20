## 2026-12-20T11:47:46Z — Bronnikov Aleksandr

on it (slice 6 task 1: schema v7 added_at)

## 2026-12-20T13:42:17Z — Bronnikov Aleksandr

Slice 7 task 1 done in a97e2da: pure view model src/library/views.rs (Artist/Album, Album list, Folder tree, Track list, Genre/Artist/Album) plus sort_tracks, and the library_view/library_sort/library_sort_desc config keys with their tests. Panel untouched; Slice 16 wires it in.

## 2026-12-20T13:46:33Z — Bronnikov Aleksandr

Slice 7 task 2 (a4eaaf4): tests prove every view places each kept index exactly once (all/subset/empty keep), every TrackSort both directions, and ArtistAlbum equals ui::library_panel::refresh. Task 1 planted-defect reds were already from committed tests. Task 2 keeps 178 open; slice 16 finishes the wiring.

## 2026-12-20T13:58:43Z — Bronnikov Aleksandr

Progress (slice 16 Task 1): the panel now builds all five views from app.cfg.library_view through views::build, the header combo saves the chosen view, Track list column buttons save library_sort/library_sort_desc, and open state is keyed by stable node id. Ported panel tests, bench and lib.rs updated; gates green. Task 2 still owns the key-check tests.

## 2026-12-20T14:07:40Z — Bronnikov Aleksandr

a728b5c: committed tests pin that every view keeps the search and all tracks, open state follows node ids across rebuilds and view switches, and the saved view/sort restore from config; all gates green. Visual hand checks still need a display.

## 2026-12-20T14:09:00Z — Bronnikov Aleksandr

Amended the task commit to 0ece72f: it adds forced_open_still_uses_the_depth_zero_threshold so the committed tests go red on Task 1 step 9's threshold defect too. Gates rerun green: cargo test 664 passed, 3 ignored; both clippy runs clean; fmt check clean.

## 2026-12-20T14:13:58Z — Bronnikov Aleksandr

Fix wave (slice 16 review): refresh compares the cache key against borrowed inputs instead of allocating query/roots every frame (00c0543); new test pins no-rebuild and roots-only rebuild; lib-view-restore temp dir now removed by a drop guard. Gates: cargo test (665 passed, 3 ignored), clippy both feature sets, fmt --check.

