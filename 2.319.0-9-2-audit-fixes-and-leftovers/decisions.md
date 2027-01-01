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

## 2027-01-01T18:22:11Z — Bronnikov Aleksandr

phase: outline
decision: Relative library_roots and download folder in the config count from the home folder and are never ignored (350.12)
why: The current folder differs by start; an ignored root could make its rows count as leaving
evidence: inferred: deletion rule read in src/library/scanner.rs
result: open

## 2027-01-01T18:22:11Z — Bronnikov Aleksandr

phase: outline
decision: Signals use signal-hook-registry, a pipe and the same Close as Quit; no signal is blocked (329)
why: Already in Cargo.lock; a blocked mask would be inherited by yt-dlp
evidence: inferred: eframe runs App::logic for hidden windows, read in its source, not run
result: open

## 2027-01-01T18:22:11Z — Bronnikov Aleksandr

phase: outline
decision: MKA is scanned into the library; MKV only accepted when picked (320)
why: Music folders with films would fill the library
evidence: guess: no folder was measured
result: open

## 2027-01-01T18:22:11Z — Bronnikov Aleksandr

phase: outline
decision: 353.1, search with composed letters, is left out of 0.9.2
why: Needs a normalization crate that is not in Cargo.lock
evidence: measured: no normalization crate in Cargo.lock
result: open

