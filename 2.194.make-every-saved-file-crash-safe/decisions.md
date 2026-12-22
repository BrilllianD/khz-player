## 2026-12-22T19:32:23Z — Bronnikov Aleksandr

phase: -
decision: Parent-dir fsync failure after the rename is logged (tracing::warn) and write_atomic still returns Ok
why: the new content is already in place under its name; an Err would toast a false 'Could not save' and some filesystems reject fsync on a dir fd
evidence: inferred: rename at src/config.rs:661 precedes the dir sync; callers toast on Err (src/app/persist.rs:40-47)
result: open

