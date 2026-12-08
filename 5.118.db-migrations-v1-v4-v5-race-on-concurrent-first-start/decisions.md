## 2026-12-08T21:28:16Z — Bronnikov Aleksandr

phase: -
decision: migrate runs a table of (target, body) steps through one locked_step helper: BEGIN IMMEDIATE, re-read user_version, skip if >= target, body, PRAGMA user_version = target, COMMIT; ROLLBACK keeps the body error. migrate_v6 loses its own re-read and pragma.
why: one lock pattern for all four steps instead of four copies; the stale-reader case becomes a deterministic test (call locked_step on an up-to-date db) instead of relying on a thread race
evidence: inferred: src/library/db.rs:76-138 has the pattern only for v6; v1 CREATE TABLE fails when re-run
result: open

## 2026-12-08T21:30:36Z — Bronnikov Aleksandr

phase: -
decision: Retry journal_mode=WAL on DatabaseBusy for up to 5 s in setup
why: SQLite does not call the busy handler when two openers switch a fresh file to WAL; the threaded test failed instantly with 'database is locked' even with busy_timeout first
evidence: measured: concurrent_first_open_succeeds failed 3/3 before, passes 3/3 after
result: open

