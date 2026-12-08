## 2026-12-08T21:25:50Z — Bronnikov Aleksandr

phase: -
decision: Split 136: db tests go to the library slice, migrate_dirs goes to the config slice
why: Slices are cut by code boundary; src/library and src/config.rs are separate
evidence: inferred: outline slicing
result: open

