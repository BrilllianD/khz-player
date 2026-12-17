## 2026-12-17T01:39:07Z — Bronnikov Aleksandr

phase: -
decision: While backend is Video, each frame drains the engine tap, zeroes the sample history and updates the spectrum inactive; animation-rate repaint only when the engine plays or bars are not idle.
why: Smallest fix: no mpv sample tap; scope also stops showing a frozen frame; clearing every frame also discards engine tail samples written after Stop.
evidence: inferred: src/app/mod.rs:605-610 feeds/updates regardless of backend; src/ui/main_panel.rs:154 draws recent() while playing
result: open

## 2026-12-17T02:14:45Z — Bronnikov Aleksandr

phase: -
decision: clear history every video frame in tick_spectrum, not only in load_video
why: also drops engine tail samples written after Stop
evidence: inferred: plan
result: open

