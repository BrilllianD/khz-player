## 2026-12-22T19:32:23Z — Bronnikov Aleksandr

phase: -
decision: Parent-dir fsync failure after the rename is logged (tracing::warn) and write_atomic still returns Ok
why: the new content is already in place under its name; an Err would toast a false 'Could not save' and some filesystems reject fsync on a dir fd
evidence: inferred: rename at src/config.rs:661 precedes the dir sync; callers toast on Err (src/app/persist.rs:40-47)
result: open

## 2026-12-22T19:32:23Z — Bronnikov Aleksandr

phase: -
decision: m3u::write refuses a missing parent dir itself (NotFound) before calling write_atomic; no second pub writer
why: C1 keeps write_atomic as the only replace path while D1 forbids creating a missing export dir; write_atomic does create_dir_all
evidence: measured: src/config.rs:647-652 create_dir_all inside write_atomic
result: open

## 2026-12-22T19:32:23Z — Bronnikov Aleksandr

phase: -
decision: Art cache hit needs a non-empty file; a 0-byte cover is rewritten
why: routing through the fsyncing writer does not repair covers already left at 0 bytes
evidence: measured: src/library/art.rs:104 is_file() hit
result: open

## 2026-12-22T19:39:52Z — Bronnikov Aleksandr

phase: -
decision: A failed directory fsync in write_via is logged with tracing::warn and the save still returns Ok
why: The renamed file is already in place; returning Err would toast a false save failure. A failed file sync, write or rename still removes the temp and returns Err.
evidence: measured: src/config.rs write_via dir sync arm, d9aaf07; write_via_syncs_file_then_dir passes
result: open

