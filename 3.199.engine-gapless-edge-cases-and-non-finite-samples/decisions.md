## 2026-12-22T19:40:17Z — Bronnikov Aleksandr

phase: -
decision: RY25: play_until is reset to u64::MAX only by the callback's finish_flush (before the ack), never by Engine::flush before the ack
why: clearing at flush start lets the revoked successor play through the 20 ms flush ramp
evidence: inferred: output.rs:475-480,517 flush ramp pops the ring while fading
result: open

