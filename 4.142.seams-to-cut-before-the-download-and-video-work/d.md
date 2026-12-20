## 2026-11-27T21:15:40Z — Bronnikov Aleksandr

Partly done by epic 148 (Part C): scanner and adder run on job::Job with progress, terminal event, cancel and end-on-disconnect (slice 2); src/ui has no audio.send/audio.shared, all engine calls go through src/app/transport.rs (slice 8); App::modal_open() feeds the shortcut gate (slice 6). Still open: Shared is pub outside audio (src/audio/mod.rs:6,70), settings write cfg directly (grep count 20 in src/ui), art::find has 2 call sites (two cover pipelines).

## 2026-12-20T11:19:31Z — Bronnikov Aleksandr

Slice 3 task 1: 463bfb3 keeps Shared private behind AudioHandle setters; mod shared and the shared field are private, src/app/ uses the seven AudioHandle methods, RG_* re-exported from audio. Done-grep `.shared|audio::shared|shared::` outside src/audio prints nothing. Not closing: other 142 parts remain.

## 2026-12-20T12:35:59Z — Bronnikov Aleksandr

on it

## 2026-12-20T12:40:37Z — Bronnikov Aleksandr

Slice 12 Task 1 is in commit 9a83cde: both covers now use the one lookup thread. CoverRequest/CoverAnswer carry a CoverSlot and a per-slot generation; cover_worker answers the last request of each slot with Now first; handle_cover_events filters through fresh_answers and CoverGens::is_current. The info answer lands in UiState::info_art and CoverTexture is decode-only, so art::find has one call site outside tests (start_cover_worker). Task 2 adds the key-check tests. Task kept open for the rest of yman 142. Report: ~/mem/projects/khz-player/runs/khz-0.5.0/slice-12-task-1-report.md

## 2026-12-20T12:43:13Z — Bronnikov Aleksandr

on it

## 2026-12-20T12:45:32Z — Bronnikov Aleksandr

Slice 12 Task 2: key-check tests committed in 791ddc6 (stale answer dropped for both slots, separate slot generations, worker answers the last request per slot). Task 1's planted defects now go red on committed tests. 142 stays open for its remaining seams.

## 2026-12-20T12:49:37Z — Bronnikov Aleksandr

Slice 13 Task 1: App::update_cfg added in src/app/persist.rs; every config write in src/ui/ goes through it (settings, EQ header, library width, library_roots.remove). C3 grep prints 0 for every src/ui file. Task 2 (source-scan key check) still open.

## 2026-12-20T12:50:45Z — Bronnikov Aleksandr

Slice 13 Task 1 committed: 79a64fb refactor: write config through App::update_cfg in the UI.

## 2026-12-20T12:55:11Z — Bronnikov Aleksandr

C3 done: 082b8e6 adds the source-scan key check in src/app/persist.rs (cfg_writes, ui_never_writes_cfg_directly, update_cfg_marks_dirty). The C3 grep prints :0 for all 13 files of src/ui/. Still open in this task: scanner and adder on one job type with progress, terminal event, cancel handle and end-on-disconnect; engine-only atomics hidden outside src/audio. src/ui has no audio.send or audio.shared, one App::modal_open() feeds the gate, and art::find has one call site outside tests (src/app/events.rs:638).

## 2026-12-20T13:00:35Z — Bronnikov Aleksandr

All Done-when items met. Correction to the slice 13 Task 2 comment: scanner and adder already run on job::Job with progress, terminal event, cancel and end-on-disconnect (epic 148 Part C, slice 2), and engine-only atomics are private to src/audio since 463bfb3 (slice 3). Remaining items closed in 0.5.0: art::find has one call site (791ddc6, slice 12); src/ui never writes cfg directly, enforced by the source-scan test in src/app/persist.rs (082b8e6, fix 2225fcd, slice 13). Reviews approved; findings in ~/mem/projects/khz-player/runs/khz-0.5.0/slice-1{2,3}-findings.md.

