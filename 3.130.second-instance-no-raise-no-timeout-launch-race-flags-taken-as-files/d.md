## 2026-12-01T22:39:03Z — Bronnikov Aleksandr

Part 1 of 2 done (CLI flags --help/--version/--, forward timeout): 471afd2 + nits 1c?; review approved. Part 2 (single instance, raise, play rule) is slice 5.

## 2026-12-01T22:39:09Z — Bronnikov Aleksandr

Correction: the nits commit is 2031d47.

## 2026-12-01T22:45:15Z — Bronnikov Aleksandr

Part 2 landed: 9a13001 (single-instance lock, raise, play rule for forwarded files), style nits bb7d5c6. Reviewer approved; manual checks (two launches 100 ms apart, Hyprland raise) stay with the owner before 0.4.0.

