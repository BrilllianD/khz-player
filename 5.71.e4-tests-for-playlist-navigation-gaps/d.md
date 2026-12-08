## 2026-12-08T22:08:55Z — Bronnikov Aleksandr

Slice 5 of khz-nohand run (bc97840..63309f3): playlist navigation tests for repeat/shuffle/prev wrap, shuffle invalidation on add/remove, sort and randomize keep current and cursor (7e3d35a, 63309f3). randomize reuses sort_by via reorder_by_path (3037eda, part of 137). cargo test 435 passed, clippy clean.

