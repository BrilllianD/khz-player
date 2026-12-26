## 2026-12-26T03:54:02Z — Bronnikov Aleksandr

phase: plan
decision: A size the window took after a scale change or a start is held, not saved; only a later change of that axis is saved
why: tiled, monitor-clamped and pixel-rounded sizes otherwise replace the saved window size
evidence: inferred: remember_window saves any size after the 2 s deadline; 734 pt at 0.75 reads back as 735
result: open

