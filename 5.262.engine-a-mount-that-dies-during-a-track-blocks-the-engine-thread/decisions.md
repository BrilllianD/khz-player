## 2026-12-29T13:43:20Z — claude

phase: -
decision: Lend the decoder to a helper thread per call that touches the file, bounded wait of 50 ms, generation per call
why: healthy files keep the same calls in the same order; a decode-ahead thread would break joins, revoke and about 110 tests
evidence: inferred: khz-0.7.3/outline.md, constraints C5
result: open

