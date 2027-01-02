## 2027-01-02T19:37:48Z — Bronnikov Aleksandr

phase: -
decision: 369.5: after a scan only grey rows at or under what it read are looked up again, through AddTarget::Fill.
why: A damaged file elsewhere keeps its grey, and a dead drive outside the library folders cannot hold up the add job.
evidence: inferred: a full scan covers all library folders, a watcher scan only the changed ones
result: open

