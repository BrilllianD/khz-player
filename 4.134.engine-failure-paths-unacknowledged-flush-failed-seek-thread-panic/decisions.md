## 2026-12-08T21:25:50Z — Bronnikov Aleksandr

phase: -
decision: Engine death is reported through AudioHandle::engine_stopped() polled by the app, not by changing send() to return Result
why: send has many call sites; a poll keeps the change in audio/mod.rs plus one app check
evidence: inferred: src/audio/mod.rs:166 send swallows errors
result: open

## 2026-12-08T21:33:37Z — Bronnikov Aleksandr

phase: design
decision: Late flush ack: engine pushes nothing while shared.flush is unacked (flush_pending), then on the ack sets pushed_total to consumed and shifts track_start by the frames consumed meanwhile
why: Frames pushed before the ack are discarded by finish_flush; holding them is exact and needs no change to the callback or Shared
evidence: inferred: src/audio/engine.rs:239-256 and src/audio/output.rs:495-503 read; rejected callback-side partial discard (new Shared field, frames under fade still lost)
result: open

