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

## 2026-12-29T14:25:25Z — Bronnikov Aleksandr

phase: -
decision: Dropouts under load are counted as silent stretches in a recording, not from the xrun line of the log
why: Shared.xruns counts only cpal stream errors; a ring that ran dry because the engine was late does not raise it
evidence: measured: on_stream_error is the only writer; a 1 s SIGSTOP of the player shows as one 1046 ms gap in the recording
result: open

## 2026-12-29T14:53:52Z — Bronnikov Aleksandr

phase: -
decision: Each open file keeps one thread that owns its decoder; the engine holds only channel ends (loan for the life of the file, not per call)
why: No double loan, no stale answer and no close on the engine thread are possible by type; same hand-over cost
evidence: measured: trial on bed8df7, 298 audio tests pass, 16 healthy cases with random delays bit-equal, 16-25 us more per packet
result: open

## 2026-12-29T14:53:52Z — Bronnikov Aleksandr

phase: -
decision: Commands that need the decoder are held while a call is out and run in order after the answer; newest seek replaces older; Load, Resume, Stop, Pause act at once
why: Same order of effects as today's blocked engine, without blocking a pick
evidence: measured: trial, pick through run loaded 5 ms after Load with a hung read
result: open

## 2026-12-29T14:53:52Z — Bronnikov Aleksandr

phase: -
decision: A seek inside the gapless window that hangs on a dead predecessor stops playback after 10 s, even if the successor is healthy
why: Smallest rule, C5 forbids a switch during a wait and never skips on
evidence: inferred: C5 and user decision of 234
result: open

