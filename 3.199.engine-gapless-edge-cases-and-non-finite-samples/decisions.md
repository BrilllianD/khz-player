## 2026-12-22T19:40:17Z — Bronnikov Aleksandr

phase: -
decision: RY25: play_until is reset to u64::MAX only by the callback's finish_flush (before the ack), never by Engine::flush before the ack
why: clearing at flush start lets the revoked successor play through the 20 ms flush ramp
evidence: inferred: output.rs:475-480,517 flush ramp pops the ring while fading
result: open

## 2026-12-22T19:40:17Z — Bronnikov Aleksandr

phase: -
decision: RY26: seek_heard reopens and seeks A as a local candidate, swaps only on success; a failed reopen keeps today's fallback (seek the successor)
why: keeps the failed-seek-changes-nothing invariant and the documented reopen fallback
evidence: inferred: engine.rs:607-675, docs/design.md:116
result: open

## 2026-12-22T19:40:17Z — Bronnikov Aleksandr

phase: -
decision: RY27: callback maps non-finite to 0.0 right after the ring pop, before EQ
why: a NaN entering EQ poisons filter state for the rest of the chunk
evidence: inferred: recheck-g2 RY27, dsp.rs:96-102
result: open

