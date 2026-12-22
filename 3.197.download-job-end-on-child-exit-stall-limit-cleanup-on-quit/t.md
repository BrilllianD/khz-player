# Download job: end on child exit, stall limit, cleanup on quit

The job loop leaves only when both pipes are closed by every holder, so a descendant that keeps
stdout or stderr (JS solver, ffmpeg) or a silent yt-dlp keeps the row Running forever, and the
single download slot blocks every later download (RY9, a candidate cause of 189). Quitting during
a download leaves yt-dlp running in its own process group and the `job-*` temp dir behind; stale
`job-*` dirs are never swept (RY10).

- Where: `src/download.rs:357,405-440`, `src/app/mod.rs:723-727`, `src/app/downloads.rs:369`
- Done when: a fake yt-dlp running `sleep 30 >&2 & echo "KHZ|F|$H/a.opus"; exit 0` yields
  `Done` within 2 s with the `sleep` pid gone; after quitting during a download no yt-dlp from
  that session is alive and no `job-*` dir is left.
