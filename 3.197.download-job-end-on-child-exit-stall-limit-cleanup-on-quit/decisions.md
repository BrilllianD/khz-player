## 2026-12-22T20:05:14Z — Bronnikov Aleksandr

phase: -
decision: One cancel grace for user cancel and quit: KILL_AFTER drops from 3 s to 1 s
why: C4/D14 needs SIGKILL 1 s after SIGTERM on quit; the job cannot tell quit from cancel without a new channel, and yt-dlp (Python, default SIGTERM action) and ffmpeg die well within 1 s
evidence: inferred: src/download.rs:29,396-410; recheck-g3 open question 3
result: open

