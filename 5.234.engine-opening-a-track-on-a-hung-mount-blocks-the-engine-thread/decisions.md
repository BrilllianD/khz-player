## 2026-12-27T14:42:38Z — Bronnikov Aleksandr

phase: design
decision: Commands that arrive while a file opens act on that pick: Play, Pause and Seek are kept in the opening record, Stop drops it, speed/output/prefetch/revoke run as with no track
why: Same result as today, when they queued behind the blocking open, so nothing new for the app to handle
evidence: inferred: Engine::handle runs commands in order after load at c4cb566
result: open

