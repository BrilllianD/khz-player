## 2026-12-22T19:32:23Z — Bronnikov Aleksandr

phase: -
decision: playlists_writable=false also stops the per-frame dirty-list mark_cfg in App::update
why: dirty lists that are never saved would otherwise trigger mark_cfg and a config save every debounce interval
evidence: measured: src/app/mod.rs:696-703
result: open

