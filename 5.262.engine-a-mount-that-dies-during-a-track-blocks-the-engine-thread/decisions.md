## 2026-12-29T13:43:20Z — claude

phase: -
decision: Lend the decoder to a helper thread per call that touches the file, bounded wait of 50 ms, generation per call
why: healthy files keep the same calls in the same order; a decode-ahead thread would break joins, revoke and about 110 tests
evidence: inferred: khz-0.7.3/outline.md, constraints C5
result: open

## 2026-12-29T14:25:25Z — Bronnikov Aleksandr

phase: -
decision: The baseline of healthy playback computes its expected samples in the test; no stored hashes
why: Resampler and stretcher pick SIMD code per CPU and Ogg fixtures come from the local ffmpeg, so a stored hash would hold on one machine only; a reference run of Decoder and Chain in the same process holds everywhere
evidence: measured: bit-equal in 7 of 7 runs of a prototype, bypass, both speed modes, seek, join, revoke, chained Ogg
result: open

