## 2026-12-22T20:43:23Z — Bronnikov Aleksandr

phase: -
decision: Reopen test (RY29) runs on test_engine with a sampler thread that records out_rate and position at the flush and then acks it; attempts whose ack came after FLUSH_TIMEOUT are retried and the test asserts checked > 0
why: The engine blocks in flush until the ack, so the sample is taken mid-switch by construction; only a missed 120 ms window is left, and the counter makes that loud instead of vacuous
evidence: inferred: Engine::flush waits on shared.flush up to FLUSH_TIMEOUT; set_output stores out_rate after switch_output
result: open

