## 2026-12-27T01:24:33Z — Bronnikov Aleksandr

phase: -
decision: A decode error also marks the chain finished, so its tail is drained or carried
why: After a carry the predecessor's last ~25 ms sit in the shared resampler; a successor that fails on read would silently drop them
evidence: measured: prototype test successor_read_error lost 1029 output frames without it
result: open

## 2026-12-27T01:24:33Z — Bronnikov Aleksandr

phase: -
decision: A successor whose open lands after the predecessor's end of stream still starts a new resampler
why: Waiting for a late open would hold back the tail while the output buffer runs empty
evidence: inferred: fill resolves the held tail in the same call, so no command can see it held
result: open

