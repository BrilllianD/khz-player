## 2026-12-26T02:18:42Z — Bronnikov Aleksandr

on it

## 2026-12-26T02:23:00Z — Bronnikov Aleksandr

Fixed in e8f41e3, CI step 398c6e5. The panel's real handler run in live Quickshell against a recording fake player sends SetPosition 0 / Pause while playing, Play / Play while paused, Play / nothing while stopped. Reviewed, approved.

