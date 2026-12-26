## 2026-12-22T17:10:09Z — Bronnikov Aleksandr

Review 2026-12-22, context for the re-check: pickPlayer requires Array.isArray(players.values) (contrib/omarchy-plugin/Model.js:42); node tests pass plain arrays, but Quickshell's ObjectModel values under QV4 may not be a JS Array.

## 2026-12-26T02:09:58Z — Bronnikov Aleksandr

Cause proven live (Quickshell 0.3.2, offscreen, isolated bus, fake khz-player): Mpris.players.values is a V4Sequence, Array.isArray returns false, so pickPlayer always returns null, whether the player starts before or after the shell. Accepting any list with a numeric length fixes both orders and the binding updates. Script: ~/.claude/plans/khz-0.7/slice-3-live/run.sh

## 2026-12-26T02:09:58Z — Bronnikov Aleksandr

checked: confirmed

## 2026-12-26T02:17:14Z — Bronnikov Aleksandr

on it: slice 3 task 1

## 2026-12-26T02:23:00Z — Bronnikov Aleksandr

Fixed in 424129a, tests fe795d3. Live Quickshell finds the player started before or after the shell. Reviewed, approved.

