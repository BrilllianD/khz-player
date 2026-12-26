## 2026-12-26T03:54:02Z — Bronnikov Aleksandr

phase: plan
decision: A size the window took after a scale change or a start is held, not saved; only a later change of that axis is saved
why: tiled, monitor-clamped and pixel-rounded sizes otherwise replace the saved window size
evidence: inferred: remember_window saves any size after the 2 s deadline; 734 pt at 0.75 reads back as 735
result: open

## 2026-12-26T03:54:02Z — Bronnikov Aleksandr

phase: plan
decision: Ctrl+0 resets the interface scale to 1 and turns double size off
why: the way back must not depend on a control that may be off screen
evidence: inferred: zoom 4 on 1920x1080 leaves 480x270 points, Settings is 560 wide
result: open

