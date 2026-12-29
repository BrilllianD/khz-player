## 2026-12-29T13:43:20Z — claude

phase: -
decision: New optional config field window.library_shown
why: with the player's width alone a window closed at 820 would open at 980
evidence: inferred: khz-0.7.3/outline-constraints.md C4
result: open

## 2026-12-29T15:52:18Z — claude

phase: -
decision: No guard for the library in the playlist's place: the rule 'nothing is saved under 560' already refuses it; a test proves it
why: A second rule for the same case could drift from the first
evidence: inferred: remember_window at 5148e0f
result: open

