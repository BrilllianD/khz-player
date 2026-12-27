## 2026-12-27T01:24:33Z — Bronnikov Aleksandr

phase: -
decision: A decode error also marks the chain finished, so its tail is drained or carried
why: After a carry the predecessor's last ~25 ms sit in the shared resampler; a successor that fails on read would silently drop them
evidence: measured: prototype test successor_read_error lost 1029 output frames without it
result: open

