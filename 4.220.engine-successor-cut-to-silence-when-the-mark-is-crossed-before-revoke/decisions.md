## 2026-12-26T01:49:52Z — Bronnikov Aleksandr

phase: -
decision: Revoke and callback commit arbitrate by compare-exchange on Shared::play_until, which without a limit holds !committed_end
why: Check, store and re-read cannot tell a crossing that is kept from one the callback is about to give back
evidence: inferred: src/audio/output.rs:549-569 adds to consumed before re-reading play_until and subtracts the excess in a separate step
result: open

