## 2027-01-01T18:22:10Z — Bronnikov Aleksandr

phase: outline
decision: 0.9.2 is cut into 17 slices instead of 14; slices 1 to 3 stay releasable alone
why: Dialogs, decoder and library pass the weight of 8 per slice; 355.2 and 321 move to the library rows slice
evidence: inferred: weights counted from the files in the outline
result: open

## 2027-01-01T18:22:10Z — Bronnikov Aleksandr

phase: outline
decision: '..' in a path is removed by text, also behind a symlink; no canonicalize (328)
why: Stored rows, plays and presets keep their spelling; the same rule as m3u::normalize today
evidence: inferred: read in src/m3u.rs and src/app/mod.rs
result: open

