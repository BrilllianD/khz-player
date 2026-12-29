## 2026-12-29T21:03:04Z — Bronnikov Aleksandr

Fixed in 9388d37 and 63339eb, tests in 1430445. A window of 820 points or wider opens as wide as it was closed, and panel switches or a scale change no longer widen it. Limits: a window closed under 820 points with the library on opens at its last width of 820 or more; the first start after the update may be too wide once.

