## 2026-12-22T20:26:14Z — Bronnikov Aleksandr

phase: -
decision: Track/Art metadata rule as pure mpris::apply_update(prev, &update) -> Option<(Metadata, bool reset_position)>, used by serve; Caps setters through attempt_all over boxed lazy futures
why: serve needs a session bus; pure fold lets mpris and App-harness tests prove same-id refresh keeps art and position
evidence: measured: src/mpris.rs:643-652, 701-710
result: open

