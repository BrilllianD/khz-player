## 2026-12-31T00:45:03Z — Bronnikov Aleksandr

phase: -
decision: A start-hold deadline (2 s from App::new) lets the held size follow the window after the first settled frame; the settle itself still ends at the first matching frame
why: Settling until the deadline would delay the too-small notice, keep 4 fps and lose the player's width after a library drag in the first 2 s
evidence: measured: in headless sway the first frame (11-20 ms) has 1300x800 and the tile comes at 30-54 ms; a prototype keeps 880x800, a late user resize is saved, all tests pass
result: open

