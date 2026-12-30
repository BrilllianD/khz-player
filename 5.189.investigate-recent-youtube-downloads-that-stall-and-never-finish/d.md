## 2026-12-22T17:10:09Z — Bronnikov Aleksandr

Review 2026-12-22 (epic 193, step 197): candidate cause. The download loop ends only when both pipes are closed by every holder (src/download.rs:405-440), with no stall limit; a descendant holding stdout/stderr or a silent yt-dlp keeps the row Running forever and blocks later downloads.

## 2026-12-26T02:35:16Z — Bronnikov Aleksandr

Live runs 2026-12-26, yt-dlp 2026.12.12, node as JS runtime (/etc/yt-dlp.conf: --js-runtimes node), the player's own arguments: aqz-KE-bpKQ audio 14 s, video 720p 8 s, both complete. No stall reproduced on this machine; the user's failing URL is still needed. The 2026-12-22 candidate cause is outdated: the loop now has STALL_LIMIT (300 s without any output line) and EXIT_DRAIN. Still open by reading: any line, retry warnings included, resets the stall clock.

## 2026-12-26T02:51:53Z — Bronnikov Aleksandr

Player side done and reviewed: d70dea9, 0992666, ffe7c76. A download without real progress for 300 s ends with the last retry or error reason and the queue goes on; media retries are visible (--no-quiet, checked live on YouTube with yt-dlp 2026.12.12); slow growth, announced pauses and silent disk work are kept. Why the user's videos stalled is still unknown: waiting for a failing URL or the user's confirmation. Known small gap: an ERROR line followed by silence can lose its reason text if a disk scan finds older growth within 30 s.

## 2026-12-27T00:43:50Z — Bronnikov Aleksandr

Hand checks of 2026-12-27 on main 5f77b23, yt-dlp 2026.12.12: with the network off for a minute the row shows `retrying: ...` and the download finishes; with two jobs the first fails after 3 min 45 s with a reason and the second finishes (local HTTP server). YouTube: audio of `jNQXAC9IVRw` in under 10 s, an hour-long 1080p video joined to the end (with the format sort of 243 corrected by a wrapper). The link that used to stall is not known (user, 2026-12-27), so this stays open and does not hold 0.6.2.

## 2026-12-30T19:54:22Z — Bronnikov Aleksandr

Probable cause, found 2026-12-30: a player started from the launcher has no proxy variables, and YouTube does not answer here without the proxy (measured: read timeouts without it, 4 s with it, yt-dlp 2026.12.12). The fix is in 310. The text of the user's failed attempt was not logged, so this rests on a reproduction. Left open until the user confirms.

