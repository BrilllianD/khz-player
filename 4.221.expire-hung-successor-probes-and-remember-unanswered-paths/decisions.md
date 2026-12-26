## 2026-12-26T02:02:00Z — Bronnikov Aleksandr

phase: -
decision: An expired probe job moves to App.hung; a late answer replaces the unanswered record, never touches the playing track, and a late 'has video' revokes the announced successor
why: One list serves as record, thread count and late-answer channel
evidence: inferred: read of src/app/transport.rs, src/job.rs and src/audio/engine.rs at 29391f5
result: open

## 2026-12-26T02:02:00Z — Bronnikov Aleksandr

phase: -
decision: At most 4 unanswered probes (5 leaked threads); beyond that unknown files play as audio unprobed
why: Bounds threads on a dead mount while gapless keeps working for healthy tracks
evidence: guess: the value 4 is not measured
result: open

## 2026-12-26T02:02:01Z — Bronnikov Aleksandr

phase: -
decision: An explicit pick of an unanswered path plays as audio at once and does not probe again
why: The task says not re-probed; each retry costs 5 s and a thread
evidence: inferred: yman 221 body
result: open

