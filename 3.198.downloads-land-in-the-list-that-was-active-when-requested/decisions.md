## 2026-12-22T20:13:55Z — Bronnikov Aleksandr

phase: -
decision: Download target lives in DownloadQueue.targets: HashMap<u64, AddTarget> keyed by row id; one retarget over that map covers the running job, the waiting queue and the retry map
why: running, waiting and retry all address the row by the same id, so one map cannot drift between three copies
evidence: inferred: src/app/downloads.rs:58-82 requests map keyed by id; retry reuses the id (:164-181)
result: open

## 2026-12-22T20:13:55Z — Bronnikov Aleksandr

phase: -
decision: A download whose list was deleted falls back to the list active when its next file arrives, shows one notice, and its stored target is pinned to that list
why: D4 default; pinning gives exactly one notice per row and keeps later files and a retry in the same list
evidence: inferred: D4 accepted 2026-12-22; retarget gives Dropped (src/app/playlists.rs:507-512)
result: open

## 2026-12-22T20:13:55Z — Bronnikov Aleksandr

phase: -
decision: Under cfg(test) start_next_download never spawns yt-dlp; it creates job::fake and records (id, req, sender) in Downloads.started
why: App tests must be deterministic and must never run the network tool; production path unchanged
evidence: inferred: src/app/downloads.rs:392-400 calls download::start directly
result: open

