## 2026-12-28T20:45:30Z — Bronnikov Aleksandr

phase: -
decision: One hint with Rescan covers every state with music folders but no tracks (none found, all folders missing, no database); adding a folder still starts no scan
why: Telling them apart needs disk probing per frame; the scan's own message already gives the reason
evidence: inferred: start_scan and scanner.rs read at 4b107d6
result: open

## 2026-12-29T13:38:59Z — claude

phase: -
decision: A folder inside a listed one is added and scanned; only the same folder counts as already covered
why: its drive may have been mounted since the last scan, and equal paths never double
evidence: inferred: slice-7.md, Task 2
result: open

## 2026-12-29T13:38:59Z — claude

phase: -
decision: A scan cut off by closing the player is not resumed at the next start, as today
why: smallest change; Rescan picks up the rest, and folder watching (255) comes in 0.8.0
evidence: inferred: slice-7.md, Task 2
result: open

