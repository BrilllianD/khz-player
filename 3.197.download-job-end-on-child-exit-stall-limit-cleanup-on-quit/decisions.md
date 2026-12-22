## 2026-12-22T20:05:14Z — Bronnikov Aleksandr

phase: -
decision: One cancel grace for user cancel and quit: KILL_AFTER drops from 3 s to 1 s
why: C4/D14 needs SIGKILL 1 s after SIGTERM on quit; the job cannot tell quit from cancel without a new channel, and yt-dlp (Python, default SIGTERM action) and ffmpeg die well within 1 s
evidence: inferred: src/download.rs:29,396-410; recheck-g3 open question 3
result: open

## 2026-12-22T20:05:14Z — Bronnikov Aleksandr

phase: -
decision: Start-up job-* sweep runs in main.rs only when this process holds the instance lock; lib.rs re-exports download::{sweep_stale_jobs, temp_root}
why: If the lock could not be taken (error path) another instance may own live job dirs; App::new cannot see the lock
evidence: measured: src/main.rs:108-127 lock outcomes; src/lib.rs keeps download private
result: open

## 2026-12-22T20:05:14Z — Bronnikov Aleksandr

phase: -
decision: On child exit the loop keeps reading for EXIT_DRAIN 300 ms (or until both pipes close), then SIGKILLs the group; stall timer resets on every line from either pipe
why: Breaking at try_wait loses a last KHZ|F line still in the pipe; a stall timer measured from start would kill long chatty downloads
evidence: inferred: recheck-g3 RY9 planted defect
result: open

