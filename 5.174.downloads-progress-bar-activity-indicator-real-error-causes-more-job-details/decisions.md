## 2026-12-20T11:06:13Z — Bronnikov Aleksandr

phase: design
decision: KHZ|P parser accepts 4 or 5 fields; the 5th (speed) is optional
why: keeps the literal 4-field lines of the 2026-11-27 output contract parseable and tolerates an older template
evidence: inferred: contract note lines are 4-field, template gains speed last per C6
result: open

## 2026-12-20T11:06:13Z — Bronnikov Aleksandr

phase: design
decision: Retrying event: a non-KHZ line starting with WARNING: or [download] Got error: that contains Retrying
why: yt-dlp RetryManager reports extractor retries as WARNING and fragment retries as [download] Got error; both are the visible retry the user saw
evidence: inferred: yt-dlp RetryManager.report_retry format, not captured in the contract note
result: open

## 2026-12-20T11:06:13Z — Bronnikov Aleksandr

phase: design
decision: DownloadQueue keeps each pushed Request in a HashMap<u64, Request> for retry; Request derives PartialEq
why: DownloadRow is a public Clone/PartialEq view for the UI; keeping argv data in the queue avoids widening it and lets tests compare the identical request
evidence: inferred: src/app/downloads.rs DownloadQueue/DownloadRow shape
result: open

