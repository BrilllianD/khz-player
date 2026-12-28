## 2026-12-28T20:45:30Z — Bronnikov Aleksandr

phase: -
decision: A row tooltip shows only for the row the pointer itself reached (moved or wheel-scrolled there), never while a button is down; a fitting playlist title has no tooltip
why: Keyboard scroll, playback and rescan bring other rows under a resting pointer; album and path are in File info
evidence: inferred: egui should_show_tooltip covers menus, clicks and wheel scroll, not these
result: open

