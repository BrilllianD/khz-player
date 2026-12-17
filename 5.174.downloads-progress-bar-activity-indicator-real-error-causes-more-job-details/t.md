# Downloads: progress bar, activity indicator, real error causes, more job details

User request from the 0.4.0 manual walkthrough (2026-12-17, check C1). Today the Downloads window (src/ui/jobs_dialog.rs) shows one text state per row ("42% · Merger", "failed: yt-dlp exited with exit status: 1"); nothing outside the window shows that a download runs, and the real cause of a failure stays in the debug log (seen: mise "Config files ... are not trusted", then YouTube "Read timed out ... Retrying (1/3)" with no proxy in the environment, the row just sat there).

Wanted:
1. Activity indicator outside the Downloads window while any job is queued or running (e.g. on the main window / status area), click opens the window.
2. Progress: a real progress bar per row, plus downloaded/total size, speed and ETA (yt-dlp progress template already gives downloaded_bytes, total_bytes, total_bytes_estimate, eta; add speed).
3. Error handling: Failed shows the actual cause (the last ERROR line of yt-dlp stderr, not only the exit status); retry warnings ("Read timed out ... Retrying (n/3)") show as the row state while they happen; a Retry button on failed rows; full message available (tooltip or expandable row).
4. More details per row: URL, stage (download, extract audio, merge, embed), output file once known, keep-video flag.
Layout must stay inside the fixed-width modal (see yman 163 elision rules).
