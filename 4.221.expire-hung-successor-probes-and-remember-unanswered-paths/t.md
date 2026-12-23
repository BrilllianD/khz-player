# Expire hung successor probes and remember unanswered paths

Follow-up from Slice 13 (audit epic 193) review, deferred as narrow (hung network mount only).

- A Prefetch-slot probe that never returns and that no parked Load or Resume waits on is never expired (src/app/transport.rs ~366). It holds the only Prefetch slot, so later successors are never probed and gapless stops for them.
- Expiry clears `prefetch_wait` when the successor shares the timed-out path (repeat-one, duplicate rows, ~380) without announcing it through the engine, so that gapless transition is lost.
- After any expiry nothing records "no answer" for the path; the next refresh starts a new thread on the same hung file.
- After the deadline the engine itself may block opening a file on a hung mount (not a regression; an engine-side open timeout would be new work).

Done when: a stale Prefetch probe expires and frees the slot, an expired path is remembered as unanswered for the session (played as audio, not re-probed), and a successor that shares an expired path is still announced; harness tests for each.
