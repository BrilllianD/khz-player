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

## 2026-12-08T21:33:37Z — Bronnikov Aleksandr

phase: design
decision: Seek calls decoder.seek before flush; on Err nothing is flushed. Clamp to duration - 500 ms moves into Engine::seek, covering Seek, Resume, MPRIS SetPosition and set_output; no app or mpris.rs change
why: One fix point; mpris.rs already rejects pos > length (set_position_ok), so only engine-side clamping covers unknown-length and Resume paths
evidence: inferred: src/mpris.rs:293-295, src/audio/engine.rs:269-311,412-446 read; symphonia riff seek returns OutOfRange past num_frames
result: open

## 2026-12-08T21:49:48Z — Bronnikov Aleksandr

phase: -
decision: Planted defect 1 (no flush_done gate) goes red on the ring-slots assert, not the loop panic
why: the slots assert fires earlier, check kept as strict
evidence: measured: pushed before the ack left 28800 right 19200
result: open

