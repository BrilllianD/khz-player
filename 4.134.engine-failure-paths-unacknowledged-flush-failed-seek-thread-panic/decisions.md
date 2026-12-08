## 2026-12-08T21:25:50Z — Bronnikov Aleksandr

phase: -
decision: Engine death is reported through AudioHandle::engine_stopped() polled by the app, not by changing send() to return Result
why: send has many call sites; a poll keeps the change in audio/mod.rs plus one app check
evidence: inferred: src/audio/mod.rs:166 send swallows errors
result: open

