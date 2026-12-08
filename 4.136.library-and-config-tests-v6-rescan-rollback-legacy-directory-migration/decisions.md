## 2026-12-08T21:25:50Z — Bronnikov Aleksandr

phase: -
decision: Split 136: db tests go to the library slice, migrate_dirs goes to the config slice
why: Slices are cut by code boundary; src/library and src/config.rs are separate
evidence: inferred: outline slicing
result: open

## 2026-12-08T21:35:41Z — Bronnikov Aleksandr

phase: -
decision: keep keeps_both test as written though target-exists defect stays green
why: rename onto a non-empty dir fails with ENOTEMPTY on Linux, files survive; check still pins the contract
evidence: measured: planted defect run, 3 passed
result: open

