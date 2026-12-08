## 2026-12-08T21:33:37Z — Bronnikov Aleksandr

phase: design
decision: flush_returns_fast_* 5 ms asserts replaced by a test of a pure predicate Engine::waits_for_ack (not device_lost and not reopening) used by flush
why: Constraints forbid wall-clock bounds below 1 s; the property is a decision, not a duration
evidence: inferred: src/audio/engine.rs:1129-1148
result: open

## 2026-12-08T21:40:52Z — Bronnikov Aleksandr

phase: -
decision: flush_skips_ack test replaces two fast-return tests; no time bound
why: plan step 3; wall-clock bound below 1 s banned
evidence: inferred: constraints file
result: open

## 2026-12-08T21:47:54Z — Bronnikov Aleksandr

phase: -
decision: read_error test uses a non-seekable TestSource
why: probe seeks to end for trailing tags, so position-based fail_at tripped inside open
evidence: measured: seekable=true failed with 'unsupported format: injected read error'
result: open

