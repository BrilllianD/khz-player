## 2026-12-26T01:49:52Z — Bronnikov Aleksandr

phase: -
decision: Revoke and callback commit arbitrate by compare-exchange on Shared::play_until, which without a limit holds !committed_end
why: Check, store and re-read cannot tell a crossing that is kept from one the callback is about to give back
evidence: inferred: src/audio/output.rs:549-569 adds to consumed before re-reading play_until and subtracts the excess in a separate step
result: open

## 2026-12-26T01:49:52Z — Bronnikov Aleksandr

phase: -
decision: A revoke before a carried Tempo mark keeps the predecessor frames not yet pushed, as a separate commit in Slice 1
why: The revoke clears buf and drops the stretcher while mark can exceed pushed_total, so the tail is cut and the drain never reaches the mark; same function and same invariant as 220
evidence: inferred: src/audio/engine.rs:786-803 with the carried mark at 952-985; not reproduced, the task starts with a failing test
result: open

## 2026-12-26T02:04:31Z — Bronnikov Aleksandr

phase: -
decision: Once a drained stream is consumed to its end, announce_heard announces every queued successor, even one whose mark lies past pushed_total
why: The review fix F1 (no TrackEnded while a transition is queued) alone hangs playback in Tempo on an empty successor whose carried mark is one frame past the last pushed frame
evidence: measured: tempo 1.5, 44.1 kHz, A 30011 frames, B 0 frames: mark 21777, pushed 21776, no TrackEnded; test empty_successor_past_the_last_frame_still_ends (52b51f2)
result: open

