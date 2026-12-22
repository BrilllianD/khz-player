## 2026-12-22T17:10:09Z — Bronnikov Aleksandr

Review 2026-12-22, context for the re-check: pickPlayer requires Array.isArray(players.values) (contrib/omarchy-plugin/Model.js:42); node tests pass plain arrays, but Quickshell's ObjectModel values under QV4 may not be a JS Array.

