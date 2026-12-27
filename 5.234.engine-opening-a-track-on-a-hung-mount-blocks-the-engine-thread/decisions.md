## 2026-12-27T14:42:38Z — Bronnikov Aleksandr

phase: design
decision: Commands that arrive while a file opens act on that pick: Play, Pause and Seek are kept in the opening record, Stop drops it, speed/output/prefetch/revoke run as with no track
why: Same result as today, when they queued behind the blocking open, so nothing new for the app to handle
evidence: inferred: Engine::handle runs commands in order after load at c4cb566
result: open

## 2026-12-27T14:42:38Z — Bronnikov Aleksandr

phase: design
decision: A file with no answer for 10 s ends in LoadFailed, so the app shows a message, mutes the row and skips on; a late answer is dropped
why: Reuses the one failure path of the app; 10 s leaves room for a disk that spins up or a slow share
evidence: guess: 10 s was not measured; the app path is on_load_failed in src/app/events.rs
result: open

