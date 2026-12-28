## 2026-12-27T21:34:10Z — Bronnikov Aleksandr

phase: -
decision: About shows the version of libmpv, not of the mpv program
why: the player uses the library; the program may be missing or differ
evidence: measured: reading mpv-version from a fresh core took 4 ms and opened no window
result: open

## 2026-12-27T21:34:10Z — Bronnikov Aleksandr

phase: -
decision: Each tool is probed by its own job with a 5 s limit, for About, Downloads and Settings
why: one job for all tools has no time limit, so a hung yt-dlp hides ffmpeg
evidence: inferred: probe_tools runs both in turn without a timeout
result: open

## 2026-12-27T21:34:10Z — Bronnikov Aleksandr

phase: -
decision: The project link is opened with xdg-open, not with the links feature of eframe
why: no new dependency, and a failed start can be shown as a toast
evidence: inferred: webbrowser is not in Cargo.lock
result: open

## 2026-12-28T08:10:52Z — Bronnikov Aleksandr

phase: -
decision: The version in the title strip is a click-only area over the strip's drag area, not a button or a click-and-drag widget
why: egui then gives the click to the version and the drag to the strip, so a press is either a click or a window move; no signature changes
evidence: inferred: egui 0.36.2 hit_test_on_close returns both widgets; interact starts the drag only when is_decidedly_dragging
result: open

