## 2026-12-22T17:10:09Z — Bronnikov Aleksandr

Review 2026-12-22 (epic 193, step 197): candidate cause. The download loop ends only when both pipes are closed by every holder (src/download.rs:405-440), with no stall limit; a descendant holding stdout/stderr or a silent yt-dlp keeps the row Running forever and blocks later downloads.

