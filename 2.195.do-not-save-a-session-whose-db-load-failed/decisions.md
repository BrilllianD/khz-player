## 2026-12-22T19:32:23Z — Bronnikov Aleksandr

phase: -
decision: playlists_writable=false also stops the per-frame dirty-list mark_cfg in App::update
why: dirty lists that are never saved would otherwise trigger mark_cfg and a config save every debounce interval
evidence: measured: src/app/mod.rs:696-703
result: open

## 2026-12-22T19:32:23Z — Bronnikov Aleksandr

phase: -
decision: The save gate is tested on an extracted persist::save_lists(db, writable, playlists) with db::open_memory, not on App
why: no App harness until Slice 4; C2 fixes the gate semantics, not the seam
evidence: measured: src/app/persist.rs:15-18 save_now match
result: open

