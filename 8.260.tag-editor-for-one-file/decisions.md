## 2026-12-30T06:26:40Z — Bronnikov Aleksandr

phase: -
decision: A waiting tag write goes before queued scans and upserts; the gate counts waiting runs, not only the active one
why: a watcher that reports all the time could otherwise keep a save waiting without end
evidence: inferred: end_scan starts the queued scan at once
result: open

