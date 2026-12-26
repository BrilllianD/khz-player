## 2026-12-22T17:10:09Z — Bronnikov Aleksandr

Review 2026-12-22 (epic 193, step 197): candidate cause. The download loop ends only when both pipes are closed by every holder (src/download.rs:405-440), with no stall limit; a descendant holding stdout/stderr or a silent yt-dlp keeps the row Running forever and blocks later downloads.

## 2026-12-26T02:35:16Z — Bronnikov Aleksandr

Live runs 2026-12-26, yt-dlp 2026.12.12, node as JS runtime (/etc/yt-dlp.conf: --js-runtimes node), the player's own arguments: aqz-KE-bpKQ audio 14 s, video 720p 8 s, both complete. No stall reproduced on this machine; the user's failing URL is still needed. The 2026-12-22 candidate cause is outdated: the loop now has STALL_LIMIT (300 s without any output line) and EXIT_DRAIN. Still open by reading: any line, retry warnings included, resets the stall clock.

## 2026-12-26T02:51:53Z — Bronnikov Aleksandr

Player side done and reviewed: d70dea9, 0992666, ffe7c76. A download without real progress for 300 s ends with the last retry or error reason and the queue goes on; media retries are visible (--no-quiet, checked live on YouTube with yt-dlp 2026.12.12); slow growth, announced pauses and silent disk work are kept. Why the user's videos stalled is still unknown: waiting for a failing URL or the user's confirmation. Known small gap: an ERROR line followed by silence can lose its reason text if a disk scan finds older growth within 30 s.

