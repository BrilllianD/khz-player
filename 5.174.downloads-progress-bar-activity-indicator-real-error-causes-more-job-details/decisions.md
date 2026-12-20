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

## 2026-12-20T11:08:36Z — Bronnikov Aleksandr

phase: design
decision: Failed cause: last ERROR: text, else last non-empty non-KHZ stderr line, else exit status; capped at 300 chars; pump tags lines by stream
why: coordinator ruling 2026-12-20: the observed mise 'Config files ... are not trusted' line has no ERROR: prefix; width elision stays in the UI per 163
evidence: inferred: yman 174 body, run() merges both pipes into one channel today
result: open

## 2026-12-20T11:14:26Z — Bronnikov Aleksandr

phase: -
decision: Slice 14: main-window download indicator sits in the title strip left of the gear button (download_label text, warn colour while a row is retrying, click opens Downloads); the playlist footer DL label stays
why: the footer label disappears when the playlist panel is hidden (cfg.show_playlist), which is how the walkthrough missed it; the title strip is always drawn and has free space
evidence: inferred: src/ui/playlist_panel.rs footer download_label, src/ui/mod.rs show_playlist gate, src/ui/main_panel.rs title strip layout
result: open

## 2026-12-20T11:14:26Z — Bronnikov Aleksandr

phase: -
decision: Slice 14: Downloads rows drop the 3-column Grid for per-row horizontal lines with fixed-width cells (capped sets min and max width), a progress line and a collapsible Details block
why: a Grid cannot interleave a progress line and per-row details; fixed cells keep yman 163's elision without Grid's previous-frame column sizing
evidence: inferred: src/ui/jobs_dialog.rs capped/Grid, yman 163 note on egui 0.36 Grid widths
result: open

## 2026-12-20T11:14:26Z — Bronnikov Aleksandr

phase: -
decision: Slice 14 key check lives in src/app/downloads.rs tests: fake yt-dlp fails, events applied to DownloadQueue, jobs_dialog text shows the ERROR cause, retry requeues the identical Request on the same id
why: App cannot be built in tests (needs CreationContext); DownloadQueue is pub(super) to app, jobs_dialog helpers are pub(crate), so only app tests reach both
evidence: inferred: src/app/downloads.rs DownloadQueue visibility, slice-02 plan note on App construction
result: open

## 2026-12-20T11:38:00Z — Bronnikov Aleksandr

phase: -
decision: Add a 0.2s sleep before the trailing stdout line in fake_failure_mise_line
why: Without it the stdout and stderr pump threads race, so the check stayed green on the planted stdout-feeds-last_stderr defect; the sleep makes the intended check deterministic
evidence: measured: test failed with Failed("garbage") on the defect, passed with the fix
result: open

## 2026-12-20T13:14:25Z — Bronnikov Aleksandr

phase: -
decision: Title strip: register the drag area and the download indicator in one private helper, title_interactions, called before the window buttons; the indicator is registered after the drag area but before the gear/close/min buttons.
why: The plan's proof for the click was a hand check, which a locked session cannot run; a helper that owns both registrations makes the hit-test order testable in a committed unit test. The buttons do not overlap the indicator, so registering them after it does not change their hit test.
evidence: measured: cargo test indicator_click_wins_over_title_drag is green, and red when the indicator is registered before title-drag; src/ui/main_panel.rs:432
result: open

