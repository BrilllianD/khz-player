## 2026-12-22T20:13:55Z — Bronnikov Aleksandr

phase: -
decision: Download target lives in DownloadQueue.targets: HashMap<u64, AddTarget> keyed by row id; one retarget over that map covers the running job, the waiting queue and the retry map
why: running, waiting and retry all address the row by the same id, so one map cannot drift between three copies
evidence: inferred: src/app/downloads.rs:58-82 requests map keyed by id; retry reuses the id (:164-181)
result: open

