## 2026-12-31T00:24:27Z — Bronnikov Aleksandr

phase: -
decision: A pick without a free probe slot waits at most 5 s for a slot; its own probe then has its own 5 s deadline
why: A total limit of 5 s would play a healthy slow video as audio
evidence: inferred: start_probes and expire_probes in src/app/transport.rs
result: open

