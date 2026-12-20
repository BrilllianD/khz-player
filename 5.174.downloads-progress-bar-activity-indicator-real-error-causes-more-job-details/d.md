## 2026-12-17T01:01:24Z — Bronnikov Aleksandr

User decision 2026-12-17: after 0.4.0 (first feature of 0.5.0).

## 2026-12-20T11:33:48Z — Bronnikov Aleksandr

on it

## 2026-12-20T13:05:31Z — Bronnikov Aleksandr

Slice 14 Task 1 landed: f48bd65 feat: download rows with progress, cause, Retry and details (yman 174). Jobs modal rows now fixed-cell lines with Cancel/Retry, progress bar + size + speed/ETA, and a Details block; gates green. Task 2 (title-strip indicator) remains.

## 2026-12-20T13:14:20Z — Bronnikov Aleksandr

Task 2 (activity indicator) is committed as b5b6fbc: the title strip shows app.download_label() left of the gear button, red while a running row is retrying, hover text 'Downloads: N active', click sets app.ui.jobs_open; hidden when the label is None. The playlist footer label is unchanged. Task 3 (the key check) still remains, so the task stays open.

## 2026-12-20T13:17:59Z — Bronnikov Aleksandr

7b4bcc9: key check test proves the slice end to end: a fake yt-dlp failure lands in a DownloadQueue row as Failed with the yt-dlp ERROR: cause, state_text and details show that cause, row_button offers Retry, and DownloadQueue::retry requeues the identical Request (same id, keep_video true). Slice 14 UI work (rows, indicator, key check) is complete.

