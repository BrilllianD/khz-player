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

